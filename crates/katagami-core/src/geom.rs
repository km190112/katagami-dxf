//! 点・変換・線。線は「直線と円弧のつながり」で持つ。

use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};
use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}

pub const fn pt(x: f64, y: f64) -> Pt {
    Pt { x, y }
}

impl Add for Pt {
    type Output = Pt;
    fn add(self, o: Pt) -> Pt {
        pt(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Pt {
    type Output = Pt;
    fn sub(self, o: Pt) -> Pt {
        pt(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f64> for Pt {
    type Output = Pt;
    fn mul(self, k: f64) -> Pt {
        pt(self.x * k, self.y * k)
    }
}

impl Pt {
    pub fn len(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn is_empty(self) -> bool {
        self.x == 0.0 && self.y == 0.0
    }
    pub fn dist(self, o: Pt) -> f64 {
        (self - o).len()
    }
    pub fn dot(self, o: Pt) -> f64 {
        self.x * o.x + self.y * o.y
    }
    pub fn cross(self, o: Pt) -> f64 {
        self.x * o.y - self.y * o.x
    }
    pub fn lerp(self, o: Pt, t: f64) -> Pt {
        self + (o - self) * t
    }
    pub fn unit(self) -> Pt {
        let l = self.len();
        if l > 0.0 { self * (1.0 / l) } else { self }
    }
    pub fn angle(self) -> f64 {
        self.y.atan2(self.x)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub min: Pt,
    pub max: Pt,
}

impl Rect {
    pub fn new(a: Pt, b: Pt) -> Rect {
        Rect {
            min: pt(a.x.min(b.x), a.y.min(b.y)),
            max: pt(a.x.max(b.x), a.y.max(b.y)),
        }
    }
    pub fn of(points: impl IntoIterator<Item = Pt>) -> Option<Rect> {
        points.into_iter().fold(None, |r: Option<Rect>, p| {
            Some(r.map_or(Rect { min: p, max: p }, |r| r.with(p)))
        })
    }
    pub fn with(self, p: Pt) -> Rect {
        Rect {
            min: pt(self.min.x.min(p.x), self.min.y.min(p.y)),
            max: pt(self.max.x.max(p.x), self.max.y.max(p.y)),
        }
    }
    pub fn union(self, o: Rect) -> Rect {
        self.with(o.min).with(o.max)
    }
    pub fn w(&self) -> f64 {
        self.max.x - self.min.x
    }
    pub fn h(&self) -> f64 {
        self.max.y - self.min.y
    }
    pub fn center(&self) -> Pt {
        self.min.lerp(self.max, 0.5)
    }
    pub fn grow(&self, d: f64) -> Rect {
        Rect {
            min: self.min - pt(d, d),
            max: self.max + pt(d, d),
        }
    }
    pub fn contains(&self, p: Pt) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }
    pub fn contains_rect(&self, o: &Rect) -> bool {
        self.contains(o.min) && self.contains(o.max)
    }
    pub fn touches(&self, o: &Rect) -> bool {
        self.min.x <= o.max.x
            && o.min.x <= self.max.x
            && self.min.y <= o.max.y
            && o.min.y <= self.max.y
    }
    pub fn corners(&self) -> [Pt; 4] {
        [
            self.min,
            pt(self.max.x, self.min.y),
            self.max,
            pt(self.min.x, self.max.y),
        ]
    }
}

/// x' = a x + c y + e、y' = b x + d y + f
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Default for Affine {
    fn default() -> Self {
        Affine::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };
    pub fn translate(v: Pt) -> Affine {
        Affine {
            e: v.x,
            f: v.y,
            ..Affine::IDENTITY
        }
    }
    pub fn scale(x: f64, y: f64) -> Affine {
        Affine {
            a: x,
            d: y,
            ..Affine::IDENTITY
        }
    }
    pub fn rotate(rad: f64) -> Affine {
        // 90 度の倍数は、誤差のない値にする
        let q = rad / (PI / 2.0);
        let (s, c) = if (q - q.round()).abs() < 1e-12 {
            match (q.round() as i64).rem_euclid(4) {
                0 => (0.0, 1.0),
                1 => (1.0, 0.0),
                2 => (0.0, -1.0),
                _ => (-1.0, 0.0),
            }
        } else {
            rad.sin_cos()
        };
        Affine {
            a: c,
            b: s,
            c: -s,
            d: c,
            e: 0.0,
            f: 0.0,
        }
    }
    /// 先に self、次に next を掛ける。
    pub fn then(&self, next: &Affine) -> Affine {
        let o = next.apply(pt(self.e, self.f));
        let u = next.apply_vec(pt(self.a, self.b));
        let v = next.apply_vec(pt(self.c, self.d));
        Affine {
            a: u.x,
            b: u.y,
            c: v.x,
            d: v.y,
            e: o.x,
            f: o.y,
        }
    }
    pub fn apply(&self, p: Pt) -> Pt {
        pt(
            self.a * p.x + self.c * p.y + self.e,
            self.b * p.x + self.d * p.y + self.f,
        )
    }
    pub fn apply_vec(&self, p: Pt) -> Pt {
        pt(self.a * p.x + self.c * p.y, self.b * p.x + self.d * p.y)
    }
    pub fn det(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }
    pub fn inverse(&self) -> Option<Affine> {
        let k = self.det();
        if k.abs() < 1e-300 {
            return None;
        }
        let (a, b, c, d) = (self.d / k, -self.b / k, -self.c / k, self.a / k);
        Some(Affine {
            a,
            b,
            c,
            d,
            e: -(a * self.e + c * self.f),
            f: -(b * self.e + d * self.f),
        })
    }
    /// 円が円のままになる変換か。
    pub fn keeps_circles(&self) -> bool {
        let (u, v) = (pt(self.a, self.b), pt(self.c, self.d));
        let m = u.len().max(v.len());
        (u.len() - v.len()).abs() < 1e-9 * m && u.dot(v).abs() < 1e-9 * m * m
    }
    /// 長さの倍率の代表値。
    pub fn mean_scale(&self) -> f64 {
        self.det().abs().sqrt()
    }
}

/// 頂点と、次の頂点までの線の曲がり。`bulge` は円弧の中心角の 1/4 の正接 (DXF と同じ)。0 は直線。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vertex {
    pub p: Pt,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bulge: f64,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arc {
    pub c: Pt,
    pub r: f64,
    /// 始まりの角度 (ラジアン)
    pub start: f64,
    /// 回る角度。正は x 軸から y 軸へ回る向き
    pub sweep: f64,
}

impl Arc {
    pub fn at(&self, t: f64) -> Pt {
        let a = self.start + self.sweep * t;
        self.c + pt(a.cos(), a.sin()) * self.r
    }
}

/// 2 点と曲がりから円弧を求める。直線なら None。
pub fn arc_of(p0: Pt, p1: Pt, bulge: f64) -> Option<Arc> {
    let d = p1 - p0;
    let len = d.len();
    if bulge.abs() < 1e-9 || len == 0.0 {
        return None;
    }
    let u = d * (1.0 / len);
    let c = p0.lerp(p1, 0.5) + pt(-u.y, u.x) * (len * (1.0 - bulge * bulge) / (4.0 * bulge));
    Some(Arc {
        c,
        r: len * (1.0 + bulge * bulge) / (4.0 * bulge.abs()),
        start: (p0 - c).angle(),
        sweep: 4.0 * bulge.atan(),
    })
}

fn seg_dist(p: Pt, a: Pt, b: Pt) -> f64 {
    let d = b - a;
    let l2 = d.dot(d);
    let t = if l2 > 0.0 {
        ((p - a).dot(d) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.dist(a.lerp(b, t))
}

#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub a: Pt,
    pub b: Pt,
    pub bulge: f64,
}

impl Seg {
    pub fn arc(&self) -> Option<Arc> {
        arc_of(self.a, self.b, self.bulge)
    }
    pub fn len(&self) -> f64 {
        self.arc()
            .map_or(self.a.dist(self.b), |a| a.r * a.sweep.abs())
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0.0
    }
    pub fn at(&self, t: f64) -> Pt {
        self.arc().map_or(self.a.lerp(self.b, t), |a| a.at(t))
    }
    /// `from`〜`to` (0〜1) の部分。円弧は円弧のまま。
    pub fn slice(&self, from: f64, to: f64) -> Seg {
        Seg {
            a: self.at(from),
            b: self.at(to),
            bulge: (self.bulge.atan() * (to - from)).tan(),
        }
    }
    /// `p` にいちばん近い、線の上の点。
    pub fn nearest(&self, p: Pt) -> Pt {
        let Some(arc) = self.arc() else {
            let d = self.b - self.a;
            let t = (p - self.a).dot(d) / d.dot(d).max(1e-300);
            return self.a.lerp(self.b, t.clamp(0.0, 1.0));
        };
        let t = angle_param(&arc, (p - arc.c).angle());
        if (0.0..=1.0).contains(&t) {
            arc.at(t)
        } else if p.dist(self.a) <= p.dist(self.b) {
            self.a
        } else {
            self.b
        }
    }
    /// 線分 `a`〜`b` と交わる所 (この線の 0〜1)。
    pub fn meets(&self, a: Pt, b: Pt) -> Vec<f64> {
        let d = b - a;
        let on = |t: &f64| (-1e-9..=1.0 + 1e-9).contains(t);
        let Some(arc) = self.arc() else {
            let u = self.b - self.a;
            let k = u.cross(d);
            if k.abs() < 1e-12 * u.len() * d.len() || k == 0.0 {
                return vec![];
            }
            let (t, s) = ((a - self.a).cross(d) / k, (a - self.a).cross(u) / k);
            return if on(&t) && on(&s) { vec![t] } else { vec![] };
        };
        // |a + s d - c| = r を s について解く
        let f = a - arc.c;
        let (p, q, r) = (d.dot(d), f.dot(d), f.dot(f) - arc.r * arc.r);
        let root = q * q - p * r;
        if p == 0.0 || root < 0.0 {
            return vec![];
        }
        [-root.sqrt(), root.sqrt()]
            .into_iter()
            .map(|k| (k - q) / p)
            .filter(on)
            .map(|s| angle_param(&arc, (a + d * s - arc.c).angle()))
            .filter(on)
            .collect()
    }
    pub fn dist(&self, p: Pt) -> f64 {
        let Some(arc) = self.arc() else {
            return seg_dist(p, self.a, self.b);
        };
        let t = angle_param(&arc, (p - arc.c).angle());
        if (0.0..=1.0).contains(&t) {
            (p.dist(arc.c) - arc.r).abs()
        } else {
            p.dist(self.a).min(p.dist(self.b))
        }
    }
    pub fn bounds(&self) -> Rect {
        let mut r = Rect::new(self.a, self.b);
        if let Some(arc) = self.arc() {
            for k in 0..4 {
                let t = angle_param(&arc, k as f64 * PI / 2.0);
                if (0.0..=1.0).contains(&t) {
                    r = r.with(arc.at(t));
                }
            }
        }
        r
    }
}

/// 角度が円弧の何割の所か。0〜1 が円弧の上。
fn angle_param(arc: &Arc, angle: f64) -> f64 {
    let s = arc.sweep.signum();
    ((angle - arc.start) * s).rem_euclid(TAU) / arc.sweep.abs()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Path {
    pub v: Vec<Vertex>,
    pub closed: bool,
}

/// 円弧を、ずれが `tol` 以下の折れ線にするときの本数。
fn arc_steps(a: &Arc, tol: f64) -> usize {
    let step = 2.0 * (1.0 - (tol / a.r).min(0.5)).acos();
    // 数でない値 (NaN) は 0 になるので、最後にもう一度 1 以上にする
    ((a.sweep.abs() / step).ceil().clamp(1.0, 20_000.0) as usize).max(1)
}
/// 変換で長さがいちばん伸びる倍率。
fn stretch(m: &Affine) -> f64 {
    pt(m.a, m.b).len().max(pt(m.c, m.d).len()).max(1e-12)
}

impl Path {
    pub fn poly(points: impl IntoIterator<Item = Pt>, closed: bool) -> Path {
        Path {
            v: points
                .into_iter()
                .map(|p| Vertex { p, bulge: 0.0 })
                .collect(),
            closed,
        }
    }
    /// `a` から `b` まで、`c` を通る円弧。3 点が一直線なら直線。
    pub fn arc_through(a: Pt, c: Pt, b: Pt) -> Path {
        let (u, v) = (a - c, b - c);
        let side = (b - a).cross(c - a);
        // c から a と b を見込む角度から、円弧の中心角の 1/4 が決まる
        let seen = u.cross(v).abs().atan2(u.dot(v));
        let flat = side.abs() <= 1e-9 * a.dist(b).powi(2);
        // 円に近くなりすぎると、半径が計算できない
        let bulge = if flat {
            0.0
        } else {
            -((PI - seen) / 2.0).tan().min(1e3) * side.signum()
        };
        Path {
            v: vec![Vertex { p: a, bulge }, Vertex { p: b, bulge: 0.0 }],
            closed: false,
        }
    }
    pub fn rect(r: Rect) -> Path {
        Path::poly(r.corners(), true)
    }
    pub fn circle(c: Pt, r: f64) -> Path {
        Path {
            v: [pt(c.x - r, c.y), pt(c.x + r, c.y)]
                .map(|p| Vertex { p, bulge: 1.0 })
                .to_vec(),
            closed: true,
        }
    }
    /// 全体が 1 つの円なら、中心と半径を返す。
    pub fn as_circle(&self, tol: f64) -> Option<(Pt, f64)> {
        if !self.closed || self.v.len() < 2 {
            return None;
        }
        let arcs: Option<Vec<Arc>> = self.segs().map(|s| s.arc()).collect();
        let arcs = arcs?;
        let total: f64 = arcs.iter().map(|a| a.sweep).sum();
        if (total.abs() - TAU).abs() > 1e-3 {
            return None;
        }
        let len: f64 = arcs.iter().map(|a| a.sweep.abs()).sum();
        let mean =
            |f: &dyn Fn(&Arc) -> f64| arcs.iter().map(|a| f(a) * a.sweep.abs()).sum::<f64>() / len;
        let (c, r) = (pt(mean(&|a| a.c.x), mean(&|a| a.c.y)), mean(&|a| a.r));
        self.segs()
            .all(|s| {
                [0.0, 0.25, 0.5, 0.75]
                    .iter()
                    .all(|t| (s.at(*t).dist(c) - r).abs() <= tol)
            })
            .then_some((c, r))
    }
    /// `at` にいちばん近い所に点を足す。形は変わらない。足した点の番号を返す。
    pub fn insert_near(&mut self, at: Pt) -> Option<usize> {
        let (i, seg) = self
            .segs()
            .enumerate()
            .min_by(|a, b| a.1.dist(at).total_cmp(&b.1.dist(at)))?;
        let t = match seg.arc() {
            None => {
                let d = seg.b - seg.a;
                (at - seg.a).dot(d) / d.dot(d).max(1e-300)
            }
            Some(_) => {
                // 円弧の上は角度で等分されるので、近い所を細かく探す
                let near = |t: &f64| seg.at(*t).dist(at);
                let ts = (0..=1000).map(|k| k as f64 / 1000.0);
                ts.min_by(|a, b| near(a).total_cmp(&near(b))).unwrap_or(0.5)
            }
        }
        .clamp(0.02, 0.98);
        let p = seg.at(t);
        let quarter = self.v[i].bulge.atan();
        self.v[i].bulge = (quarter * t).tan();
        self.v.insert(
            i + 1,
            Vertex {
                p,
                bulge: (quarter * (1.0 - t)).tan(),
            },
        );
        Some(i + 1)
    }

    /// 点を消し、両隣を直線でつなぐ。形が残らないときは false を返し、何もしない。
    pub fn remove(&mut self, i: usize) -> bool {
        let least = if self.closed { 3 } else { 2 };
        if i >= self.v.len() || self.v.len() <= least {
            return false;
        }
        self.v.remove(i);
        let n = self.v.len();
        self.v[(i + n - 1) % n].bulge = 0.0;
        true
    }

    /// `picked` の点をまとめて消し、残った両側の点をまっすぐつなぐ。
    /// 消す点がないときと、形が残らないとき (閉じた線は 3 点、開いた線は 2 点を下回る) は None。
    pub fn remove_all(&self, picked: &[usize]) -> Option<Path> {
        let n = self.v.len();
        let mut gone = vec![false; n];
        for &i in picked {
            if let Some(g) = gone.get_mut(i) {
                *g = true;
            }
        }
        let left = gone.iter().filter(|g| !**g).count();
        if left == n || left < if self.closed { 3 } else { 2 } {
            return None;
        }
        let v = (0..n).filter(|i| !gone[*i]).map(|i| Vertex {
            p: self.v[i].p,
            bulge: if gone[(i + 1) % n] {
                0.0
            } else {
                self.v[i].bulge
            },
        });
        Some(Path {
            v: v.collect(),
            closed: self.closed,
        })
    }

    /// 角を消して直線にする。開いた線の両端は残す。できないときは `remove_all` と同じ。
    pub fn straighten(&self, picked: &[usize]) -> Option<Path> {
        let last = self.v.len().checked_sub(1)?;
        let inner: Vec<usize> = picked
            .iter()
            .copied()
            .filter(|i| self.closed || (*i != 0 && *i != last))
            .collect();
        self.remove_all(&inner)
    }

    pub fn segs(&self) -> impl Iterator<Item = Seg> + '_ {
        let n = self.v.len();
        let count = if n < 2 {
            0
        } else if self.closed {
            n
        } else {
            n - 1
        };
        (0..count).map(move |i| Seg {
            a: self.v[i].p,
            b: self.v[(i + 1) % n].p,
            bulge: self.v[i].bulge,
        })
    }
    pub fn length(&self) -> f64 {
        self.segs().map(|s| s.len()).sum()
    }
    /// 続いた線をつないで、開いた線にする。
    pub fn joined(segs: &[Seg]) -> Option<Path> {
        let last = segs.last()?;
        let v = segs.iter().map(|s| Vertex {
            p: s.a,
            bulge: s.bulge,
        });
        Some(Path {
            v: v.chain([Vertex {
                p: last.b,
                bulge: 0.0,
            }])
            .collect(),
            closed: false,
        })
    }
    /// 始まりから測った長さ `from`〜`to` の部分。
    pub fn between(&self, from: f64, to: f64) -> Option<Path> {
        let mut done = 0.0;
        let mut out = Vec::new();
        for s in self.segs() {
            let len = s.len();
            let (a, b) = ((from - done) / len, (to - done) / len);
            done += len;
            let (a, b) = (a.max(0.0), b.min(1.0));
            // 端数で残る、長さのない切れ端は入れない
            if len > 0.0 && (b - a) * len > 1e-9 {
                out.push(s.slice(a, b));
            }
        }
        Path::joined(&out)
    }
    /// 囲む面積。向きで符号が変わる。
    pub fn area(&self) -> f64 {
        self.segs()
            .map(|s| {
                let arc = s
                    .arc()
                    .map_or(0.0, |a| a.r * a.r * (a.sweep - a.sweep.sin()) / 2.0);
                s.a.cross(s.b) / 2.0 + arc
            })
            .sum()
    }
    pub fn bounds(&self) -> Option<Rect> {
        self.segs()
            .map(|s| s.bounds())
            .reduce(Rect::union)
            .or_else(|| Rect::of(self.v.iter().map(|v| v.p)))
    }
    pub fn dist(&self, p: Pt) -> f64 {
        self.segs().map(|s| s.dist(p)).fold(f64::INFINITY, f64::min)
    }
    pub fn reversed(&self) -> Path {
        let n = self.v.len();
        let v = (0..n)
            .map(|i| {
                let k = n - 1 - i;
                let prev = (k + n - 1) % n;
                let last = !self.closed && k == 0;
                Vertex {
                    p: self.v[k].p,
                    bulge: if last { 0.0 } else { -self.v[prev].bulge },
                }
            })
            .collect();
        Path {
            v,
            closed: self.closed,
        }
    }
    /// 折れ線にする。円弧からのずれは `tol` 以下。閉じた線では始点を最後に繰り返さない。
    pub fn flatten(&self, tol: f64) -> Vec<Pt> {
        let mut out = Vec::with_capacity(self.v.len());
        for s in self.segs() {
            out.push(s.a);
            if let Some(a) = s.arc() {
                let n = arc_steps(&a, tol);
                out.extend((1..n).map(|i| a.at(i as f64 / n as f64)));
            }
        }
        if !self.closed || self.v.len() < 2 {
            out.extend(self.v.last().map(|v| v.p));
        }
        out
    }
    /// `transform` の途中でできる点の数。実際に変換する前に、多すぎないかを確かめるために使う。
    pub fn transform_cost(&self, m: &Affine, tol: f64) -> usize {
        if m.keeps_circles() {
            return self.v.len();
        }
        let tol = tol * 0.2 / stretch(m);
        let steps = |s: Seg| s.arc().map_or(1, |a| arc_steps(&a, tol));
        self.segs().map(steps).sum::<usize>().max(self.v.len())
    }
    /// 円が円でなくなる変換では、先に細かい折れ線にする。`tol` は変換後の長さ。
    pub fn transform(&self, m: &Affine, tol: f64) -> Path {
        if m.keeps_circles() || self.v.iter().all(|v| v.bulge == 0.0) {
            let flip = m.det() < 0.0;
            return Path {
                v: self
                    .v
                    .iter()
                    .map(|v| Vertex {
                        p: m.apply(v.p),
                        bulge: if flip { -v.bulge } else { v.bulge },
                    })
                    .collect(),
                closed: self.closed,
            };
        }
        let pts: Vec<Pt> = self
            .flatten(tol * 0.2 / stretch(m))
            .iter()
            .map(|p| m.apply(*p))
            .collect();
        crate::fit::fit(&pts, self.closed, tol * 0.8)
    }
    pub fn contains(&self, p: Pt) -> bool {
        in_polygon(
            &self.flatten(self.bounds().map_or(1.0, |b| (b.w() + b.h()) * 1e-4)),
            p,
        )
    }
}

pub fn in_polygon(poly: &[Pt], p: Pt) -> bool {
    let mut inside = false;
    let mut a = match poly.last() {
        Some(a) => *a,
        None => return false,
    };
    for &b in poly {
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        a = b;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn at(path: &Path) -> Vec<(f64, f64)> {
        path.v.iter().map(|v| (v.p.x, v.p.y)).collect()
    }

    /// 100×100 の四角の上の辺と下の辺に、中点を足したもの
    fn six() -> Path {
        let xy = [
            (0.0, 0.0),
            (50.0, -10.0),
            (100.0, 0.0),
            (100.0, 100.0),
            (50.0, 110.0),
            (0.0, 100.0),
        ];
        Path::poly(xy.map(|(x, y)| pt(x, y)), true)
    }

    #[test]
    fn 離れた_2_か所は_それぞれ直線になる() {
        let p = six().straighten(&[1, 4]).unwrap();
        assert_eq!(
            at(&p),
            [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
        );
        assert!(p.closed);
    }

    #[test]
    fn 始点をまたぐ範囲と円弧は_まっすぐになる() {
        let mut p = six();
        // すべての辺を円弧にする
        p.v.iter_mut().for_each(|v| v.bulge = 0.3);
        let s = p.straighten(&[5, 0]).unwrap();
        assert_eq!(
            at(&s),
            [(50.0, -10.0), (100.0, 0.0), (100.0, 100.0), (50.0, 110.0)]
        );
        // 消した所をつなぐ辺 (最後の点から始点へ) だけが直線
        let bulge: Vec<f64> = s.v.iter().map(|v| v.bulge).collect();
        assert_eq!(bulge, [0.3, 0.3, 0.3, 0.0]);
    }

    #[test]
    fn 下限を下回るときと円は_直線にしない() {
        assert!(six().straighten(&[0, 1, 2]).is_some());
        assert!(six().straighten(&[0, 1, 2, 3]).is_none());
        assert!(six().straighten(&[]).is_none());
        assert!(six().straighten(&[99]).is_none());
        assert!(Path::circle(pt(0.0, 0.0), 10.0).straighten(&[0]).is_none());
    }

    #[test]
    fn 開いた線は_両端を残す() {
        let open = Path::poly([0.0, 1.0, 2.0, 3.0].map(|x| pt(x, x * x)), false);
        let s = open.straighten(&[0, 1, 2, 3]).unwrap();
        assert_eq!(at(&s), [(0.0, 0.0), (3.0, 9.0)]);
        assert!(open.straighten(&[0, 3]).is_none());
        // Delete は端も消す
        assert_eq!(
            at(&open.remove_all(&[0, 1]).unwrap()),
            [(2.0, 4.0), (3.0, 9.0)]
        );
        assert!(open.remove_all(&[0, 1, 2]).is_none());
    }

    #[test]
    fn 円の面積と長さと範囲が正しい() {
        let c = Path::circle(pt(10.0, 20.0), 5.0);
        assert!(close(c.area().abs(), PI * 25.0), "{}", c.area());
        assert!(close(c.length(), TAU * 5.0));
        let b = c.bounds().unwrap();
        assert!(close(b.w(), 10.0) && close(b.h(), 10.0) && close(b.min.y, 15.0));
        let (p, r) = c.as_circle(1e-6).unwrap();
        assert!(close(p.x, 10.0) && close(p.y, 20.0) && close(r, 5.0));
    }

    #[test]
    fn 円弧の中心は_曲がりの向きと合う() {
        // 正の曲がりは、(0,0) から (2,0) へ下側 (y が小さいほう) を通る
        let s = Seg {
            a: pt(0.0, 0.0),
            b: pt(2.0, 0.0),
            bulge: 1.0,
        };
        let m = s.at(0.5);
        assert!(close(m.x, 1.0) && close(m.y, -1.0), "{m:?}");
        let q = Seg {
            bulge: (PI / 8.0).tan(),
            ..s
        }; // 90 度
        assert!(close(q.arc().unwrap().sweep, PI / 2.0));
        assert!(q.at(0.0).dist(q.a) < 1e-9 && q.at(1.0).dist(q.b) < 1e-9);
    }

    #[test]
    fn 逆向きにしても形は同じで_面積の符号だけ変わる() {
        let p = Path {
            v: vec![
                Vertex {
                    p: pt(0.0, 0.0),
                    bulge: 0.3,
                },
                Vertex {
                    p: pt(10.0, 0.0),
                    bulge: 0.0,
                },
                Vertex {
                    p: pt(10.0, 8.0),
                    bulge: -0.2,
                },
            ],
            closed: true,
        };
        let r = p.reversed();
        assert!(close(p.area(), -r.area()) && close(p.length(), r.length()));
        for s in p.segs() {
            assert!(r.dist(s.at(0.37)) < 1e-9);
        }
        let open = Path { closed: false, ..p };
        assert!(close(open.reversed().length(), open.length()));
        assert_eq!(open.reversed().v.last().unwrap().bulge, 0.0);
    }

    #[test]
    fn 反転と回転で円弧が裏返らない() {
        let p = Path {
            v: vec![
                Vertex {
                    p: pt(0.0, 0.0),
                    bulge: 0.5,
                },
                Vertex {
                    p: pt(4.0, 0.0),
                    bulge: 0.0,
                },
                Vertex {
                    p: pt(4.0, 3.0),
                    bulge: 0.0,
                },
            ],
            closed: true,
        };
        let m = Affine::scale(-2.0, 2.0)
            .then(&Affine::rotate(0.7))
            .then(&Affine::translate(pt(5.0, -3.0)));
        let q = p.transform(&m, 0.01);
        for (s, t) in p.segs().zip(q.segs()) {
            assert!(m.apply(s.at(0.3)).dist(t.at(0.3)) < 1e-9);
        }
        let back = m.then(&m.inverse().unwrap());
        assert!(back.apply(pt(3.0, 4.0)).dist(pt(3.0, 4.0)) < 1e-9);
    }

    #[test]
    fn 縦横の倍率が違うと_円はだ円になる() {
        let e = Path::circle(pt(0.0, 0.0), 10.0).transform(&Affine::scale(2.0, 1.0), 0.02);
        let b = e.bounds().unwrap();
        assert!((b.w() - 40.0).abs() < 0.05 && (b.h() - 20.0).abs() < 0.05);
        for i in 0..100 {
            let a = i as f64 / 100.0 * TAU;
            assert!(e.dist(pt(20.0 * a.cos(), 10.0 * a.sin())) < 0.03);
        }
    }

    #[test]
    fn 折れ線にしたときのずれは決めた値以下() {
        let c = Path::circle(pt(0.0, 0.0), 500.0);
        let f = c.flatten(0.01);
        let n = f.len();
        for i in 0..n {
            let m = f[i].lerp(f[(i + 1) % n], 0.5);
            assert!((m.len() - 500.0).abs() <= 0.0101);
        }
    }

    #[test]
    fn 直角の回転は誤差が出ない() {
        assert_eq!(Affine::rotate(PI / 2.0).apply(pt(3.0, 0.0)), pt(0.0, 3.0));
    }

    #[test]
    fn 点を足しても形は変わらず_消すと直線になる() {
        let mut c = Path::circle(pt(0.0, 0.0), 10.0);
        let i = c.insert_near(pt(0.0, 11.0)).unwrap();
        assert_eq!((i > 0, c.v.len()), (true, 3));
        assert!((c.area().abs() - std::f64::consts::PI * 100.0).abs() < 1e-6);
        assert!(!c.remove(0), "3 点より少なくはできない");
        let mut r = Path::rect(Rect::new(pt(0.0, 0.0), pt(10.0, 6.0)));
        r.insert_near(pt(4.0, -1.0)).unwrap();
        assert!(
            (r.area().abs() - 60.0).abs() < 1e-9
                && r.v.iter().any(|v| v.p.dist(pt(4.0, 0.0)) < 1e-9)
        );
        let corner = r.v.iter().position(|v| v.p == pt(10.0, 6.0)).unwrap();
        assert!(r.remove(corner));
        assert!((r.area().abs() - 30.0).abs() < 1e-9);
    }
}
