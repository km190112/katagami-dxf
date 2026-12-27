//! 画像と 2値化と外形認識。画素 (i, j) の中心を (i + 0.5, j + 0.5) とする。

use crate::fit::fit_traced;
use crate::geom::{Path, Pt, Rect, Seg, pt};
use serde::{Deserialize, Serialize};

pub type Rgba = [u8; 4];

struct Level {
    w: u32,
    h: u32,
    px: Vec<Rgba>,
}

/// 画像。縮小表示用に、半分ずつ小さくした段も持つ。
pub struct Picture {
    levels: Vec<Level>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({} x {})", self.w(), self.h())
    }
}

impl Picture {
    /// 長さが合わないときは None。透明な所は白い紙の上に置いたものとして扱う。
    pub fn new(w: u32, h: u32, mut px: Vec<Rgba>) -> Option<Picture> {
        if w == 0 || h == 0 || px.len() != w as usize * h as usize {
            return None;
        }
        for p in px.iter_mut().filter(|p| p[3] != 255) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 255 * (255 - a)) / 255) as u8;
            }
            p[3] = 255;
        }
        let mut levels = vec![Level { w, h, px }];
        while levels
            .last()
            .is_some_and(|l| l.w.max(l.h) > 256 && l.w.min(l.h) > 1)
        {
            let next = halve(&levels[levels.len() - 1]);
            levels.push(next);
        }
        Some(Picture { levels })
    }
    pub fn from_bytes(w: u32, h: u32, rgba: &[u8]) -> Option<Picture> {
        Picture::new(w, h, rgba.as_chunks::<4>().0.to_vec())
    }
    pub fn w(&self) -> u32 {
        self.levels[0].w
    }
    pub fn h(&self) -> u32 {
        self.levels[0].h
    }
    pub fn px(&self) -> &[Rgba] {
        &self.levels[0].px
    }
    pub fn bounds(&self) -> Rect {
        Rect::new(pt(0.0, 0.0), pt(self.w() as f64, self.h() as f64))
    }
    pub fn level_count(&self) -> usize {
        self.levels.len()
    }
    pub fn level(&self, k: usize) -> (u32, u32, &[Rgba]) {
        let l = &self.levels[k];
        (l.w, l.h, &l.px)
    }
}

fn halve(s: &Level) -> Level {
    let (w, h) = (s.w / 2, s.h / 2);
    let (sw, dw) = (s.w as usize, w as usize);
    let mut px = vec![[0u8; 4]; dw * h as usize];
    par_rows(&mut px, dw, |y, row| {
        let (a, b) = (&s.px[y * 2 * sw..], &s.px[(y * 2 + 1) * sw..]);
        for (x, d) in row.iter_mut().enumerate() {
            let q = [a[x * 2], a[x * 2 + 1], b[x * 2], b[x * 2 + 1]];
            let avg = |c: usize| (q.iter().map(|p| p[c] as u32).sum::<u32>() / 4) as u8;
            *d = [avg(0), avg(1), avg(2), 255];
        }
    });
    Level { w, h, px }
}

/// 行ごとの処理を、複数のスレッドで分担する。
pub fn par_rows<T: Send>(data: &mut [T], w: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    if w == 0 || data.is_empty() {
        return;
    }
    let rows = data.len() / w;
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8);
    let share = rows.div_ceil(workers).max(64);
    std::thread::scope(|scope| {
        for (n, part) in data.chunks_mut(share * w).enumerate() {
            let f = &f;
            scope.spawn(move || {
                for (i, row) in part.chunks_exact_mut(w).enumerate() {
                    f(n * share + i, row);
                }
            });
        }
    });
}

/// 明るさを 64 倍の細かさで返す (0〜16320)。
fn luma64(p: Rgba) -> i32 {
    (77 * p[0] as i32 + 150 * p[1] as i32 + 29 * p[2] as i32) / 4
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Binarize {
    /// 0〜255。これ以下の明るさを形とみなす (反転すると逆)
    pub threshold: u8,
    pub auto: bool,
    /// 白い物を黒い背景で撮ったときに使う
    pub invert: bool,
    /// 照明のむらをならしてから分ける
    pub flatten: bool,
    /// これより小さいごみを消す (画素の数)
    pub min_spot: u32,
    /// これより小さい穴を埋める (画素の数)
    pub min_hole: u32,
    pub strokes: Vec<Stroke>,
}

impl Default for Binarize {
    fn default() -> Self {
        Binarize {
            threshold: 128,
            auto: true,
            invert: false,
            flatten: false,
            min_spot: 200,
            min_hole: 200,
            strokes: Vec::new(),
        }
    }
}

/// ブラシの 1 ひと筆。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub points: Vec<Pt>,
    pub radius: f64,
    /// true は塗る (形に加える)、false は消す
    pub paint: bool,
}

impl Stroke {
    /// `w` × `h` の画像に塗るときに調べる画素の数の見積もり。区間ごとに `brush` が調べる範囲を足す。
    pub fn work(&self, w: u32, h: u32) -> u64 {
        self.work_at(pt(0.0, 0.0), w, h)
    }

    /// `work` と同じ見積もりを、左上が `off` の `w` × `h` の範囲について出す。
    pub fn work_at(&self, off: Pt, w: u32, h: u32) -> u64 {
        let grow = self.radius + 2.0;
        let side = |a: f64, b: f64, max: u32| {
            let lo = (a.min(b) - grow).floor().clamp(0.0, max as f64);
            let hi = (a.max(b) + grow).ceil().clamp(0.0, max as f64);
            (hi - lo).max(0.0) as u64
        };
        let last = self.points.len().saturating_sub(1);
        let count = if self.points.is_empty() {
            0
        } else {
            last.max(1)
        };
        (0..count).fold(0u64, |sum, i| {
            let (a, b) = (self.points[i], self.points[(i + 1).min(last)]);
            // 画像の外の点も、1 区間ごとの手間はかかる
            let x = side(a.x - off.x, b.x - off.x, w);
            sum.saturating_add(x * side(a.y - off.y, b.y - off.y, h) + 64)
        })
    }
}

/// 照明のむらを表す 2 次の面。
#[derive(Clone, Copy, Debug)]
struct Shade {
    k: [f64; 6],
    mean: f64,
    light: bool,
}

impl Shade {
    fn at(&self, u: f64, v: f64) -> f64 {
        let k = &self.k;
        k[0] + k[1] * u + k[2] * v + k[3] * u * u + k[4] * u * v + k[5] * v * v
    }
    fn fix(&self, luma: i32, u: f64, v: f64) -> i32 {
        let b = self.at(u, v).max(64.0);
        if self.light {
            (luma as f64 * self.mean / b).min(16320.0) as i32
        } else {
            (luma as f64 - b + self.mean).clamp(0.0, 16320.0) as i32
        }
    }
}

/// 背景の明るさを、小さな区画の代表値から求める。形が載っている区画は外す。
fn shade_of(pic: &Picture, light: bool) -> Option<Shade> {
    let k = (0..pic.level_count())
        .find(|k| pic.level(*k).0.max(pic.level(*k).1) <= 1200)
        .unwrap_or(pic.level_count() - 1);
    let (w, h, px) = pic.level(k);
    let (nx, ny) = (24usize.min(w as usize), 24usize.min(h as usize));
    let mut tiles = Vec::new();
    for ty in 0..ny {
        for tx in 0..nx {
            let (x0, x1) = (tx * w as usize / nx, (tx + 1) * w as usize / nx);
            let (y0, y1) = (ty * h as usize / ny, (ty + 1) * h as usize / ny);
            let mut v: Vec<i32> = (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .map(|(x, y)| luma64(px[y * w as usize + x]))
                .collect();
            v.sort_unstable();
            let q = if light {
                v.len() * 9 / 10
            } else {
                v.len() / 10
            };
            let u = (x0 + x1) as f64 / w as f64 - 1.0;
            let t = (y0 + y1) as f64 / h as f64 - 1.0;
            tiles.push((u, t, *v.get(q.min(v.len().saturating_sub(1)))? as f64));
        }
    }
    let mut use_tile = vec![true; tiles.len()];
    let mut shade = None;
    for _ in 0..12 {
        let rows: Vec<([f64; 6], f64)> = tiles
            .iter()
            .zip(&use_tile)
            .filter(|(_, u)| **u)
            .map(|((u, v, z), _)| ([1.0, *u, *v, u * u, u * v, v * v], *z))
            .collect();
        if rows.len() < 12 {
            break;
        }
        let k = least_squares(&rows)?;
        let s = Shade {
            k,
            mean: rows.iter().map(|r| r.1).sum::<f64>() / rows.len() as f64,
            light,
        };
        let rest: Vec<f64> = tiles.iter().map(|(u, v, z)| z - s.at(*u, *v)).collect();
        let kept: Vec<f64> = rest
            .iter()
            .zip(&use_tile)
            .filter(|(_, u)| **u)
            .map(|(r, _)| *r)
            .collect();
        let sd = (kept.iter().map(|r| r * r).sum::<f64>() / kept.len() as f64)
            .sqrt()
            .max(150.0);
        shade = Some(s);
        // 背景が明るいなら、暗いほうへ外れた区画だけを外す
        let next: Vec<bool> = rest
            .iter()
            .map(|r| if light { *r > -1.2 * sd } else { *r < 1.2 * sd })
            .collect();
        if next == use_tile {
            break;
        }
        use_tile = next;
    }
    shade
}

/// 正規方程式で最小二乗を解く。
pub fn least_squares<const N: usize>(rows: &[([f64; N], f64)]) -> Option<[f64; N]> {
    let mut a = [[0.0; N]; N];
    let mut b = [0.0; N];
    for (r, z) in rows {
        for i in 0..N {
            for j in 0..N {
                a[i][j] += r[i] * r[j];
            }
            b[i] += r[i] * z;
        }
    }
    solve(a, b)
}

/// 連立方程式を、大きい値を選びながら消去して解く。
pub fn solve<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    for i in 0..N {
        let p = (i..N).max_by(|x, y| a[*x][i].abs().total_cmp(&a[*y][i].abs()))?;
        if a[p][i].abs() < 1e-14 {
            return None;
        }
        a.swap(i, p);
        b.swap(i, p);
        for r in i + 1..N {
            let k = a[r][i] / a[i][i];
            let top = a[i];
            for (x, t) in a[r].iter_mut().zip(top).skip(i) {
                *x -= k * t;
            }
            b[r] -= k * b[i];
        }
    }
    let mut x = [0.0; N];
    for i in (0..N).rev() {
        let s: f64 = (i + 1..N).map(|j| a[i][j] * x[j]).sum();
        x[i] = (b[i] - s) / a[i][i];
    }
    Some(x)
}

/// 形か背景かを、境目からの余裕つきで持つ。正が形。周りに 1 画素の余白を持つ。
pub struct Field {
    pub x0: u32,
    pub y0: u32,
    pub w: usize,
    pub h: usize,
    /// (w + 2) × (h + 2)
    v: Vec<i16>,
    /// 実際に使ったしきい値
    pub threshold: u8,
}

/// 大津の方法で形と背景に分け、それぞれの平均の真ん中をしきい値にする。
/// 真ん中にすると、ぼけた縁の本当の位置と合う。
fn auto_threshold(hist: &[u64; 256]) -> u8 {
    let total: u64 = hist.iter().sum();
    let all: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, n)| i as f64 * *n as f64)
        .sum();
    let (mut n0, mut s0) = (0u64, 0.0);
    let mut best = (-1.0, 127.0);
    for (i, n) in hist.iter().enumerate() {
        n0 += n;
        s0 += i as f64 * *n as f64;
        let n1 = total - n0;
        if n0 == 0 || n1 == 0 {
            continue;
        }
        let (dark, light) = (s0 / n0 as f64, (all - s0) / n1 as f64);
        let score = (light - dark).powi(2) * n0 as f64 * n1 as f64;
        if score > best.0 {
            best = (score, (dark + light) / 2.0);
        }
    }
    best.1 as u8
}

impl Field {
    /// `crop` (画像の座標の多角形) の外は背景にする。
    pub fn new(pic: &Picture, b: &Binarize, crop: Option<&[Pt]>) -> Option<Field> {
        let all = pic.bounds();
        let r = match crop {
            Some(c) => Rect::of(c.iter().copied())?,
            None => all,
        };
        let x0 = r.min.x.floor().clamp(0.0, all.max.x) as usize;
        let y0 = r.min.y.floor().clamp(0.0, all.max.y) as usize;
        let x1 = r.max.x.ceil().clamp(0.0, all.max.x) as usize;
        let y1 = r.max.y.ceil().clamp(0.0, all.max.y) as usize;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h, pw) = (x1 - x0, y1 - y0, pic.w() as usize);
        let shade = if b.flatten {
            shade_of(pic, !b.invert)
        } else {
            None
        };
        let (px, iw, ih) = (pic.px(), pic.w() as f64, pic.h() as f64);
        let mut luma = vec![0i16; w * h];
        par_rows(&mut luma, w, |y, row| {
            let src = &px[(y0 + y) * pw + x0..][..w];
            let v = (y0 + y) as f64 / ih * 2.0 - 1.0;
            for (x, (d, s)) in row.iter_mut().zip(src).enumerate() {
                let l = luma64(*s);
                *d = match &shade {
                    Some(s) => s.fix(l, (x0 + x) as f64 / iw * 2.0 - 1.0, v),
                    None => l,
                } as i16;
            }
        });
        let threshold = if b.auto {
            let mut hist = [0u64; 256];
            for l in &luma {
                hist[(*l as usize / 64).min(255)] += 1;
            }
            auto_threshold(&hist)
        } else {
            b.threshold
        };
        let level = threshold as i32 * 64 + 63;
        let sign = if b.invert { -1 } else { 1 };
        let mut v = vec![0i16; (w + 2) * (h + 2)];
        par_rows(&mut v, w + 2, |y, row| {
            if (1..=h).contains(&y) {
                for (d, l) in row[1..=w].iter_mut().zip(&luma[(y - 1) * w..][..w]) {
                    // 奇数にして、ちょうど 0 にならないようにする
                    *d = (((level - *l as i32) * sign) | 1) as i16;
                }
            }
        });
        drop(luma);
        let mut f = Field {
            x0: x0 as u32,
            y0: y0 as u32,
            w,
            h,
            v,
            threshold,
        };
        f.clean(b.min_spot, b.min_hole);
        for s in &b.strokes {
            f.brush(s);
        }
        if let Some(c) = crop {
            f.crop(c);
        }
        f.pad();
        Some(f)
    }

    fn idx(&self, x: usize, y: usize) -> usize {
        (y + 1) * (self.w + 2) + x + 1
    }

    pub fn is_shape(&self, x: usize, y: usize) -> bool {
        self.v[self.idx(x, y)] > 0
    }

    /// 余白は、画像の端がちょうど境目になる値にする。
    fn pad(&mut self) {
        let (w, h, s) = (self.w, self.h, self.w + 2);
        for y in 1..=h {
            self.v[y * s] = -self.v[y * s + 1].abs();
            self.v[y * s + w + 1] = -self.v[y * s + w].abs();
        }
        for x in 0..s {
            self.v[x] = -self.v[s + x].abs();
            self.v[(h + 1) * s + x] = -self.v[h * s + x].abs();
        }
    }

    /// 小さなごみと穴を消す。横に続く画素をまとめてからつなぐ。
    fn clean(&mut self, min_spot: u32, min_hole: u32) {
        if min_spot == 0 && min_hole == 0 {
            return;
        }
        struct Run {
            y: u32,
            x0: u32,
            x1: u32,
            shape: bool,
        }
        let (w, h) = (self.w, self.h);
        let mut runs: Vec<Run> = Vec::new();
        let mut parent: Vec<u32> = Vec::new();
        fn root(p: &mut [u32], mut i: u32) -> u32 {
            while p[i as usize] != i {
                p[i as usize] = p[p[i as usize] as usize];
                i = p[i as usize];
            }
            i
        }
        let mut above = 0..0usize;
        for y in 0..h {
            let first = runs.len();
            let row = &self.v[(y + 1) * (w + 2) + 1..][..w];
            let mut x = 0;
            while x < w {
                let shape = row[x] > 0;
                let end = row[x..]
                    .iter()
                    .position(|v| (*v > 0) != shape)
                    .map_or(w, |k| x + k);
                parent.push(runs.len() as u32);
                runs.push(Run {
                    y: y as u32,
                    x0: x as u32,
                    x1: end as u32,
                    shape,
                });
                x = end;
            }
            // 上の行の同じ種類の続きとつなぐ
            let (mut i, mut j) = (above.start, first);
            while i < above.end && j < runs.len() {
                let (a, b) = (&runs[i], &runs[j]);
                if a.shape == b.shape && a.x0 < b.x1 && b.x0 < a.x1 {
                    let (ra, rb) = (root(&mut parent, i as u32), root(&mut parent, j as u32));
                    parent[ra.max(rb) as usize] = ra.min(rb);
                }
                if a.x1 < b.x1 { i += 1 } else { j += 1 }
            }
            above = first..runs.len();
        }
        let mut area = vec![0u64; runs.len()];
        let mut edge = vec![false; runs.len()];
        let ids: Vec<u32> = (0..runs.len() as u32)
            .map(|i| root(&mut parent, i))
            .collect();
        for (r, id) in runs.iter().zip(&ids) {
            area[*id as usize] += (r.x1 - r.x0) as u64;
            edge[*id as usize] |=
                r.x0 == 0 || r.x1 as usize == w || r.y == 0 || r.y as usize == h - 1;
        }
        for (r, id) in runs.iter().zip(&ids) {
            let (n, e) = (area[*id as usize], edge[*id as usize]);
            let flip = if r.shape {
                n < min_spot as u64
            } else {
                n < min_hole as u64 && !e
            };
            if flip {
                let i = self.idx(r.x0 as usize, r.y as usize);
                for v in &mut self.v[i..][..(r.x1 - r.x0) as usize] {
                    *v = -*v;
                }
            }
        }
    }

    fn brush(&mut self, s: &Stroke) {
        let off = pt(self.x0 as f64, self.y0 as f64);
        let pts: Vec<Pt> = s.points.iter().map(|p| *p - off).collect();
        if pts.is_empty() {
            return;
        }
        // 1 区間ずつ、その周りだけを塗る。跡の全体を囲んで塗ると、点の多い長い跡で固まる
        let last = pts.len() - 1;
        for i in 0..last.max(1) {
            let seg = Seg {
                a: pts[i],
                b: pts[(i + 1).min(last)],
                bulge: 0.0,
            };
            let Some(r) = Rect::of([seg.a, seg.b]) else {
                continue;
            };
            self.edit(r.grow(s.radius + 2.0), |p, v| {
                let d = seg.dist(p);
                let k = ((s.radius - d) * 256.0).clamp(-16000.0, 16000.0) as i16 | 1;
                if s.paint { v.max(k) } else { v.min(-k) }
            });
        }
    }

    fn crop(&mut self, c: &[Pt]) {
        let off = pt(self.x0 as f64, self.y0 as f64);
        let poly: Vec<Pt> = c.iter().map(|p| *p - off).collect();
        let edges = Path::poly(poly.iter().copied(), true);
        // 行ごとに内側の区間を求め、境目の近くだけ距離を測る
        let (w, stride) = (self.w, self.w + 2);
        let h = self.h;
        let segs: Vec<_> = edges.segs().collect();
        par_rows(&mut self.v, stride, |y, row| {
            if !(1..=h).contains(&y) {
                return;
            }
            let cy = y as f64 - 0.5;
            let mut xs: Vec<f64> = segs
                .iter()
                .filter(|s| (s.a.y > cy) != (s.b.y > cy))
                .map(|s| (s.b.x - s.a.x) * (cy - s.a.y) / (s.b.y - s.a.y) + s.a.x)
                .collect();
            xs.sort_by(f64::total_cmp);
            let near: Vec<_> = segs
                .iter()
                .filter(|s| cy > s.a.y.min(s.b.y) - 2.0 && cy < s.a.y.max(s.b.y) + 2.0)
                .collect();
            for x in 0..w {
                let p = pt(x as f64 + 0.5, cy);
                let inside = xs.partition_point(|e| *e <= p.x) % 2 == 1;
                let v = &mut row[x + 1];
                if !inside && *v < 0 {
                    continue;
                }
                let d = near
                    .iter()
                    .filter(|s| p.x > s.a.x.min(s.b.x) - 2.0 && p.x < s.a.x.max(s.b.x) + 2.0)
                    .map(|s| s.dist(p))
                    .fold(60.0, f64::min);
                let k = (if inside { d } else { -d } * 256.0) as i16 | 1;
                *v = (*v).min(k);
            }
        });
    }

    fn edit(&mut self, r: Rect, f: impl Fn(Pt, i16) -> i16) {
        let x0 = r.min.x.floor().clamp(0.0, self.w as f64) as usize;
        let x1 = r.max.x.ceil().clamp(0.0, self.w as f64) as usize;
        let y0 = r.min.y.floor().clamp(0.0, self.h as f64) as usize;
        let y1 = r.max.y.ceil().clamp(0.0, self.h as f64) as usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = self.idx(x, y);
                self.v[i] = f(pt(x as f64 + 0.5, y as f64 + 0.5), self.v[i]);
            }
        }
    }

    /// 白黒の画像にする。形が黒。
    pub fn mask(&self) -> Vec<Rgba> {
        let mut out = vec![[0u8; 4]; self.w * self.h];
        par_rows(&mut out, self.w, |y, row| {
            for (x, d) in row.iter_mut().enumerate() {
                let g = if self.is_shape(x, y) { 40 } else { 250 };
                *d = [g, g, g, 255];
            }
        });
        out
    }

    /// 境目をたどる。形を同じ側に見て回るので、外形と穴で面積の符号が逆になる。
    fn trace(&self) -> Vec<Vec<Pt>> {
        let s = self.w + 2;
        let v = |x: usize, y: usize| self.v[y * s + x] as f64;
        let on = |x: usize, y: usize| self.v[y * s + x] > 0;
        let mut seen = vec![0u64; (s * (self.h + 2)).div_ceil(64)];
        let mut out = Vec::new();
        // 節点 (x, y) は画素の中心。余白の分だけずれている
        let at = |x: f64, y: f64| pt(x - 0.5 + self.x0 as f64, y - 0.5 + self.y0 as f64);
        for y in 0..self.h + 2 {
            let row = &self.v[y * s..][..s];
            for x in 0..s - 1 {
                if (row[x] > 0) == (row[x + 1] > 0) {
                    continue;
                }
                let bit = y * s + x;
                if seen[bit / 64] >> (bit % 64) & 1 == 1 {
                    continue;
                }
                let mut line = Vec::new();
                // 辺: 0 上、1 右、2 下、3 左。(cx, cy) は左上の節点で表すマス
                let (mut cx, mut cy, mut from) = if row[x] > 0 { (x, y - 1, 2) } else { (x, y, 0) };
                loop {
                    let (hx, hy) = (cx, if from == 2 { cy + 1 } else { cy });
                    if from == 0 || from == 2 {
                        let bit = hy * s + hx;
                        if seen[bit / 64] >> (bit % 64) & 1 == 1 {
                            break;
                        }
                        seen[bit / 64] |= 1 << (bit % 64);
                    }
                    line.push(match from {
                        0 | 2 => {
                            let (a, b) = (v(hx, hy), v(hx + 1, hy));
                            at(hx as f64 + a / (a - b), hy as f64)
                        }
                        _ => {
                            let vx = if from == 1 { cx + 1 } else { cx };
                            let (a, b) = (v(vx, cy), v(vx, cy + 1));
                            at(vx as f64, cy as f64 + a / (a - b))
                        }
                    });
                    let c = [
                        on(cx, cy),
                        on(cx + 1, cy),
                        on(cx + 1, cy + 1),
                        on(cx, cy + 1),
                    ];
                    let cut = [c[0] != c[1], c[1] != c[2], c[2] != c[3], c[3] != c[0]];
                    let to = if cut.iter().all(|k| *k) {
                        // 形が斜めに向かい合う所。真ん中の値で、つながるかを決める
                        let mid =
                            v(cx, cy) + v(cx + 1, cy) + v(cx, cy + 1) + v(cx + 1, cy + 1) > 0.0;
                        if c[0] == mid {
                            [1, 0, 3, 2][from]
                        } else {
                            [3, 2, 1, 0][from]
                        }
                    } else {
                        (0..4).find(|k| *k != from && cut[*k]).unwrap_or(from)
                    };
                    (cx, cy, from) = match to {
                        0 => (cx, cy - 1, 2),
                        1 => (cx + 1, cy, 3),
                        2 => (cx, cy + 1, 0),
                        _ => (cx - 1, cy, 1),
                    };
                }
                if line.len() > 2 {
                    out.push(line);
                }
            }
        }
        out
    }

    /// 外形と穴を、直線と円弧の線にして返す。大きい順。
    pub fn outlines(&self) -> Vec<Outline> {
        let mut out: Vec<Outline> = self
            .trace()
            .into_iter()
            .map(|p| {
                let area = Path::poly(p.iter().copied(), true).area();
                Outline {
                    path: fit_traced(&p, FIT_PX),
                    hole: area > 0.0,
                    area: area.abs(),
                }
            })
            .filter(|o| o.area > 4.0 && o.path.v.len() >= 2)
            .collect();
        out.sort_by(|a, b| b.area.total_cmp(&a.area));
        out
    }
}

/// 認識した線を直線と円弧に置き換えるときのずれの上限 (画素)
const FIT_PX: f64 = 0.4;

#[derive(Clone, Debug)]
pub struct Outline {
    pub path: Path,
    pub hole: bool,
    /// 画素の数で表した面積
    pub area: f64,
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// 形の内外を返す関数から、縁をなめらかに塗った画像を作る。
    pub fn paint(
        w: u32,
        h: u32,
        dark: u8,
        light: u8,
        inside: impl Fn(Pt) -> bool + Sync,
    ) -> Picture {
        let mut px = vec![[0u8; 4]; (w * h) as usize];
        par_rows(&mut px, w as usize, |y, row| {
            for (x, d) in row.iter_mut().enumerate() {
                let n = (0..64)
                    .filter(|k| {
                        let (i, j) = (k % 8, k / 8);
                        inside(pt(
                            x as f64 + (i as f64 + 0.5) / 8.0,
                            y as f64 + (j as f64 + 0.5) / 8.0,
                        ))
                    })
                    .count() as u32;
                let g = ((dark as u32 * n + light as u32 * (64 - n)) / 64) as u8;
                *d = [g, g, g, 255];
            }
        });
        Picture::new(w, h, px).unwrap()
    }

    fn plain() -> Binarize {
        Binarize {
            min_spot: 0,
            min_hole: 0,
            ..Binarize::default()
        }
    }

    #[test]
    fn 全部白_全部黒_1_画素_細長い画像でも_落ちない() {
        let flat = Binarize {
            flatten: true,
            ..Binarize::default()
        };
        for (w, h) in [(1, 1), (1, 500), (500, 1), (2, 2), (3, 30_000)] {
            for g in [0u8, 255] {
                let pic = Picture::new(w, h, vec![[g, g, g, 255]; (w * h) as usize]).unwrap();
                for b in [plain(), Binarize::default(), flat.clone()] {
                    let f = Field::new(&pic, &b, None).unwrap();
                    let n = f.outlines().len();
                    assert!(n <= 1, "{w} x {h} {g}: {n}");
                }
            }
        }
    }

    #[test]
    fn 斜めの_1_画素の線と_端に接した形は_欠けない() {
        let pic = paint(300, 200, 0, 255, |p| (p.y - p.x * 0.5 - 20.0).abs() < 0.7);
        let found = Field::new(&pic, &plain(), None).unwrap().outlines();
        let b = found.iter().filter(|o| !o.hole).fold(None, |a, o| {
            let r = o.path.bounds().unwrap();
            Some(a.map_or(r, |a: Rect| a.union(r)))
        });
        let b = b.expect("線が見つからない");
        assert!(b.min.x < 2.0 && b.max.x > 298.0, "{b:?}");
        let pic = paint(100, 100, 0, 255, |p| p.x < 40.0);
        let found = Field::new(&pic, &plain(), None).unwrap().outlines();
        let r = found[0].path.bounds().unwrap();
        assert!(
            r.min.dist(pt(0.0, 0.0)) < 0.5 && r.max.dist(pt(40.0, 100.0)) < 0.5,
            "{r:?}"
        );
    }

    #[test]
    fn 点の多い長いブラシの跡でも_数秒で塗れる() {
        let pic = Picture::new(2000, 1500, vec![[255; 4]; 3_000_000]).unwrap();
        let stroke = Stroke {
            points: (0..600)
                .map(|i| pt(20.0 + i as f64 * 3.2, 20.0 + i as f64 * 2.4))
                .collect(),
            radius: 8.0,
            paint: true,
        };
        let b = Binarize {
            auto: false,
            strokes: vec![stroke],
            ..plain()
        };
        let at = std::time::Instant::now();
        let f = Field::new(&pic, &b, None).unwrap();
        assert!(at.elapsed().as_secs() < 8, "{:?}", at.elapsed());
        assert!(f.is_shape(20, 20) && f.is_shape(980, 740) && !f.is_shape(1000, 100));
        assert_eq!(f.outlines().len(), 1);
    }

    #[test]
    fn 円と四角の外形が_画素より細かく取れる() {
        // T1: 1 画素 = 0.1 mm なら 0.1 mm は 1 画素
        let c = pt(300.3, 280.7);
        let pic = paint(1700, 1500, 30, 230, |p| {
            p.dist(c) < 250.0 || (p.x > 600.4 && p.x < 1600.4 && p.y > 400.2 && p.y < 1400.2)
        });
        let o = Field::new(&pic, &plain(), None).unwrap().outlines();
        assert_eq!(o.len(), 2);
        let b = o[0].path.bounds().unwrap();
        assert!(
            (b.w() - 1000.0).abs() < 0.2 && (b.h() - 1000.0).abs() < 0.2,
            "{b:?}"
        );
        assert!((b.min.x - 600.4).abs() < 0.2 && (b.min.y - 400.2).abs() < 0.2);
        let b = o[1].path.bounds().unwrap();
        assert!(
            (b.w() - 500.0).abs() < 0.6 && (b.h() - 500.0).abs() < 0.6,
            "{b:?}"
        );
        assert!(b.center().dist(c) < 0.3);
        assert!(o.iter().all(|o| !o.hole && o.path.closed));
    }

    #[test]
    fn 穴は外形と区別する() {
        let c = pt(100.0, 100.0);
        let pic = paint(200, 200, 30, 230, |p| p.dist(c) < 80.0 && p.dist(c) > 30.0);
        let o = Field::new(&pic, &plain(), None).unwrap().outlines();
        assert_eq!(o.iter().map(|o| o.hole).collect::<Vec<_>>(), [false, true]);
    }

    #[test]
    fn 白黒を反転すると_白い物の形が取れる() {
        let c = pt(100.0, 100.0);
        let pic = paint(200, 200, 230, 30, |p| p.dist(c) < 50.0);
        let o = Field::new(
            &pic,
            &Binarize {
                invert: true,
                ..plain()
            },
            None,
        )
        .unwrap()
        .outlines();
        assert_eq!(o.len(), 1);
        assert!((o[0].path.bounds().unwrap().w() - 100.0).abs() < 0.6);
    }

    #[test]
    fn 小さなごみと穴だけが消える() {
        let pic = paint(300, 300, 30, 230, |p| {
            let big = p.dist(pt(150.0, 150.0)) < 100.0;
            let pin = p.dist(pt(150.0, 150.0)) < 4.0; // 約 50 画素の穴
            let hole = p.dist(pt(110.0, 150.0)) < 20.0; // 約 1257 画素の穴
            let dust = p.dist(pt(20.0, 20.0)) < 4.0;
            (big && !pin && !hole) || dust
        });
        let run = |min_spot, min_hole| {
            Field::new(
                &pic,
                &Binarize {
                    min_spot,
                    min_hole,
                    ..plain()
                },
                None,
            )
            .unwrap()
            .outlines()
            .len()
        };
        assert_eq!(run(0, 0), 4);
        assert_eq!(run(200, 0), 3);
        assert_eq!(run(200, 200), 2);
        assert_eq!(run(200, 5000), 1);
    }

    #[test]
    fn 照明のむらがあっても形が取れる() {
        // 右下へ向かって暗くなる紙。右下の紙は、左上の物より暗い
        let (w, h) = (800u32, 600u32);
        let c = pt(400.0, 300.0);
        let px: Vec<Rgba> = (0..w * h)
            .map(|i| {
                let p = pt((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
                let light = 1.0 - 0.7 * (p.x / w as f64 + p.y / h as f64) / 2.0;
                let g = (if p.dist(c) < 200.0 { 110.0 } else { 235.0 } * light) as u8;
                [g, g, g, 255]
            })
            .collect();
        let pic = Picture::new(w, h, px).unwrap();
        let good = |flatten| {
            let o = Field::new(
                &pic,
                &Binarize {
                    flatten,
                    ..Binarize::default()
                },
                None,
            )
            .unwrap()
            .outlines();
            let b = o[0].path.bounds().unwrap();
            o.len() == 1 && (b.w() - 400.0).abs() < 3.0 && (b.h() - 400.0).abs() < 3.0
        };
        assert!(
            !good(false),
            "むらを直さなくても取れるなら、この確認は意味がない"
        );
        assert!(good(true));
    }

    #[test]
    fn 切り抜いた範囲の外は形にならない() {
        let pic = paint(400, 200, 30, 230, |p| {
            p.dist(pt(100.0, 100.0)) < 60.0 || p.dist(pt(300.0, 100.0)) < 60.0
        });
        let crop = [
            pt(210.0, 10.0),
            pt(390.0, 10.0),
            pt(390.0, 190.0),
            pt(210.0, 190.0),
        ];
        let o = Field::new(&pic, &plain(), Some(&crop)).unwrap().outlines();
        assert_eq!(o.len(), 1);
        assert!(o[0].path.bounds().unwrap().center().dist(pt(300.0, 100.0)) < 0.5);
        // 斜めの切り口は、まっすぐな線になる
        let tri = [pt(300.0, 100.0), pt(395.0, 60.0), pt(395.0, 180.0)];
        let o = Field::new(&pic, &plain(), Some(&tri)).unwrap().outlines();
        assert!(
            o[0].path.v.len() < 12,
            "切り口ががたついた {}",
            o[0].path.v.len()
        );
        assert!(o[0].path.dist(pt(300.0, 100.0)) < 1.0);
    }

    #[test]
    fn ブラシで塗ると足され_消すと欠ける() {
        let pic = paint(300, 200, 30, 230, |p| p.dist(pt(100.0, 100.0)) < 50.0);
        let stroke = |paint| Stroke {
            points: vec![pt(150.0, 100.0), pt(200.0, 100.0)],
            radius: 10.0,
            paint,
        };
        let area = |strokes| {
            let o = Field::new(&pic, &Binarize { strokes, ..plain() }, None)
                .unwrap()
                .outlines();
            assert_eq!(o.len(), 1);
            (o[0].area, o[0].path.bounds().unwrap().max.x)
        };
        let (base, _) = area(vec![]);
        let (more, right) = area(vec![stroke(true)]);
        let (less, _) = area(vec![stroke(false)]);
        assert!(more > base + 900.0 && less < base - 100.0);
        assert!((right - 210.0).abs() < 0.2, "{right}");
    }

    #[test]
    fn 画像の端に接した形も閉じる() {
        let pic = paint(100, 80, 30, 230, |p| p.x < 40.0);
        let o = Field::new(&pic, &plain(), None).unwrap().outlines();
        let b = o[0].path.bounds().unwrap();
        assert!(o.len() == 1 && o[0].path.closed);
        assert!(
            (b.w() - 40.0).abs() < 0.2 && (b.h() - 80.0).abs() < 0.2,
            "{b:?}"
        );
    }

    #[test]
    fn 斜めに接する画素でも止まらない() {
        // 市松模様。境目が十字に交わる所ばかりの画像
        let px: Vec<Rgba> = (0..64 * 64)
            .map(|i| {
                if (i % 64 + i / 64) % 2 == 0 {
                    [0, 0, 0, 255]
                } else {
                    [255; 4]
                }
            })
            .collect();
        let pic = Picture::new(64, 64, px).unwrap();
        Field::new(&pic, &plain(), None).unwrap().outlines();
        // 1 色だけの画像
        let pic = Picture::new(8, 8, vec![[255; 4]; 64]).unwrap();
        assert!(Field::new(&pic, &plain(), None).unwrap().outlines().len() <= 1);
    }
}
