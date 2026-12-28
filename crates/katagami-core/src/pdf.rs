//! PDF の読み込み (線・埋め込み画像・ページ全体の画像) と、実寸の図を書く小さな PDF の書き出し。
//! 読み込んだ座標は mm、左上が原点で下が y の正の向き。

use crate::dxf::{join, sample};
use crate::fit::fit;
use crate::geom::{Path, Pt, Rect, pt};
use crate::photo::{MAX_PIXELS, MAX_TOTAL_PIXELS};
use crate::raster::{Picture, Rgba};
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageData, ImageDrawProps,
    InterpreterCache, InterpreterSettings, Paint, SoftMask, TransformExt, interpret_page,
};
use hayro::hayro_syntax::object::Object;
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::kurbo::{self, Affine, BezPath, PathEl};
use std::panic::{AssertUnwindSafe, catch_unwind};

const MM_PER_PT: f64 = 25.4 / 72.0;
/// 曲線を細かく分けるときと、円弧に置き換えるときのずれ (mm)
const FLAT: f64 = 0.002;
const FIT: f64 = 0.008;
const MAX_PATHS: usize = 200_000;

#[derive(Clone, Debug)]
pub struct PageInfo {
    pub w_mm: f64,
    pub h_mm: f64,
    /// 線のまとまりの数
    pub lines: usize,
    /// 埋め込まれた画像の大きさ (画素)
    pub images: Vec<(u32, u32)>,
    pub texts: usize,
}

impl PageInfo {
    pub fn kind(&self) -> &'static str {
        match (self.lines > 0, !self.images.is_empty()) {
            (true, true) => "線と画像",
            (true, false) => "線",
            (false, true) => "画像",
            (false, false) => "線も画像もなし",
        }
    }
}

/// 壊れたファイルで部品が止まっても、作業中の内容を失わないようにする。
pub fn guard<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let r = catch_unwind(AssertUnwindSafe(f));
    r.unwrap_or_else(|_| {
        Err("ファイルの中身を読み取れませんでした。元のソフトで保存し直してください。".into())
    })
}

fn load(bytes: &[u8]) -> Result<Pdf, String> {
    let pdf = Pdf::new(bytes.to_vec()).map_err(|e| match e {
        LoadPdfError::Decryption(_) => {
            "パスワード付きの PDF です。パスワードを外して保存し直してから開いてください。"
                .to_string()
        }
        LoadPdfError::Invalid => {
            "PDF を開けませんでした。ファイルが壊れているか、PDF ではありません。".to_string()
        }
    })?;
    if pdf.pages().is_empty() {
        return Err("PDF にページがありません。".into());
    }
    Ok(pdf)
}

/// ページの一覧。ページごとに、線と画像のどちらが入っているかを調べる。
pub fn pages(bytes: &[u8]) -> Result<Vec<PageInfo>, String> {
    guard(|| {
        let pdf = load(bytes)?;
        Ok(pdf
            .pages()
            .iter()
            .map(|p| {
                let s = scan(&pdf, p, false);
                let (w, h) = p.render_dimensions();
                let k = MM_PER_PT * user_unit(p);
                PageInfo {
                    w_mm: w as f64 * k,
                    h_mm: h as f64 * k,
                    lines: s.paths.len(),
                    images: s.sizes,
                    texts: s.texts,
                }
            })
            .collect())
    })
}

/// 1 単位が 1/72 インチでない PDF (大きい図面で使われる)。
fn user_unit(p: &Page<'_>) -> f64 {
    match p.raw().get::<Object<'_>>(b"UserUnit".as_ref()) {
        Some(Object::Number(n)) if n.as_f64() > 0.0 => n.as_f64(),
        _ => 1.0,
    }
}

#[derive(Clone, Debug, Default)]
pub struct PageLines {
    /// (線, 破線か)
    pub paths: Vec<(Path, bool)>,
    pub texts: usize,
}

/// ページの中の線を、線のまま取り出す。
pub fn lines(bytes: &[u8], page: usize) -> Result<PageLines, String> {
    guard(|| {
        let pdf = load(bytes)?;
        let p = pdf.pages().get(page).ok_or("そのページはありません。")?;
        let s = scan(&pdf, p, false);
        if s.paths.len() > MAX_PATHS {
            return Err("線が多すぎて読めません。必要な部分だけの PDF を用意してください。".into());
        }
        let (dashed, solid): (Vec<_>, Vec<_>) = s.paths.into_iter().partition(|p| p.1);
        let mut paths: Vec<(Path, bool)> = Vec::new();
        // 重なりは、左下の位置が近い線とだけ比べる。全部と比べると、線の多い図面で固まる
        let mut near: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
        for (list, d) in [(solid, false), (dashed, true)] {
            for p in join(list.into_iter().map(|p| p.0).collect(), 0.02) {
                // 塗りと縁取りで同じ線が 2 回出てくることがある
                let same = |q: &Path| {
                    q.closed == p.closed
                        && (q.length() - p.length()).abs() < 1e-3
                        && q.v
                            .iter()
                            .step_by(1 + q.v.len() / 8)
                            .all(|v| p.dist(v.p) < 1e-3)
                };
                let b = p.bounds();
                let (kx, ky) = b.map_or((0, 0), |b| {
                    (
                        (b.min.x / 2e-3).floor() as i64,
                        (b.min.y / 2e-3).floor() as i64,
                    )
                });
                let mut around = (-1i64..=1).flat_map(|x| {
                    (-1i64..=1).map(move |y| (kx.saturating_add(x), ky.saturating_add(y)))
                });
                let dup = around.any(|c| {
                    near.get(&c).into_iter().flatten().any(|&i| {
                        let q = &paths[i].0;
                        q.bounds().zip(b).is_some_and(|(a, b)| {
                            a.min.dist(b.min) < 2e-3 && a.max.dist(b.max) < 2e-3
                        }) && same(q)
                    })
                });
                if !dup {
                    near.entry((kx, ky)).or_default().push(paths.len());
                    paths.push((p, d));
                }
            }
        }
        Ok(PageLines {
            paths,
            texts: s.texts,
        })
    })
}

/// 埋め込まれた画像を、元の解像度のまま取り出す。戻り値の 2 つめは、ページの上での 1 画素の大きさ (mm)。
pub fn images(bytes: &[u8], page: usize) -> Result<Vec<(Picture, f64)>, String> {
    guard(|| {
        let pdf = load(bytes)?;
        let p = pdf.pages().get(page).ok_or("そのページはありません。")?;
        let s = scan(&pdf, p, true);
        if s.too_big {
            return Err(
                "PDF の中の画像が大きすぎます。「ページ全体を画像にする」を使ってください。".into(),
            );
        }
        Ok(s.images)
    })
}

/// ファイルの中で、いちばん大きい画像の画素数。模様や透かしの中の画像は、ページをたどるだけでは見つからない。
fn hidden_image(pdf: &Pdf) -> u64 {
    let size = |o: Object<'_>| {
        let Object::Stream(s) = o else { return None };
        let d = s.dict();
        let get = |k: &[u8]| match d.get::<Object<'_>>(k) {
            Some(Object::Number(n)) => Some(n.as_f64().max(0.0) as u64),
            _ => None,
        };
        // 略した書き方 (W・H) もあり、両方あるときにどちらが使われるかは決めつけない
        let most = |a: &[u8], b: &[u8]| get(a).max(get(b));
        Some(most(b"Width", b"W")?.saturating_mul(most(b"Height", b"H")?))
    };
    let all = pdf.objects().into_iter().filter_map(size);
    all.max().unwrap_or(0)
}

/// ページ全体を画像にする。
pub fn render(bytes: &[u8], page: usize, dpi: f64) -> Result<(Picture, f64), String> {
    guard(|| {
        let pdf = load(bytes)?;
        let p = pdf.pages().get(page).ok_or("そのページはありません。")?;
        let (most, all) = scan(&pdf, p, false).drawn;
        if most.max(hidden_image(&pdf)) > MAX_PIXELS * 4 || all > MAX_TOTAL_PIXELS * 4 {
            return Err("PDF の中の画像が大きすぎて、開けません。".into());
        }
        let (w, h) = p.render_dimensions();
        let unit = user_unit(p);
        // 1 辺の画素数に上限がある
        let k = (dpi / 72.0 * unit).min(12_000.0 / w.max(h) as f64);
        let cache = hayro::RenderCache::new();
        let pix = hayro::render(
            p,
            &cache,
            &InterpreterSettings::default(),
            &hayro::RenderSettings::default(),
            &hayro::PixmapSettings {
                x_scale: k as f32,
                y_scale: k as f32,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        let px: Vec<Rgba> = pix.data().iter().map(|c| [c.r, c.g, c.b, 255]).collect();
        let pic = Picture::new(pix.width() as u32, pix.height() as u32, px)
            .ok_or("ページを画像にできませんでした。")?;
        Ok((pic, MM_PER_PT * unit / k))
    })
}

/// ページを `dpi` の画像にして、`most` (幅、高さの画素数) までの区切りに分けて順に渡す。
/// `each` には、区切りの左上の画素の位置と画像が入る。大きい紙でもメモリを使いすぎない。
pub fn tiles(
    bytes: &[u8],
    page: usize,
    dpi: f64,
    most: (u16, u16),
    mut each: impl FnMut((u32, u32), Picture) -> Result<(), String>,
) -> Result<(), String> {
    guard(|| {
        let pdf = load(bytes)?;
        let p = pdf.pages().get(page).ok_or("そのページはありません。")?;
        let (w, h) = p.render_dimensions();
        let k = dpi / 72.0 * user_unit(p);
        let (w, h) = ((w as f64 * k).ceil() as u32, (h as f64 * k).ceil() as u32);
        let cache = hayro::RenderCache::new();
        let base = Affine::scale(k) * p.initial_transform(true).to_kurbo();
        for y in (0..h).step_by(most.1.max(1) as usize) {
            for x in (0..w).step_by(most.0.max(1) as usize) {
                let size = (
                    (w - x).min(most.0.max(1) as u32) as u16,
                    (h - y).min(most.1.max(1) as u32) as u16,
                );
                let mut ctx = hayro::vello_cpu::RenderContext::new(size.0, size.1);
                hayro::render_into(
                    p,
                    &cache,
                    &InterpreterSettings::default(),
                    &hayro::RenderSettings::default(),
                    &mut ctx,
                    Affine::translate((-(x as f64), -(y as f64))) * base,
                );
                ctx.flush();
                let mut pix = hayro::vello_cpu::Pixmap::new(size.0, size.1);
                ctx.render_with(
                    &mut pix,
                    &mut hayro::vello_cpu::Resources::default(),
                    hayro::vello_cpu::RasterizerSettings {
                        target_init: hayro::vello_cpu::TargetInit::Clear(
                            hayro::vello_cpu::color::palette::css::WHITE,
                        ),
                        ..Default::default()
                    },
                );
                let px = pix.data().iter().map(|c| [c.r, c.g, c.b, 255]).collect();
                let pic = Picture::new(size.0 as u32, size.1 as u32, px)
                    .ok_or("ページを画像にできませんでした。")?;
                each((x, y), pic)?;
            }
        }
        Ok(())
    })
}

fn scan(pdf: &Pdf, page: &Page<'_>, want_images: bool) -> Scan {
    let k = MM_PER_PT * user_unit(page);
    let base = Affine::scale(k) * page.initial_transform(true).to_kurbo();
    let (w, h) = page.render_dimensions();
    let (w, h) = (w as f64 * k, h as f64 * k);
    let cache = InterpreterCache::new();
    let mut ctx = Context::new(
        base,
        kurbo::Rect::new(0.0, 0.0, w, h),
        &cache,
        pdf.xref(),
        InterpreterSettings::default(),
    );
    let mut s = Scan {
        page: Rect::new(pt(0.0, 0.0), pt(w, h)),
        want_images,
        ..Scan::default()
    };
    interpret_page(page, &mut ctx, &mut s);
    s
}

struct Scan {
    page: Rect,
    want_images: bool,
    paths: Vec<(Path, bool)>,
    images: Vec<(Picture, f64)>,
    sizes: Vec<(u32, u32)>,
    texts: usize,
    /// ページに置かれた画像の画素数の、最大と合計。小さな飾りも数える
    drawn: (u64, u64),
    /// 取り出した画像の画素数の合計
    pixels: u64,
    /// 大きすぎて取り出さなかった画像がある
    too_big: bool,
}

impl Default for Scan {
    fn default() -> Self {
        Scan {
            page: Rect::new(pt(0.0, 0.0), pt(0.0, 0.0)),
            want_images: false,
            paths: vec![],
            images: vec![],
            sizes: vec![],
            texts: 0,
            drawn: (0, 0),
            pixels: 0,
            too_big: false,
        }
    }
}

fn to_pt(p: kurbo::Point) -> Pt {
    pt(p.x, p.y)
}

/// ベジエ曲線の集まりを、直線と円弧の線にする。
fn convert(path: &BezPath, m: Affine) -> Vec<Path> {
    let mut out = Vec::new();
    let mut cur: Vec<Pt> = Vec::new();
    let mut end = |cur: &mut Vec<Pt>, closed: bool| {
        let p = std::mem::take(cur);
        if p.len() > 1 && p.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            // 閉じる命令がなくても、始点に戻っていれば閉じた線とみなす
            let closed = closed || (p.len() > 3 && p[0].dist(p[p.len() - 1]) < 1e-3);
            let path = fit(&p, closed, FIT);
            if path.v.len() > 1 {
                out.push(path);
            }
        }
    };
    let mut start = pt(0.0, 0.0);
    for el in path.elements() {
        let last = cur.last().copied().unwrap_or(start);
        match (m * *el, cur.is_empty()) {
            (PathEl::MoveTo(p), _) => {
                end(&mut cur, false);
                start = to_pt(p);
                cur.push(start);
            }
            (PathEl::ClosePath, _) => end(&mut cur, true),
            (el, empty) => {
                if empty {
                    cur.push(start);
                }
                match el {
                    PathEl::LineTo(p) => cur.push(to_pt(p)),
                    PathEl::QuadTo(a, b) => {
                        let (a, b) = (to_pt(a), to_pt(b));
                        sample(
                            &|t| last.lerp(a, t).lerp(a.lerp(b, t), t),
                            0.0,
                            1.0,
                            FLAT,
                            &mut cur,
                        );
                    }
                    PathEl::CurveTo(a, b, c) => {
                        let (a, b, c) = (to_pt(a), to_pt(b), to_pt(c));
                        let f = |t: f64| {
                            let (p, q, r) = (last.lerp(a, t), a.lerp(b, t), b.lerp(c, t));
                            p.lerp(q, t).lerp(q.lerp(r, t), t)
                        };
                        sample(&f, 0.0, 1.0, FLAT, &mut cur);
                    }
                    _ => {}
                }
            }
        }
    }
    end(&mut cur, false);
    out
}

impl<'a> Device<'a> for Scan {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        if self.paths.len() > MAX_PATHS {
            return;
        }
        let (fill, stroke) = match mode {
            DrawMode::Fill(_) => (true, None),
            DrawMode::Stroke(s) => (false, Some(s)),
            DrawMode::FillAndStroke(_, s) => (true, Some(s)),
            DrawMode::Invisible => return,
        };
        // 紙の地としての白い塗りは、線ではない
        if let Paint::Color(c) = &props.paint {
            let [r, g, b, a] = c.to_rgba().to_rgba8();
            if a == 0 || (r > 250 && g > 250 && b > 250) {
                return;
            }
        }
        let dashed = stroke.is_some_and(|s| !s.dash_array.is_empty());
        for mut p in convert(path, props.transform) {
            if fill && stroke.is_none() {
                p.closed = true;
            }
            if p.bounds().is_some_and(|b| b.touches(&self.page)) {
                self.paths.push((p, dashed));
            }
        }
    }
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, _: DrawProps<'a>, mode: &DrawMode) {
        if !matches!(mode, DrawMode::Invisible) {
            self.texts += run.glyphs().len();
        }
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let (w, h) = (image.width(), image.height());
        let n = w as u64 * h as u64;
        self.drawn = (self.drawn.0.max(n), self.drawn.1.saturating_add(n));
        // 飾りの小さな画像は一覧に出さない
        if w < 16 || h < 16 {
            return;
        }
        self.sizes.push((w, h));
        if !self.want_images {
            return;
        }
        // 書いてある大きさだけで場所を取るので、取り出す前に確かめる
        if n > MAX_PIXELS || self.pixels + n > MAX_TOTAL_PIXELS {
            self.too_big = true;
            return;
        }
        self.pixels += n;
        // 1 × 1 の四角に置かれることも、画素の大きさで置かれることもあるので、実際の幅から求める
        let [a, b, ..] = props.transform.as_coeffs();
        let mm = a.hypot(b);
        let mut keep = |w: u32, h: u32, px: Vec<Rgba>| {
            if let Some(p) = Picture::new(w, h, px) {
                self.images.push((p, mm));
            }
        };
        match image {
            Image::Stencil(s) => s.with_stencil(
                |m, _| {
                    let px = m
                        .data
                        .iter()
                        .map(|v| [255 - v, 255 - v, 255 - v, 255])
                        .collect();
                    keep(m.width, m.height, px);
                },
                None,
            ),
            Image::Raster(r) => r.with_rgba(
                |img, _| match img {
                    ImageData::Rgb(d) => keep(
                        d.width,
                        d.height,
                        d.data
                            .as_chunks::<3>()
                            .0
                            .iter()
                            .map(|c| [c[0], c[1], c[2], 255])
                            .collect(),
                    ),
                    ImageData::Luma(d) => keep(
                        d.width,
                        d.height,
                        d.data.iter().map(|g| [*g, *g, *g, 255]).collect(),
                    ),
                },
                None,
            ),
        };
    }
}

/// 実寸の図を 1 ページの PDF にする。長さは mm、左上が原点。
pub fn write_page(w: f64, h: f64, fills: &[Rect], lines: &[(Pt, Pt)]) -> Vec<u8> {
    let k = 72.0 / 25.4;
    let mut body = String::new();
    for r in fills {
        body += &format!(
            "{:.4} {:.4} {:.4} {:.4} re\n",
            r.min.x * k,
            (h - r.max.y) * k,
            r.w() * k,
            r.h() * k
        );
    }
    body += "f\n0.5 w\n";
    for (a, b) in lines {
        body += &format!(
            "{:.4} {:.4} m {:.4} {:.4} l S\n",
            a.x * k,
            (h - a.y) * k,
            b.x * k,
            (h - b.y) * k
        );
    }
    let objects = [
        CATALOG.to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Contents 4 0 R /Resources << >> >>",
            w * k,
            h * k
        ),
        format!("<< /Length {} >>\nstream\n{body}endstream", body.len()),
    ];
    assemble(&objects.map(String::into_bytes))
}

/// 目次。印刷ソフトに、拡大・縮小しないように伝える。
pub(crate) const CATALOG: &str = "<< /Type /Catalog /Pages 2 0 R /ViewerPreferences << /PrintScaling /None /PickTrayByPDFSize true >> >>";

/// 中身を番号順に並べて PDF にする。1 つめが目次。
pub(crate) fn assemble(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut at = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for a in at {
        out.extend(format!("{a:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 中身を指定して PDF を作る。
    fn pdf(w: f64, h: f64, extra: &str, body: &str) -> Vec<u8> {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents 4 0 R {extra} /Resources << /XObject << /I 5 0 R >> >> >>"),
            format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len() + 1),
            "<< /Type /XObject /Subtype /Image /Width 40 /Height 20 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 1601 >>\nstream\n".to_string()
                + &"00FF".repeat(400) + ">\nendstream",
        ];
        let mut out = String::from("%PDF-1.7\n");
        let mut at = vec![];
        for (i, o) in objects.iter().enumerate() {
            at.push(out.len());
            out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let x = out.len();
        out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        at.iter()
            .for_each(|a| out += &format!("{a:010} 00000 n \n"));
        out += &format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n",
            objects.len() + 1
        );
        out.into_bytes()
    }

    #[test]
    fn 細工したページの大きさや単位でも_落ちずに終わる() {
        let body = "0 0 0 RG 10 10 m 100 100 l S";
        for (w, h, extra) in [
            (0.0, 0.0, ""),
            (1e30, 1e30, ""),
            (-10.0, 5.0, ""),
            (200.0, 200.0, "/UserUnit 0"),
            (200.0, 200.0, "/UserUnit -3"),
            (200.0, 200.0, "/UserUnit 1000000000000000000000000000000"),
            (1.0, 100000.0, ""),
        ] {
            let b = pdf(w, h, extra, body);
            let at = std::time::Instant::now();
            let _ = pages(&b);
            let _ = lines(&b, 0);
            let _ = images(&b, 0);
            let _ = render(&b, 0, 300.0);
            assert!(
                at.elapsed().as_secs() < 30,
                "{w} {h} {extra}: {:?}",
                at.elapsed()
            );
        }
    }

    #[test]
    fn 線が非常に多くても_数秒で読める() {
        let mut body = String::from("0 0 0 RG\n");
        for i in 0..40_000 {
            let (x, y) = ((i % 200) * 5, (i / 200) * 5);
            body += &format!("{x} {y} m {} {} l S\n", x + 2, y + 1);
        }
        // 同じ線の重なりは、今までどおり 1 本にする
        body += "0 0 m 2 1 l S\n";
        let b = pdf(1000.0, 1000.0, "", &body);
        let at = std::time::Instant::now();
        assert_eq!(lines(&b, 0).unwrap().paths.len(), 40_000);
        assert!(at.elapsed().as_secs() < 8, "{:?}", at.elapsed());
    }

    #[test]
    fn 大きい図面の線が_0_05_mm_以内で取れる() {
        // T2。1800 × 1200 mm の四角と、4 本のベジエ曲線で書いた半径 400 mm の円
        let k = 72.0 / 25.4;
        let (c, r, q) = (pt(900.0, 600.0), 400.0, 400.0 * 0.5522847498);
        let mut b = format!(
            "0 0 0 RG 1 w\n{} {} {} {} re S\n",
            0.0,
            0.0,
            1800.0 * k,
            1200.0 * k
        );
        let p = |x: f64, y: f64| format!("{:.5} {:.5} ", (c.x + x) * k, (c.y + y) * k);
        b += &(p(r, 0.0) + "m\n");
        for (a, d, e) in [
            ((r, q), (q, r), (0.0, r)),
            ((-q, r), (-r, q), (-r, 0.0)),
            ((-r, -q), (-q, -r), (0.0, -r)),
            ((q, -r), (r, -q), (r, 0.0)),
        ] {
            b += &(p(a.0, a.1) + &p(d.0, d.1) + &p(e.0, e.1) + "c\n");
        }
        b += "h S\n";
        let file = pdf(1800.0 * k, 1200.0 * k, "", &b);
        let info = pages(&file).unwrap();
        assert!((info[0].w_mm - 1800.0).abs() < 0.01 && info[0].kind() == "線");
        let l = lines(&file, 0).unwrap().paths;
        assert_eq!(l.len(), 2);
        let bounds: Vec<_> = l.iter().map(|p| p.0.bounds().unwrap()).collect();
        assert!((bounds[0].w() - 1800.0).abs() < 0.01 && (bounds[0].h() - 1200.0).abs() < 0.01);
        // ベジエ曲線そのものとのずれ。円との違い (最大 0.11 mm) は PDF の側にある
        let circle = &l[1].0;
        assert!(
            circle.closed && circle.v.len() <= 40 && circle.v.iter().all(|v| v.bulge != 0.0),
            "{}",
            circle.v.len()
        );
        for i in 0..1000 {
            let t = i as f64 / 1000.0;
            let (p0, p1, p2, p3) = (pt(r, 0.0), pt(r, q), pt(q, r), pt(0.0, r));
            let s = 1.0 - t;
            let e = p0 * (s * s * s)
                + p1 * (3.0 * s * s * t)
                + p2 * (3.0 * s * t * t)
                + p3 * (t * t * t);
            assert!(circle.dist(pt(c.x + e.x, 1200.0 - c.y - e.y)) < 0.02);
        }
    }

    #[test]
    fn 白い地と文字を除き_破線を見分ける() {
        let b = "1 1 1 rg 0 0 500 500 re f\n0 0 0 RG 0 0 0 rg\n10 10 100 50 re B\n[5 3] 0 d 0 200 m 300 200 l S\n";
        let l = lines(&pdf(500.0, 500.0, "", b), 0).unwrap().paths;
        assert_eq!(
            l.iter().map(|p| (p.0.closed, p.1)).collect::<Vec<_>>(),
            [(true, false), (false, true)]
        );
        // 上下が画像と同じ向き (左上が原点) になる
        let y = l[0].0.bounds().unwrap();
        assert!(
            (y.max.y - 490.0 * MM_PER_PT).abs() < 1e-3 && (y.min.x - 10.0 * MM_PER_PT).abs() < 1e-3
        );
    }

    #[test]
    fn 回転したページと_単位の違うページも実寸になる() {
        let b = "0 0 0 RG 0 0 72 144 re S\n";
        let l = lines(&pdf(400.0, 300.0, "/Rotate 90", b), 0).unwrap().paths;
        let r = l[0].0.bounds().unwrap();
        assert!(
            (r.w() - 50.8).abs() < 1e-3 && (r.h() - 25.4).abs() < 1e-3,
            "{r:?}"
        );
        let f = pdf(400.0, 300.0, "/UserUnit 2", b);
        assert!((lines(&f, 0).unwrap().paths[0].0.bounds().unwrap().w() - 50.8).abs() < 1e-3);
        assert!((pages(&f).unwrap()[0].w_mm - 800.0 * MM_PER_PT).abs() < 1e-3);
    }

    #[test]
    fn 区切って画像にしても_ページ全体の画像と同じ() {
        let box_ = Rect::new(pt(10.0, 10.0), pt(60.0, 40.0));
        let f = write_page(100.0, 70.0, &[box_], &[(pt(0.0, 0.0), pt(100.0, 70.0))]);
        let (whole, _) = render(&f, 0, 100.0).unwrap();
        let mut got = vec![[0u8; 4]; (whole.w() * whole.h()) as usize];
        let mut n = 0;
        tiles(&f, 0, 100.0, (150, 90), |(x, y), pic| {
            n += 1;
            assert!(pic.w() <= 150 && pic.h() <= 90);
            for row in 0..pic.h() {
                for col in 0..pic.w() {
                    let (tx, ty) = (x + col, y + row);
                    if tx < whole.w() && ty < whole.h() {
                        got[(ty * whole.w() + tx) as usize] =
                            pic.px()[(row * pic.w() + col) as usize];
                    }
                }
            }
            Ok(())
        })
        .unwrap();
        assert!(n > 1);
        let off = whole
            .px()
            .iter()
            .zip(&got)
            .filter(|(a, b)| a[0].abs_diff(b[0]) > 8)
            .count();
        assert!(off * 1000 < got.len(), "{off} 画素違う");
    }

    #[test]
    fn 埋め込みの画像は_元の画素数で取れる() {
        let f = pdf(200.0, 200.0, "", "q 72 0 0 36 10 10 cm /I Do Q\n");
        let info = &pages(&f).unwrap()[0];
        assert_eq!(
            (info.images.as_slice(), info.kind()),
            (&[(40, 20)][..], "画像")
        );
        let i = images(&f, 0).unwrap();
        assert_eq!((i[0].0.w(), i[0].0.h()), (40, 20));
        assert_eq!((i[0].0.px()[0][0], i[0].0.px()[1][0]), (0, 255));
        assert!(
            (i[0].1 - 25.4 / 40.0).abs() < 1e-3,
            "1 画素が {} mm",
            i[0].1
        );
    }

    #[test]
    fn 大きすぎる画像は_取り出す前に断る() {
        let f = pdf(200.0, 200.0, "", "q 72 0 0 36 10 10 cm /I Do Q\n");
        let text = String::from_utf8_lossy(&f).replace("/Width 40", "/Width 40000");
        let text = text.replace("/Height 20", "/Height 40000");
        assert_eq!(pages(text.as_bytes()).unwrap()[0].images, [(40000, 40000)]);
        let e = images(text.as_bytes(), 0).err().unwrap();
        assert!(e.contains("大きすぎます"), "{e}");
        let e = render(text.as_bytes(), 0, 100.0).err().unwrap();
        assert!(e.contains("大きすぎて"), "{e}");
        // 細長い画像も、ページから見えない画像も見逃さない
        for (h, draw) in [("15", "/I Do "), ("40000", "")] {
            let f = pdf(200.0, 200.0, "", &format!("q 72 0 0 36 10 10 cm {draw}Q\n"));
            let text = String::from_utf8_lossy(&f).replace("/Width 40", "/Width 40000000");
            let text = text.replace("/Height 20", &format!("/Height {h}"));
            let e = render(text.as_bytes(), 0, 100.0).err().unwrap();
            assert!(e.contains("大きすぎて"), "{h}: {e}");
        }
        // 小さい値と略した書き方の大きい値を並べて、ごまかしても見逃さない
        let f = pdf(200.0, 200.0, "", "");
        let text = String::from_utf8_lossy(&f).replace("/Width 40", "/Width 40 /W 40000000");
        assert!(render(text.as_bytes(), 0, 100.0).is_err());
    }

    #[test]
    fn 自分で書いた_pdf_を画像にすると_大きさが合う() {
        let f = write_page(
            210.0,
            297.0,
            &[Rect::new(pt(20.0, 30.0), pt(120.0, 130.0))],
            &[],
        );
        let (p, mm) = render(&f, 0, 200.0).unwrap();
        assert!((p.w() as f64 * mm - 210.0).abs() < 0.3 && (p.h() as f64 * mm - 297.0).abs() < 0.3);
        let dark = |x: f64, y: f64| {
            p.px()[(y / mm) as usize * p.w() as usize + (x / mm) as usize][0] < 100
        };
        assert!(dark(21.0, 31.0) && dark(119.0, 129.0) && !dark(18.0, 31.0) && !dark(121.0, 129.0));
    }

    #[test]
    fn 壊れた_pdf_は理由を返す() {
        for bad in [&b""[..], b"%PDF-1.7\nabc", &[0u8; 100]] {
            assert!(pages(bad).is_err());
        }
        assert!(
            lines(&pdf(10.0, 10.0, "", ""), 5)
                .unwrap_err()
                .contains("ありません")
        );
    }
}
