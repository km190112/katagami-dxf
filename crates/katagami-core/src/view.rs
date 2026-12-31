//! 作業シートを画面に描く部品。画面の座標は、表示領域の左上を原点とする物理ピクセル。

use crate::geom::{Affine, Path, Pt, Rect, pt};
use crate::label::Font;
use crate::raster::{Picture, Rgba, par_rows};
use tiny_skia::{FillRule, Paint, PathBuilder, PixmapMut, Stroke, StrokeDash, Transform};

/// 1 mm あたりの画素の下限と上限
pub const MIN_ZOOM: f64 = 0.02;
pub const MAX_ZOOM: f64 = 1000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f64,
    pub ox: f64,
    pub oy: f64,
}

impl Default for View {
    fn default() -> Self {
        View {
            zoom: 1.0,
            ox: 0.0,
            oy: 0.0,
        }
    }
}

impl View {
    pub fn to_screen(&self, p: Pt) -> Pt {
        pt(p.x * self.zoom + self.ox, p.y * self.zoom + self.oy)
    }
    pub fn to_sheet(&self, p: Pt) -> Pt {
        pt((p.x - self.ox) / self.zoom, (p.y - self.oy) / self.zoom)
    }
    pub fn affine(&self) -> Affine {
        Affine {
            a: self.zoom,
            b: 0.0,
            c: 0.0,
            d: self.zoom,
            e: self.ox,
            f: self.oy,
        }
    }
    /// `at` (画面の座標) の下にある位置を動かさずに拡大・縮小する。
    pub fn zoom_at(&mut self, at: Pt, factor: f64) {
        let fixed = self.to_sheet(at);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.ox = at.x - fixed.x * self.zoom;
        self.oy = at.y - fixed.y * self.zoom;
    }
    pub fn pan(&mut self, d: Pt) {
        self.ox += d.x;
        self.oy += d.y;
    }
    /// `r` の全体が、余白付きで収まる表示にする。
    pub fn fit(screen: (u32, u32), r: Rect) -> View {
        let (sw, sh) = (screen.0.max(1) as f64, screen.1.max(1) as f64);
        let zoom =
            (0.92 * (sw / r.w().max(1e-6)).min(sh / r.h().max(1e-6))).clamp(MIN_ZOOM, MAX_ZOOM);
        let c = r.center();
        View {
            zoom,
            ox: sw / 2.0 - c.x * zoom,
            oy: sh / 2.0 - c.y * zoom,
        }
    }
}

pub struct Canvas<'a> {
    pub out: &'a mut [u8],
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Copy)]
pub struct Pen {
    pub color: Rgba,
    pub width: f32,
    /// 0 なら実線
    pub dash: f32,
}

pub const fn pen(color: Rgba, width: f32) -> Pen {
    Pen {
        color,
        width,
        dash: 0.0,
    }
}

/// 縮小した画像の 1 画素の読み方。
fn texel(px: &[Rgba], w: usize, h: usize, x: f64, y: f64, blend: bool) -> Rgba {
    if !blend {
        return px[(y as usize).min(h - 1) * w + (x as usize).min(w - 1)];
    }
    let (x, y) = ((x - 0.5).max(0.0), (y - 0.5).max(0.0));
    let (i, j) = ((x as usize).min(w - 1), (y as usize).min(h - 1));
    let (fx, fy) = (
        ((x - i as f64) * 256.0) as u32,
        ((y - j as f64) * 256.0) as u32,
    );
    let (fx, fy) = (fx.min(256), fy.min(256));
    let (i1, j1) = ((i + 1).min(w - 1), (j + 1).min(h - 1));
    let (a, b, c, d) = (
        px[j * w + i],
        px[j * w + i1],
        px[j1 * w + i],
        px[j1 * w + i1],
    );
    let mix = |k: usize| {
        let top = a[k] as u32 * (256 - fx) + b[k] as u32 * fx;
        let low = c[k] as u32 * (256 - fx) + d[k] as u32 * fx;
        ((top * (256 - fy) + low * fy) >> 16) as u8
    };
    [mix(0), mix(1), mix(2), 255]
}

impl Canvas<'_> {
    pub fn fill(&mut self, c: Rgba) {
        self.out.as_chunks_mut::<4>().0.fill(c);
    }

    fn map(&mut self) -> Option<PixmapMut<'_>> {
        PixmapMut::from_bytes(self.out, self.w, self.h)
    }

    /// `m` は画像の画素から画面への変換。`crop` は画面の座標の多角形。`fade` があれば、その明るさに近づけて薄く見せる。
    pub fn picture(&mut self, pic: &Picture, m: &Affine, crop: Option<&[Pt]>, fade: Option<u8>) {
        let Some(inv) = m.inverse() else { return };
        let corners = pic.bounds().corners().map(|c| m.apply(c));
        let Some(area) = Rect::of(crop.map_or(corners.to_vec(), |c| c.to_vec())) else {
            return;
        };
        let (w, h) = (self.w as usize, self.h as usize);
        let clamp = |v: f64, max: usize| v.clamp(0.0, max as f64) as usize;
        let (x0, x1) = (clamp(area.min.x.floor(), w), clamp(area.max.x.ceil(), w));
        let (y0, y1) = (clamp(area.min.y.floor(), h), clamp(area.max.y.ceil(), h));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // 1 画素ぶん進むごとに元の 0.75〜1.5 画素を見る段を選ぶ。これより粗いと細い線が抜ける
        let step = inv.mean_scale();
        let k = ((4.0 / 3.0 * step).log2().floor().max(0.0) as usize).min(pic.level_count() - 1);
        let (lw, lh, px) = pic.level(k);
        let (lw, lh) = (lw as usize, lh as usize);
        // 縮小した段は端数を切り捨てているので、実際の比で割る
        let (kx, ky) = (lw as f64 / pic.w() as f64, lh as f64 / pic.h() as f64);
        let blend = step > 1.0;
        let edges: Vec<(Pt, Pt)> = crop
            .map(|c| (0..c.len()).map(|i| (c[i], c[(i + 1) % c.len()])).collect())
            .unwrap_or_default();
        let rows = &mut self.out[y0 * w * 4..y1 * w * 4];
        par_rows(rows.as_chunks_mut::<4>().0, w, |row, line| {
            let y = (y0 + row) as f64 + 0.5;
            let mut cuts: Vec<f64> = if crop.is_some() {
                edges
                    .iter()
                    .filter(|(a, b)| (a.y > y) != (b.y > y))
                    .map(|(a, b)| (b.x - a.x) * (y - a.y) / (b.y - a.y) + a.x)
                    .collect()
            } else {
                vec![x0 as f64, x1 as f64]
            };
            cuts.sort_by(f64::total_cmp);
            for span in cuts.as_chunks::<2>().0 {
                let (from, to) = (
                    clamp((span[0] - 0.5).ceil(), w),
                    clamp((span[1] - 0.5).ceil(), w),
                );
                let start = inv.apply(pt(from as f64 + 0.5, y));
                for (i, d) in line[from..to.max(from)].iter_mut().enumerate() {
                    let u = (start.x + inv.a * i as f64) * kx;
                    let v = (start.y + inv.b * i as f64) * ky;
                    if u < 0.0 || v < 0.0 || u >= lw as f64 || v >= lh as f64 {
                        continue;
                    }
                    let c = texel(px, lw, lh, u, v, blend);
                    *d = match fade {
                        Some(to) => c.map(|v| ((v as u32 + to as u32 * 2) / 3) as u8),
                        None => c,
                    };
                    d[3] = 255;
                }
            }
        });
    }

    /// 折れ線を描く。画面の外の部分は、つながりを保ったまま省く。
    pub fn lines(&mut self, points: &[Pt], closed: bool, pen: Pen) {
        if points.len() < 2 {
            return;
        }
        let (fw, fh) = (self.w as f64, self.h as f64);
        let mut path = PathBuilder::new();
        let mut down = false;
        let n = points.len();
        let mut any = false;
        for i in 0..if closed { n } else { n - 1 } {
            let (a, b) = (points[i], points[(i + 1) % n]);
            let outside = a.x.max(b.x) < -8.0
                || a.y.max(b.y) < -8.0
                || a.x.min(b.x) > fw + 8.0
                || a.y.min(b.y) > fh + 8.0;
            if outside {
                down = false;
                continue;
            }
            // 大きく拡大したときの、桁の大きすぎる座標を避ける
            let (a, b) = match clip_line(a, b, Rect::new(pt(-2e3, -2e3), pt(fw + 2e3, fh + 2e3))) {
                Some(l) => l,
                None => {
                    down = false;
                    continue;
                }
            };
            if !down {
                path.move_to(a.x as f32, a.y as f32);
            }
            path.line_to(b.x as f32, b.y as f32);
            down = b == points[(i + 1) % n];
            any = true;
        }
        if !any {
            return;
        }
        let Some(path) = path.finish() else { return };
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color_rgba8(pen.color[0], pen.color[1], pen.color[2], pen.color[3]);
        let stroke = Stroke {
            width: pen.width,
            dash: (pen.dash > 0.0)
                .then(|| StrokeDash::new(vec![pen.dash, pen.dash], 0.0))
                .flatten(),
            ..Stroke::default()
        };
        if let Some(mut map) = self.map() {
            map.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    /// `m` で画面へ移してから線を描く。
    pub fn path(&mut self, p: &Path, m: &Affine, pen: Pen) {
        if let Some(b) = p
            .bounds()
            .and_then(|b| Rect::of(b.corners().map(|c| m.apply(c))))
            && !b
                .grow(8.0)
                .touches(&Rect::new(pt(0.0, 0.0), pt(self.w as f64, self.h as f64)))
        {
            return;
        }
        let pts: Vec<Pt> = p
            .flatten(0.15 / m.mean_scale().max(1e-9))
            .iter()
            .map(|q| m.apply(*q))
            .collect();
        self.lines(&pts, p.closed, pen);
    }

    pub fn polygon(&mut self, points: &[Pt], c: Rgba) {
        self.shape(&[points.to_vec()], c);
    }

    fn shape(&mut self, rings: &[Vec<Pt>], c: Rgba) {
        let mut b = PathBuilder::new();
        for r in rings.iter().filter(|r| r.len() > 2) {
            let far = |v: f64| v.clamp(-1e5, 1e5) as f32;
            b.move_to(far(r[0].x), far(r[0].y));
            r[1..].iter().for_each(|p| b.line_to(far(p.x), far(p.y)));
            b.close();
        }
        let Some(path) = b.finish() else { return };
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
        if let Some(mut map) = self.map() {
            map.fill_path(
                &path,
                &paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
        }
    }

    pub fn rect(&mut self, r: Rect, p: Pen) {
        self.lines(&r.corners(), true, p);
    }

    /// 点の印。白い縁を付けて、暗い写真の上でも見えるようにする。
    pub fn dot(&mut self, at: Pt, r: f64, c: Rgba) {
        let sq = |r: f64| Rect::new(at - pt(r, r), at + pt(r, r)).corners();
        self.polygon(&sq(r + 1.0), [255; 4]);
        self.polygon(&sq(r), c);
    }

    /// 閉じた線の中を塗る。
    pub fn fill_paths(&mut self, paths: &[Path], m: &Affine, c: Rgba) {
        let tol = 0.2 / m.mean_scale().max(1e-9);
        let rings: Vec<Vec<Pt>> = paths
            .iter()
            .map(|p| p.flatten(tol).iter().map(|q| m.apply(*q)).collect())
            .collect();
        self.shape(&rings, c);
    }

    /// 下地の付いた小さな文字。`at` は左上。色は文字、下地の順。
    pub fn text(&mut self, font: &Font, s: &str, at: Pt, size: f64, (c, back): (Rgba, Rgba)) {
        let (paths, w, _) = font.outline(s, size);
        self.polygon(
            &Rect::new(at, at + pt(w + 8.0, size * 1.35)).corners(),
            back,
        );
        let m = Affine {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: -1.0,
            e: at.x + 4.0,
            f: at.y + size * 1.02,
        };
        self.fill_paths(&paths, &m, c);
    }
}

/// 線分のうち `r` に入る部分。
fn clip_line(a: Pt, b: Pt, r: Rect) -> Option<(Pt, Pt)> {
    if r.contains(a) && r.contains(b) {
        return Some((a, b));
    }
    let d = b - a;
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-d.x, a.x - r.min.x),
        (d.x, r.max.x - a.x),
        (-d.y, a.y - r.min.y),
        (d.y, r.max.y - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then(|| {
        (
            if t0 > 0.0 { a.lerp(b, t0) } else { a },
            if t1 < 1.0 { a.lerp(b, t1) } else { b },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba = [200, 0, 0, 255];

    fn draw(w: u32, h: u32, f: impl FnOnce(&mut Canvas<'_>)) -> impl Fn(u32, u32) -> Rgba {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let mut c = Canvas {
            out: &mut buf,
            w,
            h,
        };
        c.fill([9, 9, 9, 255]);
        f(&mut c);
        move |x, y| buf.as_chunks::<4>().0[(y * w + x) as usize]
    }

    #[test]
    fn 拡大してもカーソルの下の位置は動かず_上限と下限で止まる() {
        let mut v = View::fit((800, 600), Rect::new(pt(0.0, 0.0), pt(1800.0, 1200.0)));
        let at = pt(123.0, 456.0);
        let before = v.to_sheet(at);
        for k in [1.7, 1e9, 1e-12, 3.0] {
            v.zoom_at(at, k);
            assert!((MIN_ZOOM..=MAX_ZOOM).contains(&v.zoom) && v.to_sheet(at).dist(before) < 1e-6);
        }
        assert!(v.to_screen(v.to_sheet(pt(5.0, 6.0))).dist(pt(5.0, 6.0)) < 1e-9);
    }

    #[test]
    fn 全体表示では四隅が画面に収まる() {
        for s in [(800, 600), (300, 900)] {
            let r = Rect::new(pt(-50.0, 20.0), pt(1800.0, 1200.0));
            let v = View::fit(s, r);
            let screen = Rect::new(pt(0.0, 0.0), pt(s.0 as f64, s.1 as f64));
            assert!(r.corners().iter().all(|c| screen.contains(v.to_screen(*c))));
        }
    }

    /// 左半分が黒、右半分が白の画像。
    fn half(w: u32, h: u32) -> Picture {
        let px = (0..w * h)
            .map(|i| {
                if i % w < w / 2 {
                    [0, 0, 0, 255]
                } else {
                    [255; 4]
                }
            })
            .collect();
        Picture::new(w, h, px).unwrap()
    }

    #[test]
    fn 画像は_拡大と縮小と回転のどれでも正しい位置に出る() {
        for (w, h, k) in [
            (10u32, 8u32, 10.0),
            (100, 80, 1.0),
            (1500, 1200, 1.0 / 15.0),
        ] {
            let p = half(w, h);
            let m = Affine::scale(k, k).then(&Affine::translate(pt(20.0, 10.0)));
            let at = draw(200, 120, |c| c.picture(&p, &m, None, None));
            assert_eq!(
                (at(22, 12)[0], at(68, 50)[0], at(72, 50)[0], at(118, 88)[0]),
                (0, 0, 255, 255),
                "{k}"
            );
            assert_eq!((at(18, 50)[0], at(122, 50)[0], at(60, 92)[0]), (9, 9, 9));
            // 90 度回すと、上下に分かれる
            let r = Affine::scale(k, k)
                .then(&Affine::rotate(std::f64::consts::FRAC_PI_2))
                .then(&Affine::translate(pt(100.0, 10.0)));
            let at = draw(200, 120, |c| c.picture(&p, &r, None, None));
            assert_eq!((at(60, 57)[0], at(60, 63)[0]), (0, 255), "{k}");
        }
    }

    #[test]
    fn 切り抜いた形の外には描かない() {
        let p = half(100, 100);
        let tri = [pt(0.0, 0.0), pt(100.0, 0.0), pt(0.0, 100.0)];
        let at = draw(100, 100, |c| {
            c.picture(&p, &Affine::IDENTITY, Some(&tri), None)
        });
        assert_eq!((at(10, 10)[0], at(80, 10)[0], at(80, 80)[0]), (0, 255, 9));
    }

    #[test]
    fn 縮小しても細い線は消えない() {
        let (w, h) = (2000u32, 64u32);
        let px = (0..w * h)
            .map(|i| {
                if i % w % 37 == 5 {
                    [0, 0, 0, 255]
                } else {
                    [255; 4]
                }
            })
            .collect();
        let pic = Picture::new(w, h, px).unwrap();
        for zoom in [0.95, 0.7, 0.51, 0.3] {
            let sw = (w as f64 * zoom) as u32;
            let at = draw(sw, 10, |c| {
                c.picture(&pic, &Affine::scale(zoom, zoom), None, None)
            });
            for line in (5..w - 37).step_by(37) {
                let c = ((line as f64 + 0.5) * zoom) as u32;
                let dark = (c.saturating_sub(1)..=c + 1)
                    .map(|x| at(x, 5)[0])
                    .min()
                    .unwrap();
                assert!(dark < 235, "倍率 {zoom} で {line} の線が消えた ({dark})");
            }
        }
    }

    #[test]
    fn 線は_両端がはるか画面の外でも途中が見える() {
        for far in [100.0, 1e7] {
            let at = draw(100, 100, |c| {
                c.lines(
                    &[pt(-far, 50.5), pt(100.0 + far, 50.5)],
                    false,
                    pen(RED, 2.0),
                )
            });
            assert_eq!(at(50, 50)[0], 200, "{far}");
            assert_eq!(at(50, 60)[0], 9);
        }
    }

    #[test]
    fn 文字と塗りが_画面の中に出る() {
        let f = Font::system().unwrap();
        let at = draw(200, 60, |c| {
            c.text(
                &f,
                "個別 12.5 mm",
                pt(10.0, 10.0),
                20.0,
                ([0, 0, 0, 255], [255, 255, 255, 225]),
            )
        });
        let dark = (0..200)
            .flat_map(|x| (0..60).map(move |y| (x, y)))
            .filter(|(x, y)| at(*x, *y)[0] < 5)
            .count();
        assert!(dark > 150, "{dark}");
    }
}
