//! 写真の読み込みと、傾き・レンズの補正。

use crate::geom::{Path, Pt, Rect, pt};
use crate::pdf::guard;
use crate::raster::{Picture, Rgba, par_rows, solve};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::Cursor;

/// 写真に記録された撮影の情報。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shot {
    pub camera: String,
    pub lens: String,
    /// 焦点距離 (mm)
    pub focal: Option<f64>,
}

impl Shot {
    pub fn is_known(&self) -> bool {
        !self.camera.is_empty() || self.focal.is_some()
    }
}

/// 開ける画素数の上限 (1 億 2 千万画素)
pub const MAX_PIXELS: u64 = 120_000_000;
/// 1 つの作業に入れられる画像の、画素数の合計の上限 (メモリで約 10 GB)。補正した後の画像も数える
pub const MAX_TOTAL_PIXELS: u64 = 2_500_000_000;
/// 1 つの作業に入れられる画像ファイルの、大きさの合計の上限
pub const MAX_TOTAL_BYTES: u64 = 4 << 30;
/// 画像ファイル 1 つの上限。作業ファイルから読み戻すときの上限と同じ
pub const MAX_FILE: u64 = 1 << 30;
pub const TOO_MANY: &str = "画像の合計が大きすぎます。使わない画像を消すか、作業を分けてください。";

/// 画像ファイルを開き、写真に記録された向きに直す。
pub fn open(bytes: &[u8]) -> Result<(Picture, Shot), String> {
    if bytes.len() > 12 && &bytes[4..8] == b"ftyp" {
        return Err("HEIC などの形式には、まだ対応していません。iPhone では「設定 → カメラ → フォーマット → 互換性優先」にして撮るか、写真を JPEG で書き出してください。".into());
    }
    if bytes.len() as u64 > MAX_FILE {
        return Err("画像ファイルが 1 GB を超えています。小さくしてから開いてください。".into());
    }
    guard(|| {
        let reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| "画像ファイルを読めませんでした。")?;
        if reader.format().is_none() {
            return Err(
                "この形式の画像は開けません。JPEG・PNG・BMP・TIFF のどれかに変えてください。"
                    .into(),
            );
        }
        let (w, h) = reader.into_dimensions().map_err(why)?;
        if w as u64 * h as u64 > MAX_PIXELS {
            return Err(format!(
                "画像が大きすぎます（{w} × {h} 画素）。1 億 2 千万画素以下にしてください。"
            ));
        }
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| "画像ファイルを読めませんでした。")?;
        reader.no_limits();
        let img = reader.decode().map_err(why)?.into_rgba8();
        let (w, h) = img.dimensions();
        let px: Vec<Rgba> = img.as_raw().as_chunks::<4>().0.to_vec();
        drop(img);
        let (turn, shot) = exif_of(bytes);
        let (w, h, px) = orient(w, h, px, turn);
        let pic = Picture::new(w, h, px).ok_or("画像の大きさが 0 です。")?;
        Ok((pic, shot))
    })
}

fn why(e: image::ImageError) -> String {
    match e {
        image::ImageError::Unsupported(_) => {
            "この形式の画像は開けません。JPEG・PNG・BMP・TIFF のどれかに変えてください。".into()
        }
        image::ImageError::IoError(_) | image::ImageError::Decoding(_) => {
            "画像ファイルが壊れているか、途中で切れています。元の写真から写し直してください。"
                .into()
        }
        _ => "画像を開けませんでした。別のソフトで開けるか確かめてください。".to_string(),
    }
}

fn exif_of(bytes: &[u8]) -> (u32, Shot) {
    use exif::{In, Tag, Value};
    let Ok(e) = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) else {
        return (1, Shot::default());
    };
    let text = |tag| match e.get_field(tag, In::PRIMARY).map(|f| &f.value) {
        Some(Value::Ascii(v)) => v
            .first()
            .map(|b| {
                String::from_utf8_lossy(b)
                    .trim_matches(['\0', ' '])
                    .to_string()
            })
            .unwrap_or_default(),
        _ => String::new(),
    };
    let focal = match e.get_field(Tag::FocalLength, In::PRIMARY).map(|f| &f.value) {
        Some(Value::Rational(v)) => v
            .first()
            .map(|r| r.to_f64())
            .filter(|f| f.is_finite() && *f > 0.0),
        _ => None,
    };
    let turn = e
        .get_field(Tag::Orientation, In::PRIMARY)
        .and_then(|f| f.value.get_uint(0));
    (
        turn.unwrap_or(1),
        Shot {
            camera: text(Tag::Model),
            lens: text(Tag::LensModel),
            focal,
        },
    )
}

/// 記録された向き (1〜8) のとおりに回す・裏返す。
fn orient(w: u32, h: u32, px: Vec<Rgba>, turn: u32) -> (u32, u32, Vec<Rgba>) {
    if !(2..=8).contains(&turn) {
        return (w, h, px);
    }
    let (nw, nh) = if turn >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![[0u8; 4]; px.len()];
    let (sw, sh) = (w as usize, h as usize);
    par_rows(&mut out, nw as usize, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            let (sx, sy) = match turn {
                2 => (sw - 1 - x, y),
                3 => (sw - 1 - x, sh - 1 - y),
                4 => (x, sh - 1 - y),
                5 => (y, x),
                6 => (y, sh - 1 - x),
                7 => (sw - 1 - y, sh - 1 - x),
                _ => (sw - 1 - y, x),
            };
            *d = px[sy * sw + sx];
        }
    });
    (nw, nh, out)
}

/// 4 点の対応から求めた、平面から平面への変換。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography(pub [f64; 9]);

impl Homography {
    pub fn from_quad(from: [Pt; 4], to: [Pt; 4]) -> Option<Homography> {
        let mut a = [[0.0; 8]; 8];
        let mut b = [0.0; 8];
        for i in 0..4 {
            let (p, q) = (from[i], to[i]);
            a[i * 2] = [p.x, p.y, 1.0, 0.0, 0.0, 0.0, -p.x * q.x, -p.y * q.x];
            a[i * 2 + 1] = [0.0, 0.0, 0.0, p.x, p.y, 1.0, -p.x * q.y, -p.y * q.y];
            (b[i * 2], b[i * 2 + 1]) = (q.x, q.y);
        }
        let h = solve(a, b)?;
        Some(Homography([
            h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0,
        ]))
    }

    /// 5 点以上に最小二乗で合わせる。
    pub fn fit(pairs: &[(Pt, Pt)]) -> Option<Homography> {
        if pairs.len() < 4 {
            return None;
        }
        // 桁をそろえてから解く
        let norm = |f: &dyn Fn(&(Pt, Pt)) -> Pt| -> Option<(Pt, f64)> {
            let n = pairs.len() as f64;
            let c = pairs.iter().fold(pt(0.0, 0.0), |a, p| a + f(p)) * (1.0 / n);
            let s = pairs.iter().map(|p| f(p).dist(c)).sum::<f64>() / n;
            (s > 1e-12).then_some((c, 1.0 / s))
        };
        let ((cp, sp), (cq, sq)) = (norm(&|p| p.0)?, norm(&|p| p.1)?);
        let rows: Vec<([f64; 8], f64)> = pairs
            .iter()
            .flat_map(|(p, q)| {
                let (p, q) = ((*p - cp) * sp, (*q - cq) * sq);
                [
                    ([p.x, p.y, 1.0, 0.0, 0.0, 0.0, -p.x * q.x, -p.y * q.x], q.x),
                    ([0.0, 0.0, 0.0, p.x, p.y, 1.0, -p.x * q.y, -p.y * q.y], q.y),
                ]
            })
            .collect();
        let h = crate::raster::least_squares(&rows)?;
        let h = Homography([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0]);
        let before = Homography([sp, 0.0, -cp.x * sp, 0.0, sp, -cp.y * sp, 0.0, 0.0, 1.0]);
        let after = Homography([1.0 / sq, 0.0, cq.x, 0.0, 1.0 / sq, cq.y, 0.0, 0.0, 1.0]);
        Some(before.then(&h).then(&after))
    }

    /// 先に self、次に next。
    pub fn then(&self, next: &Homography) -> Homography {
        let (a, b) = (&next.0, &self.0);
        let mut m = [0.0; 9];
        for r in 0..3 {
            for c in 0..3 {
                m[r * 3 + c] = (0..3).map(|k| a[r * 3 + k] * b[k * 3 + c]).sum();
            }
        }
        Homography(m)
    }

    /// 3 つめの値が 0 以下なら、カメラの後ろ側。
    fn raw(&self, p: Pt) -> (Pt, f64) {
        let h = &self.0;
        let w = h[6] * p.x + h[7] * p.y + h[8];
        (
            pt(
                (h[0] * p.x + h[1] * p.y + h[2]) / w,
                (h[3] * p.x + h[4] * p.y + h[5]) / w,
            ),
            w,
        )
    }
    pub fn apply(&self, p: Pt) -> Pt {
        self.raw(p).0
    }
    pub fn inverse(&self) -> Option<Homography> {
        let m = &self.0;
        let c = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
        let det = m[0] * c(4, 5, 7, 8) - m[1] * c(3, 5, 6, 8) + m[2] * c(3, 4, 6, 7);
        if det.abs() < 1e-300 {
            return None;
        }
        let i = [
            c(4, 5, 7, 8),
            -c(1, 2, 7, 8),
            c(1, 2, 4, 5),
            -c(3, 5, 6, 8),
            c(0, 2, 6, 8),
            -c(0, 2, 3, 5),
            c(3, 4, 6, 7),
            -c(0, 1, 6, 7),
            c(0, 1, 3, 4),
        ];
        let k = if i[8].abs() > 1e-300 { i[8] } else { det };
        Some(Homography(i.map(|v| v / k)))
    }
}

/// 周りの 4 画素から混ぜて読む。画像の外は白。
fn bilinear(px: &[Rgba], w: usize, h: usize, p: Pt) -> Rgba {
    let (x, y) = (p.x - 0.5, p.y - 0.5);
    if !(x > -1.0 && y > -1.0 && x < w as f64 && y < h as f64) {
        return [255; 4];
    }
    let (x, y) = (x.clamp(0.0, (w - 1) as f64), y.clamp(0.0, (h - 1) as f64));
    let (i, j) = (x as usize, y as usize);
    let (fx, fy) = (
        ((x - i as f64) * 256.0) as u32,
        ((y - j as f64) * 256.0) as u32,
    );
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
        ((top * (256 - fy) + low * fy + 32768) >> 16) as u8
    };
    [mix(0), mix(1), mix(2), 255]
}

fn remap(src: &Picture, w: u32, h: u32, f: impl Fn(Pt) -> Pt + Sync) -> Option<Picture> {
    let mut out = vec![[0u8; 4]; w as usize * h as usize];
    let (sw, sh) = (src.w() as usize, src.h() as usize);
    par_rows(&mut out, w as usize, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            *d = bilinear(src.px(), sw, sh, f(pt(x as f64 + 0.5, y as f64 + 0.5)));
        }
    });
    Picture::new(w, h, out)
}

/// 大きさの分かる四角の四隅から、真上から見た画像にする。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tilt {
    /// 左上から時計回り。画像の座標
    pub corners: [Pt; 4],
    pub w_mm: f64,
    pub h_mm: f64,
}

/// 左上から時計回りに並べ直す。
pub fn order_corners(mut c: [Pt; 4]) -> [Pt; 4] {
    let m = c.iter().fold(pt(0.0, 0.0), |a, b| a + *b) * 0.25;
    c.sort_by(|a, b| (*a - m).angle().total_cmp(&(*b - m).angle()));
    let first = (0..4)
        .min_by(|a, b| (c[*a].x + c[*a].y).total_cmp(&(c[*b].x + c[*b].y)))
        .unwrap_or(0);
    c.rotate_left(first);
    c
}

/// 戻り値の 2 つめは 1 画素の大きさ (mm)。
pub fn correct_tilt(src: &Picture, t: &Tilt) -> Result<(Picture, f64), String> {
    if !(t.w_mm > 0.0 && t.h_mm > 0.0) {
        return Err("四角の幅と高さを mm で入れてください。".into());
    }
    let c = order_corners(t.corners);
    let turn = |i: usize| (c[(i + 1) % 4] - c[i]).cross(c[(i + 2) % 4] - c[(i + 1) % 4]);
    let shortest = (0..4)
        .map(|i| c[i].dist(c[(i + 1) % 4]))
        .fold(f64::INFINITY, f64::min);
    if (0..4).any(|i| turn(i) <= 0.0) || shortest < 10.0 {
        return Err(
            "四隅の置き方が四角になっていません。四角の角に 1 つずつ置き直してください。".into(),
        );
    }
    let real = [
        pt(0.0, 0.0),
        pt(t.w_mm, 0.0),
        pt(t.w_mm, t.h_mm),
        pt(0.0, t.h_mm),
    ];
    let to_mm = Homography::from_quad(c, real).ok_or("四隅から傾きを計算できませんでした。")?;
    // 元の写真の細かさを落とさない
    let fine = [
        (0, 1, t.w_mm),
        (1, 2, t.h_mm),
        (3, 2, t.w_mm),
        (0, 3, t.h_mm),
    ]
    .map(|(a, b, mm)| c[a].dist(c[b]) / mm)
    .into_iter()
    .fold(0.0, f64::max);
    // 写真の全体を含めるが、四角から離れた所はぼけて使えないので広げすぎない
    let limit = Rect::new(real[0], real[2]).grow(t.w_mm.max(t.h_mm) * 1.5);
    let front = to_mm.raw(c[0]).1.signum();
    let edge = Path::rect(src.bounds());
    let seen = crate::fit::resample(&edge, (src.w() + src.h()) as f64 / 200.0)
        .into_iter()
        .filter_map(|p| {
            let (q, w) = to_mm.raw(p);
            (w * front > 1e-6).then_some(q)
        })
        .fold(Rect::new(real[0], real[2]), Rect::with);
    let area = Rect {
        min: pt(seen.min.x.max(limit.min.x), seen.min.y.max(limit.min.y)),
        max: pt(seen.max.x.min(limit.max.x), seen.max.y.min(limit.max.y)),
    };
    let k = fine.min((60e6 / (area.w() * area.h())).sqrt());
    let (w, h) = ((area.w() * k).ceil() as u32, (area.h() * k).ceil() as u32);
    let back = Homography::from_quad(real, c).ok_or("四隅から傾きを計算できませんでした。")?;
    // 極端に細長い四角でも、画素の数が 6000 万ほどで収まるようにする
    let out = remap(src, w.clamp(1, 60_000), h.clamp(1, 60_000), |p| {
        let (q, w) = back.raw(area.min + p * (1.0 / k));
        if w > 0.0 { q } else { pt(-10.0, -10.0) }
    });
    Ok((out.ok_or("画像を作れませんでした。")?, 1.0 / k))
}

/// カメラとレンズと倍率の組ごとに作る設定。長さは画像の長い辺を 1 とする。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lens {
    pub name: String,
    pub shot: Shot,
    pub w: u32,
    pub h: u32,
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    /// k1, k2, p1, p2, k3
    pub k: [f64; 5],
    /// 計算後に残った歪み (画素)。平均と最大
    pub rest: f64,
    pub worst: f64,
    pub photos: usize,
}

impl Lens {
    /// 歪みのない位置から、写真の上の位置を求める。
    fn distort(&self, u: f64, v: f64) -> Pt {
        let [k1, k2, p1, p2, k3] = self.k;
        let r = u * u + v * v;
        let d = 1.0 + r * (k1 + r * (k2 + r * k3));
        pt(
            self.fx * (u * d + 2.0 * p1 * u * v + p2 * (r + 2.0 * u * u)) + self.cx,
            self.fy * (v * d + p1 * (r + 2.0 * v * v) + 2.0 * p2 * u * v) + self.cy,
        )
    }

    /// この写真に使えるか。使えない・確かめられないときは理由を返す。
    pub fn mismatch(&self, w: u32, h: u32, shot: &Shot) -> Option<String> {
        let (a, b) = (self.w as f64 / self.h as f64, w as f64 / h as f64);
        if (a / b - 1.0).abs() > 0.01 && (a * b - 1.0).abs() > 0.01 {
            return Some("画像の縦横比が、設定を作ったときと違います。".into());
        }
        if !shot.is_known() {
            return Some("この画像には撮影の情報がなく、同じカメラか確かめられません。".into());
        }
        if self.shot.is_known() {
            if shot.camera != self.shot.camera {
                return Some(format!(
                    "カメラが違います（設定は「{}」、写真は「{}」）。",
                    self.shot.camera, shot.camera
                ));
            }
            if let (Some(a), Some(b)) = (self.shot.focal, shot.focal)
                && (a / b - 1.0).abs() > 0.02
            {
                return Some(format!(
                    "倍率（焦点距離）が違います（設定は {a:.1} mm、写真は {b:.1} mm）。"
                ));
            }
        }
        None
    }

    /// 歪みを直した画像。大きさは変わらない。
    pub fn correct(&self, src: &Picture) -> Option<Picture> {
        let size = src.w().max(src.h()) as f64;
        // 縦に構えて撮った写真は、設定のほうを回して合わせる
        let turned = (self.w > self.h) != (src.w() > src.h()) && self.w != self.h;
        let w = src.w() as f64 / size;
        remap(src, src.w(), src.h(), |p| {
            let p = p * (1.0 / size);
            if turned {
                // 時計回りに 90 度回した写真とみなす
                let q = pt(p.y, w - p.x);
                let d = self.distort((q.x - self.cx) / self.fx, (q.y - self.cy) / self.fy);
                pt(w - d.y, d.x) * size
            } else {
                self.distort((p.x - self.cx) / self.fx, (p.y - self.cy) / self.fy) * size
            }
        })
    }
}

/// 市松模様の印刷用の紙。1 ますの大きさは mm。下に長さを確かめる線を付ける。
pub fn grid_sheet(w: f64, h: f64, cell: f64) -> Vec<u8> {
    let (nx, ny) = (((w - 20.0) / cell) as usize, ((h - 40.0) / cell) as usize);
    let (x0, y0) = ((w - nx as f64 * cell) / 2.0, 12.0);
    let fills: Vec<Rect> = (0..nx * ny)
        .filter(|i| (i % nx + i / nx) % 2 == 0)
        .map(|i| {
            let p = pt(x0 + (i % nx) as f64 * cell, y0 + (i / nx) as f64 * cell);
            Rect::new(p, p + pt(cell, cell))
        })
        .collect();
    let y = h - 15.0;
    let bar = ((w - 20.0) / 50.0).floor() * 50.0;
    let x = (w - bar) / 2.0;
    let mut lines = vec![(pt(x, y), pt(x + bar, y))];
    for i in 0..=(bar / 10.0) as usize {
        let long = if i % 5 == 0 { 5.0 } else { 2.5 };
        lines.push((
            pt(x + i as f64 * 10.0, y - long),
            pt(x + i as f64 * 10.0, y),
        ));
    }
    crate::pdf::write_page(w, h, &fills, &lines)
}

/// 市松模様のますの角。(列, 行) と画像の上の位置。
pub type Grid = Vec<((i32, i32), Pt)>;

/// 写真から市松模様の角を探し、並びの番号を付ける。
pub fn find_grid(pic: &Picture) -> Option<Grid> {
    let k = (0..pic.level_count()).find(|k| pic.level(*k).0.max(pic.level(*k).1) <= 2000)?;
    // 細かすぎる模様は縮小すると消えるので、見つからなければ 1 段細かい画像で試す
    let grids = [Some(k), k.checked_sub(1)]
        .into_iter()
        .flatten()
        .filter_map(|k| find_grid_at(pic, k));
    grids.max_by_key(|g| g.len())
}

fn find_grid_at(pic: &Picture, k: usize) -> Option<Grid> {
    let (w, h, px) = pic.level(k);
    let (w, h) = (w as usize, h as usize);
    if w < 40 || h < 40 {
        return None;
    }
    let gray = blur(
        &px.iter()
            .map(|p| (p[0] as f32 + p[1] as f32 * 2.0 + p[2] as f32) / 4.0)
            .collect::<Vec<_>>(),
        w,
        h,
    );
    // 角のまわりの円周 16 点を見る。向かい合う所が同じ色、直角の所が反対の色なら角
    const RING: [(i32, i32); 16] = [
        (0, -5),
        (2, -5),
        (3, -3),
        (5, -2),
        (5, 0),
        (5, 2),
        (3, 3),
        (2, 5),
        (0, 5),
        (-2, 5),
        (-3, 3),
        (-5, 2),
        (-5, 0),
        (-5, -2),
        (-3, -3),
        (-2, -5),
    ];
    let mut score = vec![0f32; w * h];
    par_rows(&mut score, w, |y, row| {
        if y < 6 || y + 6 >= h {
            return;
        }
        for x in 6..w - 6 {
            let v =
                RING.map(|(dx, dy)| gray[(y as i32 + dy) as usize * w + (x as i32 + dx) as usize]);
            let sum: f32 = (0..4)
                .map(|n| (v[n] + v[n + 8] - v[n + 4] - v[n + 12]).abs())
                .sum();
            let diff: f32 = (0..8).map(|n| (v[n] - v[n + 8]).abs()).sum();
            let i = y * w + x;
            let local = (gray[i] + gray[i - 1] + gray[i + 1] + gray[i - w] + gray[i + w]) / 5.0;
            let mean = (v.iter().sum::<f32>() / 16.0 - local).abs() * 16.0;
            row[x] = sum - diff - mean;
        }
    });
    let mut found: Vec<(f32, Pt)> = Vec::new();
    for y in 6..h - 6 {
        for x in 6..w - 6 {
            let s = score[y * w + x];
            if s > 40.0
                && (-4i32..=4).all(|dy| {
                    (-4i32..=4).all(|dx| {
                        let o = score[(y as i32 + dy) as usize * w + (x as i32 + dx) as usize];
                        o < s || (o == s && (dy, dx) >= (0, 0))
                    })
                })
            {
                found.push((s, pt(x as f64 + 0.5, y as f64 + 0.5)));
            }
        }
    }
    let top = found.iter().map(|f| f.0).fold(0.0, f32::max);
    let mut found: Vec<Pt> = found
        .into_iter()
        .filter(|f| f.0 > top * 0.2)
        .map(|f| f.1)
        .collect();
    if found.len() < 16 {
        return None;
    }
    let scale = (1u32 << k) as f64;
    for p in &mut found {
        *p = *p * scale;
    }
    let numbered = number(&found)?;
    // 位置を細かく求め直す。窓の広さは、ますの大きさに合わせる
    let at: HashMap<(i32, i32), Pt> = numbered.iter().map(|(k, i)| (*k, found[*i])).collect();
    let mut out: Grid = at
        .iter()
        .filter_map(|(k, p)| {
            let near = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .filter_map(|d| at.get(&(k.0 + d.0, k.1 + d.1)))
                .map(|q| q.dist(*p))
                .fold(f64::INFINITY, f64::min);
            let reach = (near * 0.3).clamp(3.0, 24.0);
            refine(pic, *p, reach).map(|q| (*k, q))
        })
        .collect();
    out.sort_by_key(|g| (g.0.1, g.0.0));
    let span = |f: fn(&(i32, i32)) -> i32| {
        let v: Vec<i32> = out.iter().map(|g| f(&g.0)).collect();
        v.iter().max().zip(v.iter().min()).map_or(0, |(a, b)| a - b)
    };
    (out.len() >= 20 && span(|k| k.0) >= 3 && span(|k| k.1) >= 3).then_some(out)
}

fn blur(v: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut a = v.to_vec();
    par_rows(&mut a, w, |y, row| {
        let s = &v[y * w..][..w];
        for x in 1..w - 1 {
            row[x] = (s[x - 1] + 2.0 * s[x] + s[x + 1]) / 4.0;
        }
    });
    let mut b = a.clone();
    par_rows(&mut b, w, |y, row| {
        if y > 0 && y + 1 < h {
            for (x, d) in row.iter_mut().enumerate() {
                *d = (a[(y - 1) * w + x] + 2.0 * a[y * w + x] + a[(y + 1) * w + x]) / 4.0;
            }
        }
    });
    b
}

/// 隣どうしをたどって (列, 行) の番号を付ける。値は点の番号。
fn number(p: &[Pt]) -> Option<Vec<((i32, i32), usize)>> {
    let nearest = |at: Pt, skip: usize| {
        (0..p.len())
            .filter(|i| *i != skip)
            .map(|i| (p[i].dist(at), i))
            .min_by(|a, b| a.0.total_cmp(&b.0))
    };
    let mid = p.iter().fold(pt(0.0, 0.0), |a, b| a + *b) * (1.0 / p.len() as f64);
    let mut seeds: Vec<usize> = (0..p.len()).collect();
    seeds.sort_by(|a, b| p[*a].dist(mid).total_cmp(&p[*b].dist(mid)));
    let mut best: Vec<((i32, i32), usize)> = Vec::new();
    for &s in seeds.iter().take(12) {
        let Some((_, a)) = nearest(p[s], s) else {
            continue;
        };
        let u = p[a] - p[s];
        // 直角に近い向きの隣
        let v = (0..p.len())
            .filter(|i| *i != s)
            .map(|i| p[i] - p[s])
            .filter(|d| {
                let c = d.unit().cross(u.unit());
                c < -0.6 && d.len() < u.len() * 2.0
            })
            .min_by(|a, b| a.len().total_cmp(&b.len()));
        let Some(v) = v else { continue };
        let mut used = vec![false; p.len()];
        let mut at: HashMap<(i32, i32), usize> = HashMap::from([((0, 0), s)]);
        used[s] = true;
        let mut queue = VecDeque::from([((0i32, 0i32), u, v)]);
        while let Some((k, u, v)) = queue.pop_front() {
            let from = p[at[&k]];
            for (dx, dy, step) in [(1, 0, u), (-1, 0, u * -1.0), (0, 1, v), (0, -1, v * -1.0)] {
                let next = (k.0 + dx, k.1 + dy);
                if at.contains_key(&next) {
                    continue;
                }
                let Some((d, i)) = nearest(from + step, at[&k]) else {
                    continue;
                };
                if used[i] || d > step.len() * 0.3 {
                    continue;
                }
                used[i] = true;
                at.insert(next, i);
                // 遠近で変わる間隔に、少しずつ合わせる
                let real = (p[i] - from) * (dx + dy) as f64;
                let (u2, v2) = if dx != 0 { (real, v) } else { (u, real) };
                queue.push_back((next, u2, v2));
            }
        }
        if at.len() > best.len() {
            best = at.into_iter().collect();
        }
        if best.len() * 10 > p.len() * 8 {
            break;
        }
    }
    (best.len() >= 16).then_some(best)
}

/// 角の位置を画素より細かく求める。角へ向かう線の上では、明るさの変わる向きが線と直角になる。
fn refine(pic: &Picture, start: Pt, reach: f64) -> Option<Pt> {
    let (w, h, px) = (pic.w() as i64, pic.h() as i64, pic.px());
    let g = |x: i64, y: i64| {
        let p = px[(y * w + x) as usize];
        (77 * p[0] as i32 + 150 * p[1] as i32 + 29 * p[2] as i32) as f64
    };
    let mut c = start;
    let r = reach.ceil() as i64;
    for _ in 0..20 {
        let (ix, iy) = (c.x.floor() as i64, c.y.floor() as i64);
        if ix - r < 1 || iy - r < 1 || ix + r + 1 >= w || iy + r + 1 >= h {
            return None;
        }
        let (mut a, mut b, mut d, mut e, mut f) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for y in iy - r..=iy + r {
            for x in ix - r..=ix + r {
                let gx = (g(x + 1, y) - g(x - 1, y)) / 2.0;
                let gy = (g(x, y + 1) - g(x, y - 1)) / 2.0;
                let q = pt(x as f64 + 0.5, y as f64 + 0.5) - c;
                let k = (-q.dot(q) / (reach * reach * 0.5)).exp();
                a += k * gx * gx;
                b += k * gx * gy;
                d += k * gy * gy;
                e += k * (gx * gx * q.x + gx * gy * q.y);
                f += k * (gx * gy * q.x + gy * gy * q.y);
            }
        }
        let det = a * d - b * b;
        if det.abs() < 1e-9 {
            return None;
        }
        let step = pt((e * d - f * b) / det, (f * a - e * b) / det);
        c = c + step;
        if c.dist(start) > reach * 1.5 {
            return None;
        }
        if step.len() < 0.002 {
            break;
        }
    }
    Some(c)
}

/// 市松模様の写真から、レンズの歪みを求める。
pub fn calibrate(
    name: &str,
    shot: &Shot,
    size: (u32, u32),
    grids: &[Grid],
) -> Result<Lens, String> {
    if grids.is_empty() {
        return Err("格子を見つけられた写真がありません。格子の全体が、ぶれずに大きく写るように撮り直してください。".into());
    }
    let long = size.0.max(size.1) as f64;
    let views: Vec<Vec<(Pt, Pt)>> = grids
        .iter()
        .map(|g| {
            g.iter()
                .map(|((i, j), p)| (pt(*i as f64, *j as f64), *p * (1.0 / long)))
                .collect()
        })
        .collect();
    let mid = pt(size.0 as f64 / long / 2.0, size.1 as f64 / long / 2.0);
    let homs: Option<Vec<Homography>> = views.iter().map(|v| Homography::fit(v)).collect();
    let homs =
        homs.ok_or("格子の並びから計算できませんでした。角度を変えて撮り直してください。")?;
    // 初めの焦点距離は、傾きの分かる写真から求める
    let mut fs: Vec<f64> = homs
        .iter()
        .filter_map(|h| {
            let m = &h.0;
            let (h1, h2) = (
                [m[0] - mid.x * m[6], m[3] - mid.y * m[6], m[6]],
                [m[1] - mid.x * m[7], m[4] - mid.y * m[7], m[7]],
            );
            let f2 = -(h1[0] * h2[0] + h1[1] * h2[1]) / (h1[2] * h2[2]);
            (f2.is_finite() && f2 > 0.09 && f2 < 100.0).then(|| f2.sqrt())
        })
        .collect();
    fs.sort_by(f64::total_cmp);
    let f0 = fs.get(fs.len() / 2).copied().unwrap_or(1.0).clamp(0.4, 6.0);
    let starts = [f0, 0.8, 1.6];
    let mut best: Option<(f64, Vec<f64>)> = None;
    for f in starts {
        let mut x = vec![f, f, mid.x, mid.y, 0.0, 0.0, 0.0, 0.0, 0.0];
        for h in &homs {
            x.extend(pose(h, f, mid));
        }
        let cost = levenberg(&views, &mut x, mid);
        if cost.is_finite() && best.as_ref().is_none_or(|b| cost < b.0) {
            best = Some((cost, x));
        }
    }
    let (_, x) = best.ok_or("計算が収まりませんでした。角度を変えて、もう一度撮ってください。")?;
    let mut lens = Lens {
        name: name.into(),
        shot: shot.clone(),
        w: size.0,
        h: size.1,
        fx: x[0],
        fy: x[1],
        cx: x[2],
        cy: x[3],
        k: [x[4], x[5], x[6], x[7], x[8]],
        rest: 0.0,
        worst: 0.0,
        photos: views.len(),
    };
    let (mut sum, mut n) = (0.0, 0);
    for (v, view) in views.iter().enumerate() {
        for (o, p) in view {
            let d = project(&lens, &x[9 + v * 6..][..6], *o).dist(*p) * long;
            sum += d;
            n += 1;
            lens.worst = lens.worst.max(d);
        }
    }
    lens.rest = sum / n as f64;
    Ok(lens)
}

/// 平面の変換から、紙の向きと位置を求める。
fn pose(h: &Homography, f: f64, c: Pt) -> [f64; 6] {
    let m = &h.0;
    let col = |i: usize| {
        [
            (m[i] - c.x * m[i + 6]) / f,
            (m[i + 3] - c.y * m[i + 6]) / f,
            m[i + 6],
        ]
    };
    let (a, b, t) = (col(0), col(1), col(2));
    let len = |v: [f64; 3]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    let mut s = 2.0 / (len(a) + len(b));
    if t[2] * s < 0.0 {
        s = -s;
    }
    let (r1, r2) = (
        a.map(|x| x / len(a) * s.signum()),
        b.map(|x| x / len(b) * s.signum()),
    );
    let r3 = [
        r1[1] * r2[2] - r1[2] * r2[1],
        r1[2] * r2[0] - r1[0] * r2[2],
        r1[0] * r2[1] - r1[1] * r2[0],
    ];
    // 回転の行列を、軸 × 角度にする
    let cos = ((r1[0] + r2[1] + r3[2] - 1.0) / 2.0).clamp(-1.0, 1.0);
    let angle = cos.acos();
    let axis = [r2[2] - r3[1], r3[0] - r1[2], r1[1] - r2[0]];
    let n = len(axis);
    let k = if n > 1e-9 { angle / n } else { 0.0 };
    [
        axis[0] * k,
        axis[1] * k,
        axis[2] * k,
        t[0] * s,
        t[1] * s,
        t[2] * s,
    ]
}

fn project(l: &Lens, p: &[f64], o: Pt) -> Pt {
    let a = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
    let (s, c) = a.sin_cos();
    let (k1, k2) = if a > 1e-9 {
        (s / a, (1.0 - c) / (a * a))
    } else {
        (1.0, 0.5)
    };
    let dot = p[0] * o.x + p[1] * o.y;
    let x = o.x * c - p[2] * o.y * k1 + p[0] * dot * k2 + p[3];
    let y = o.y * c + p[2] * o.x * k1 + p[1] * dot * k2 + p[4];
    let z = (p[0] * o.y - p[1] * o.x) * k1 + p[2] * dot * k2 + p[5];
    l.distort(x / z, y / z)
}

/// ずれの 2 乗の合計が小さくなるように、レンズと紙の向きを同時に直していく。
fn levenberg(views: &[Vec<(Pt, Pt)>], x: &mut [f64], mid: Pt) -> f64 {
    let n = x.len();
    let lens = |x: &[f64]| Lens {
        name: String::new(),
        shot: Shot::default(),
        w: 1,
        h: 1,
        fx: x[0],
        fy: x[1],
        cx: x[2],
        cy: x[3],
        k: [x[4], x[5], x[6], x[7], x[8]],
        rest: 0.0,
        worst: 0.0,
        photos: 0,
    };
    // 写真が少ないと決まらない値は、ありそうな値へ弱く引き寄せる
    let ties = |x: &[f64]| {
        [
            (x[2] - mid.x) * 0.02,
            (x[3] - mid.y) * 0.02,
            (x[0] - x[1]) * 0.05,
            x[6] * 0.02,
            x[7] * 0.02,
            x[8] * 0.002,
            x[5] * 0.0005,
        ]
    };
    let count = views.iter().map(|v| v.len()).sum::<usize>() as f64;
    let weight = count.sqrt() * 0.02;
    let cost = |x: &[f64]| {
        let l = lens(x);
        let e: f64 = views
            .iter()
            .enumerate()
            .flat_map(|(v, view)| view.iter().map(move |q| (v, q)))
            .map(|(v, (o, p))| {
                let d = project(&l, &x[9 + v * 6..][..6], *o) - *p;
                d.dot(d)
            })
            .sum();
        e + ties(x).iter().map(|t| t * t * weight * weight).sum::<f64>()
    };
    let mut now = cost(x);
    let mut lambda = 1e-3;
    for _ in 0..60 {
        let mut a = vec![0.0; n * n];
        let mut b = vec![0.0; n];
        let mut add = |idx: &[usize], row: &[f64], e: f64| {
            for (i, ri) in idx.iter().zip(row) {
                for (j, rj) in idx.iter().zip(row) {
                    a[i * n + j] += ri * rj;
                }
                b[*i] -= ri * e;
            }
        };
        let base = lens(x);
        for (v, view) in views.iter().enumerate() {
            let at = 9 + v * 6;
            let idx: Vec<usize> = (0..9).chain(at..at + 6).collect();
            // 1 つずつ少し動かして、写る位置の変わり方を調べる
            let moved: Vec<(Lens, Vec<f64>, f64)> = idx
                .iter()
                .map(|i| {
                    let mut y = x.to_vec();
                    let h = 1e-6 * y[*i].abs().max(1e-2);
                    y[*i] += h;
                    (lens(&y), y[at..at + 6].to_vec(), h)
                })
                .collect();
            for (o, p) in view {
                let q = project(&base, &x[at..at + 6], *o);
                let d: Vec<Pt> = moved
                    .iter()
                    .map(|(l, r, h)| (project(l, r, *o) - q) * (1.0 / h))
                    .collect();
                add(&idx, &d.iter().map(|d| d.x).collect::<Vec<_>>(), q.x - p.x);
                add(&idx, &d.iter().map(|d| d.y).collect::<Vec<_>>(), q.y - p.y);
            }
        }
        let t0 = ties(x);
        for i in 0..9 {
            let mut y = x.to_vec();
            y[i] += 1e-6;
            for (t1, t0) in ties(&y).iter().zip(&t0) {
                let g = (t1 - t0) / 1e-6 * weight;
                if g != 0.0 {
                    a[i * n + i] += g * g;
                    b[i] -= g * t0 * weight;
                }
            }
        }
        let mut better = false;
        for _ in 0..10 {
            let mut m = a.clone();
            for i in 0..n {
                m[i * n + i] *= 1.0 + lambda;
                m[i * n + i] += 1e-15;
            }
            if let Some(step) = cholesky(&mut m, &b) {
                let y: Vec<f64> = x.iter().zip(&step).map(|(a, b)| a + b).collect();
                let c = cost(&y);
                if c.is_finite() && c < now && y[0] > 0.1 && y[1] > 0.1 {
                    better = now - c > now * 1e-9;
                    now = c;
                    x.copy_from_slice(&y);
                    lambda = (lambda * 0.2).max(1e-12);
                    break;
                }
            }
            lambda *= 6.0;
        }
        if !better {
            break;
        }
    }
    now
}

fn cholesky(a: &mut [f64], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    for i in 0..n {
        for j in 0..=i {
            let s: f64 = a[i * n + j] - (0..j).map(|k| a[i * n + k] * a[j * n + k]).sum::<f64>();
            if i == j {
                if s <= 0.0 {
                    return None;
                }
                a[i * n + i] = s.sqrt();
            } else {
                a[i * n + j] = s / a[j * n + j];
            }
        }
    }
    let mut y = vec![0.0; n];
    for i in 0..n {
        y[i] = (b[i] - (0..i).map(|k| a[i * n + k] * y[k]).sum::<f64>()) / a[i * n + i];
    }
    for i in (0..n).rev() {
        y[i] = (y[i] - (i + 1..n).map(|k| a[k * n + i] * y[k]).sum::<f64>()) / a[i * n + i];
    }
    Some(y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::paint;

    /// 市松模様を、向きを変えて歪むレンズで撮った画像。
    fn shoot(l: &Lens, view: [f64; 6]) -> Picture {
        let (w, h) = (l.w, l.h);
        let long = w.max(h) as f64;
        // 写真の上の位置から、歪みを戻して紙の上の位置を求める
        let undistort = move |p: Pt| {
            let t = pt((p.x / long - l.cx) / l.fx, (p.y / long - l.cy) / l.fy);
            let mut q = t;
            for _ in 0..8 {
                let d = l.distort(q.x, q.y);
                q = q + (t - pt((d.x - l.cx) / l.fx, (d.y - l.cy) / l.fy));
            }
            q
        };
        let flat = Lens {
            fx: 1.0,
            fy: 1.0,
            cx: 0.0,
            cy: 0.0,
            k: [0.0; 5],
            ..l.clone()
        };
        let c = [pt(0.0, 0.0), pt(12.0, 0.0), pt(12.0, 9.0), pt(0.0, 9.0)];
        let to_paper = Homography::from_quad(c.map(|p| project(&flat, &view, p)), c).unwrap();
        paint(w, h, 40, 220, move |p| {
            let q = to_paper.apply(undistort(p));
            q.x > 0.0
                && q.y > 0.0
                && q.x < 12.0
                && q.y < 9.0
                && (q.x.floor() + q.y.floor()) as i64 % 2 == 0
        })
    }

    fn lens() -> Lens {
        Lens {
            name: "試験".into(),
            shot: Shot {
                camera: "CAM".into(),
                lens: String::new(),
                focal: Some(4.0),
            },
            w: 1600,
            h: 1200,
            fx: 0.9,
            fy: 0.9,
            cx: 0.505,
            cy: 0.372,
            k: [-0.18, 0.05, 0.0005, -0.0003, 0.0],
            rest: 0.0,
            worst: 0.0,
            photos: 0,
        }
    }

    const VIEWS: [[f64; 6]; 5] = [
        [0.0, 0.0, 0.0, -6.0, -4.5, 11.0],
        [0.35, 0.05, 0.02, -6.0, -4.5, 12.0],
        [-0.3, 0.2, 0.0, -5.5, -4.5, 12.5],
        [0.1, -0.4, 0.05, -6.5, -4.3, 12.5],
        [0.05, 0.35, -0.1, -6.0, -4.0, 12.0],
    ];

    /// 補正した画像の格子が、まっすぐ等間隔に並ぶかを見る。戻り値は平均のずれ (画素)。
    fn straightness(p: &Picture) -> f64 {
        let g = find_grid(p).expect("格子が見つからない");
        let pairs: Vec<(Pt, Pt)> = g
            .iter()
            .map(|((i, j), p)| (pt(*i as f64, *j as f64), *p))
            .collect();
        let h = Homography::fit(&pairs).unwrap();
        pairs.iter().map(|(o, p)| h.apply(*o).dist(*p)).sum::<f64>() / pairs.len() as f64
    }

    #[test]
    fn 歪んだ格子の写真から_歪みが直る() {
        // T3
        let real = lens();
        let photos: Vec<Picture> = VIEWS.iter().map(|v| shoot(&real, *v)).collect();
        let grids: Vec<Grid> = photos.iter().filter_map(find_grid).collect();
        assert_eq!(grids.len(), 5);
        assert!(
            grids.iter().all(|g| g.len() >= 80),
            "{:?}",
            grids.iter().map(|g| g.len()).collect::<Vec<_>>()
        );
        let got = calibrate("試験", &real.shot, (1600, 1200), &grids).unwrap();
        assert!(got.rest < 0.2, "残った歪み {}", got.rest);
        let before = straightness(&photos[0]);
        for (i, p) in photos.iter().enumerate() {
            let after = straightness(&got.correct(p).unwrap());
            assert!(after < 0.5, "{i} 枚目: {after}");
        }
        assert!(
            before > 1.5,
            "もとの歪みが小さすぎて確認にならない {before}"
        );
        // 縦に構えて撮った写真でも直る
        let (w, h, px) = orient(1600, 1200, photos[1].px().to_vec(), 6);
        let tall = got.correct(&Picture::new(w, h, px).unwrap()).unwrap();
        assert!(straightness(&tall) < 0.5);
    }

    #[test]
    fn 格子が_1_枚だけでも_その写真の歪みは直る() {
        let p = shoot(&lens(), VIEWS[1]);
        let g = find_grid(&p).unwrap();
        let l = calibrate("1 枚", &Shot::default(), (1600, 1200), &[g]).unwrap();
        assert!(straightness(&l.correct(&p).unwrap()) < 0.5);
    }

    #[test]
    fn 格子のない写真では見つからないと言う() {
        let p = paint(800, 600, 30, 220, |p| p.dist(pt(400.0, 300.0)) < 150.0);
        assert!(find_grid(&p).is_none());
        assert!(
            calibrate("", &Shot::default(), (8, 6), &[])
                .unwrap_err()
                .contains("撮り直して")
        );
    }

    #[test]
    fn 違うカメラや倍率では知らせる() {
        let l = lens();
        let shot = |camera: &str, focal| Shot {
            camera: camera.into(),
            lens: String::new(),
            focal,
        };
        assert_eq!(l.mismatch(1600, 1200, &shot("CAM", Some(4.0))), None);
        assert_eq!(l.mismatch(1200, 1600, &shot("CAM", Some(4.0))), None);
        assert!(
            l.mismatch(1600, 1200, &shot("OTHER", Some(4.0)))
                .unwrap()
                .contains("カメラが違い")
        );
        assert!(
            l.mismatch(1600, 1200, &shot("CAM", Some(8.0)))
                .unwrap()
                .contains("倍率")
        );
        assert!(
            l.mismatch(1600, 900, &shot("CAM", Some(4.0)))
                .unwrap()
                .contains("縦横比")
        );
        assert!(
            l.mismatch(1600, 1200, &Shot::default())
                .unwrap()
                .contains("撮影の情報")
        );
    }

    #[test]
    fn 斜めに撮った四角が_真上から見た実寸になる() {
        // T4 の計算の部分。A4 の紙の上に 90 × 55 mm のカードを置き、斜めから撮る
        let quad = [
            pt(420.0, 300.0),
            pt(1500.0, 380.0),
            pt(1700.0, 1250.0),
            pt(180.0, 1100.0),
        ];
        let paper = [
            pt(0.0, 0.0),
            pt(297.0, 0.0),
            pt(297.0, 210.0),
            pt(0.0, 210.0),
        ];
        let to_mm = Homography::from_quad(quad, paper).unwrap();
        let photo = paint(2000, 1500, 40, 230, |p| {
            let q = to_mm.apply(p);
            q.x > 100.0 && q.x < 190.0 && q.y > 70.0 && q.y < 125.0
        });
        // 四隅は、どの順番で置いてもよい
        let t = Tilt {
            corners: [quad[2], quad[0], quad[3], quad[1]],
            w_mm: 297.0,
            h_mm: 210.0,
        };
        let (flat, mm) = correct_tilt(&photo, &t).unwrap();
        let o = crate::raster::Field::new(&flat, &Default::default(), None)
            .unwrap()
            .outlines();
        let b = o[0].path.bounds().unwrap();
        assert!(
            (b.w() * mm - 90.0).abs() < 0.1 && (b.h() * mm - 55.0).abs() < 0.1,
            "{} {}",
            b.w() * mm,
            b.h() * mm
        );
    }

    #[test]
    fn 四角にならない四隅は断る() {
        let p = Picture::new(100, 100, vec![[255; 4]; 10_000]).unwrap();
        let t = |c| Tilt {
            corners: c,
            w_mm: 100.0,
            h_mm: 50.0,
        };
        let line = [pt(0.0, 0.0), pt(30.0, 0.0), pt(60.0, 0.0), pt(90.0, 0.0)];
        assert!(correct_tilt(&p, &t(line)).is_err());
        let ok = [
            pt(10.0, 10.0),
            pt(90.0, 10.0),
            pt(90.0, 90.0),
            pt(10.0, 90.0),
        ];
        assert!(correct_tilt(&p, &t(ok)).is_ok());
        assert!(correct_tilt(&p, &Tilt { w_mm: 0.0, ..t(ok) }).is_err());
    }

    #[test]
    fn 記録された向きに合わせて回す() {
        // 2 × 1 の画像 [赤, 青]
        let px = vec![[255, 0, 0, 255], [0, 0, 255, 255]];
        let red = |turn| {
            let (w, h, p) = orient(2, 1, px.clone(), turn);
            (w, h, p[0][0] == 255)
        };
        assert_eq!(red(1), (2, 1, true));
        assert_eq!(red(3), (2, 1, false));
        assert_eq!(red(6), (1, 2, true)); // 時計回りに 90 度: 左端が上に来る
        assert_eq!(red(8), (1, 2, false));
        // 縦長でも、行と列を取り違えない
        let p: Vec<Rgba> = (0..6).map(|i| [i, 0, 0, 255]).collect();
        let (_, _, r) = orient(3, 2, p, 6);
        assert_eq!(
            r.iter().map(|c| c[0]).collect::<Vec<_>>(),
            [3, 0, 4, 1, 5, 2]
        );
    }

    #[test]
    fn 写真の向きとカメラの名前を読む() {
        // 向き 6、機種名 "CAM1" を入れた小さな JPEG
        let mut jpg = Vec::new();
        let img = image::RgbImage::from_fn(32, 16, |x, _| {
            image::Rgb(if x < 16 { [250, 10, 10] } else { [10, 10, 250] })
        });
        img.write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let mut tiff = b"MM\0*\0\0\0\x08\0\x02".to_vec();
        tiff.extend([0x01, 0x10, 0, 2, 0, 0, 0, 5, 0, 0, 0, 38]);
        tiff.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]);
        tiff.extend([0, 0, 0, 0]);
        tiff.extend(b"CAM1\0\0");
        let mut app = vec![0xff, 0xe1];
        app.extend(((tiff.len() + 8) as u16).to_be_bytes());
        app.extend(b"Exif\0\0");
        app.extend(tiff);
        jpg.splice(2..2, app);
        let (p, shot) = open(&jpg).unwrap();
        assert_eq!((p.w(), p.h(), shot.camera.as_str()), (16, 32, "CAM1"));
        assert!(p.px()[0][0] > 200, "回した後は、左端だった赤が上に来る");
    }

    #[test]
    fn 開けない画像は理由を返す() {
        for (bytes, word) in [
            (&b"hello"[..], "この形式"),
            (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", "壊れて"),
            (b"\0\0\0\x18ftypheic\0\0\0\0", "HEIC"),
        ] {
            let e = open(bytes).unwrap_err();
            assert!(e.contains(word), "{e}");
        }
    }

    #[test]
    fn 寸法を偽った画像_切れた画像_壊れた撮影情報でも_すぐに終わる() {
        let encode = |w: u32, h: u32, f: image::ImageFormat| {
            let mut out = Vec::new();
            image::DynamicImage::new_rgb8(w, h)
                .write_to(&mut std::io::Cursor::new(&mut out), f)
                .unwrap();
            out
        };
        let at = std::time::Instant::now();
        // PNG の先頭の寸法だけを大きくする (後ろの検査の値は、そのまま)
        let mut big = encode(4, 4, image::ImageFormat::Png);
        big[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        assert!(!open(&big).unwrap_err().is_ascii());
        let png = encode(64, 64, image::ImageFormat::Png);
        assert!(open(&png[..png.len() / 2]).is_err());
        // EXIF の区画に、ありえない位置と数を入れる
        let jpg = encode(8, 8, image::ImageFormat::Jpeg);
        for body in [
            &b"Exif\0\0II*\0\xff\xff\xff\xff"[..],
            b"Exif\0\0MM\0*\0\0\0\x08\xff\xff\x01\x12\0\x03\xff\xff\xff\xff\0\x09\0\0",
            b"Exif\0\0",
        ] {
            let mut b = jpg[..2].to_vec();
            b.extend([0xff, 0xe1]);
            b.extend((body.len() as u16 + 2).to_be_bytes());
            b.extend(body);
            b.extend(&jpg[2..]);
            let (p, _) = open(&b).unwrap();
            assert_eq!((p.w(), p.h()), (8, 8));
        }
        for (w, h) in [(1, 1), (1, 20_000), (20_000, 1)] {
            let (p, _) = open(&encode(w, h, image::ImageFormat::Png)).unwrap();
            assert_eq!((p.w(), p.h()), (w, h));
        }
        assert!(at.elapsed().as_secs() < 8, "{:?}", at.elapsed());
    }

    #[test]
    fn 印刷用の格子は_実寸で_自分で読み取れる() {
        let (p, _) = crate::pdf::render(&grid_sheet(297.0, 210.0, 15.0), 0, 150.0).unwrap();
        let g = find_grid(&p).unwrap();
        let a = &g[0];
        let right = g.iter().find(|q| q.0 == (a.0.0 + 1, a.0.1)).unwrap();
        assert!((a.1.dist(right.1) - 15.0 / 25.4 * 150.0).abs() < 0.3);
        assert!(g.len() > 100);
    }
}
