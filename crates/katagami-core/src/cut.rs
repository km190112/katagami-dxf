//! 広げる・縮める、分割、合わせ印。長さは mm。

use crate::dxf::{Layer, Shape};
use crate::fit::fit;
use crate::geom::{Path, Pt, Rect, Seg, in_polygon, pt};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

type Ring = Vec<[f64; 2]>;

/// 計算のために折れ線にするときのずれと、円弧に戻すときのずれ
const FLAT: f64 = 0.002;
const REFIT: f64 = 0.008;

/// 左回り (面積が正) の折れ線にする。曲がりは 3 度ずつ以下に分ける。
fn ring(p: &Path, ccw: bool) -> Ring {
    let p = if (p.area() > 0.0) == ccw {
        p.clone()
    } else {
        p.reversed()
    };
    let mut out = Vec::new();
    for s in p.segs() {
        let n = s.arc().map_or(1, |a| {
            let by_tol = 2.0 * (1.0 - (FLAT / a.r).min(0.5)).acos();
            (a.sweep.abs() / by_tol.min(0.05))
                .ceil()
                .clamp(1.0, 20_000.0) as usize
        });
        out.extend((0..n).map(|i| {
            let q = s.at(i as f64 / n as f64);
            [q.x, q.y]
        }));
    }
    out
}

fn path_of(r: &Ring) -> Path {
    let p: Vec<Pt> = r.iter().map(|q| pt(q[0], q[1])).collect();
    fit(&p, true, REFIT)
}

/// 線、広げる幅、角を丸めるか、広げた結果
type Made = (Path, f64, bool, Vec<Path>);

/// `offset` と同じ。長い線は直前の結果を覚えておき、点検や分割で何度も計算し直さない。
pub fn offset_cached(path: &Path, d: f64, round: bool) -> Vec<Path> {
    static MADE: Mutex<VecDeque<Made>> = Mutex::new(VecDeque::new());
    if path.v.len() < 100 {
        return offset(path, d, round);
    }
    let lock = || MADE.lock().unwrap_or_else(PoisonError::into_inner);
    let same = |m: &&Made| m.1 == d && m.2 == round && m.0 == *path;
    if let Some(m) = lock().iter().find(same) {
        return m.3.clone();
    }
    let made = offset(path, d, round);
    let mut list = lock();
    list.push_front((path.clone(), d, round, made.clone()));
    list.truncate(64);
    made
}

/// 閉じた線を `d` だけ外へ広げる (負なら内へ縮める)。細い所が消えると、線が分かれたりなくなったりする。
pub fn offset(path: &Path, d: f64, round: bool) -> Vec<Path> {
    if d == 0.0 || !path.closed {
        return vec![path.clone()];
    }
    if let Some((c, r)) = path.as_circle(1e-3) {
        return if r + d > 0.0 {
            vec![Path::circle(c, r + d)]
        } else {
            vec![]
        };
    }
    grow(&ring(path, true), d, round)
        .iter()
        .map(path_of)
        .filter(|p| p.v.len() > 1 && p.area().abs() > 1e-3)
        .collect()
}

/// 角の丸みを折れ線にするときの、1 本あたりの角度
fn round_step(d: f64) -> f64 {
    (0.006 / d.abs()).sqrt().clamp(0.01, 0.12)
}
/// これより鋭い角は、とがらせずに切り落とす (ラジアン)
const MITER: f64 = 0.35;

/// 左回りの折れ線を `d` だけ広げる (負なら縮める)。
///
/// 写真の輪郭は短い線が何千本もあり、一度に広げると、重なり合う円弧の数が膨らんで何秒もかかる。
/// 丸く広げるときは、小さく広げてざらつきを消してから残りを広げても、結果は同じになる。
fn grow(r: &Ring, d: f64, round: bool) -> Vec<Ring> {
    let step = |shapes: &Vec<Vec<Ring>>, d: f64| {
        let join = if round {
            LineJoin::Round(round_step(d))
        } else {
            LineJoin::Miter(MITER)
        };
        shapes.outline_as::<i64>(&OutlineStyle::new(d).line_join(join))
    };
    let mut shapes = vec![vec![r.clone()]];
    let mut done = 0.0;
    let thin = |shapes: &mut Vec<Vec<Ring>>| {
        shapes.iter_mut().flatten().for_each(|r| *r = thinned(r));
    };
    if round && r.len() > 500 {
        for k in STAGES.into_iter().filter(|k| *k < d.abs() * 0.7) {
            thin(&mut shapes);
            shapes = step(&shapes, (k - done) * d.signum());
            done = k;
        }
    }
    if done > 0.0 {
        thin(&mut shapes);
    }
    shapes = step(&shapes, d - done * d.signum());
    shapes.into_iter().flatten().collect()
}
const STAGES: [f64; 3] = [0.1, 0.4, 1.5];

/// ほぼ一直線に並ぶ点を間引く。形のずれは 0.0005 mm 以下。
fn thinned(r: &Ring) -> Ring {
    let n = r.len();
    if n < 8 {
        return r.clone();
    }
    let p = |i: usize| pt(r[i % n][0], r[i % n][1]);
    let mut keep = vec![false; n];
    (keep[0], keep[n / 2]) = (true, true);
    let mut todo = vec![(0, n / 2), (n / 2, n)];
    while let Some((a, b)) = todo.pop() {
        let line = Seg {
            a: p(a),
            b: p(b),
            bulge: 0.0,
        };
        let far = (a + 1..b)
            .map(|i| (line.dist(p(i)), i))
            .max_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((d, i)) = far
            && d > 0.0005
        {
            keep[i] = true;
            todo.extend([(a, i), (i, b)]);
        }
    }
    (0..n).filter(|i| keep[*i]).map(|i| r[i]).collect()
}

/// 切り抜いた後に残る形。外形から穴を引いたもの。
#[derive(Clone, Debug, Default)]
pub struct Region {
    rings: Vec<Ring>,
}

impl Region {
    /// (閉じた線, 穴か)
    pub fn new<'a>(lines: impl IntoIterator<Item = (&'a Path, bool)>) -> Region {
        let lines: Vec<(&Path, bool)> = lines
            .into_iter()
            .filter(|(p, _)| p.closed && p.v.len() > 1)
            .collect();
        // 穴の中にある外形 (島) は、穴を引いた後に足す。一緒に引くと、島が丸ごと消える
        // (線, 範囲, 面積)。線の多い図面もあるので、範囲で先にふるう
        let boxed = |p: &'a Path| Some((p, p.bounds()?, p.area().abs()));
        let holes: Vec<_> = lines
            .iter()
            .filter(|l| l.1)
            .filter_map(|l| boxed(l.0))
            .collect();
        let within = |p: &Path, size: f64, o: &(&Path, Rect, f64)| {
            o.2 > size && o.1.contains(p.v[0].p) && o.0.contains(p.v[0].p)
        };
        let islands: Vec<_> = lines
            .iter()
            .filter(|l| !l.1)
            .filter(|l| {
                let size = l.0.area().abs();
                holes.iter().any(|h| within(l.0, size, h))
            })
            .filter_map(|l| boxed(l.0))
            .collect();
        if islands.is_empty() {
            return Region::flat(lines);
        }
        // 島と、島の中にある線をまとめて、同じ決まりで作る
        let (in_island, rest): (Vec<_>, Vec<_>) = lines.iter().copied().partition(|l| {
            let size = l.0.area().abs();
            islands
                .iter()
                .any(|i| std::ptr::eq(i.0, l.0) || within(l.0, size, i))
        });
        // 外側に何も残らないことはない (島があるのは、穴より外に外形があるとき) が、念のため止める
        if rest.is_empty() {
            return Region::flat(in_island);
        }
        Region::union(&[Region::new(rest), Region::new(in_island)])
    }
    fn flat<'a>(lines: impl IntoIterator<Item = (&'a Path, bool)>) -> Region {
        let (mut outer, mut holes) = (Vec::new(), Vec::new());
        for (p, hole) in lines {
            if hole {
                holes.push(ring(p, true))
            } else {
                outer.push(ring(p, true))
            }
        }
        let shapes = if holes.is_empty() {
            outer.overlay_as::<i64>(&holes, OverlayRule::Subject, FillRule::NonZero)
        } else {
            outer.overlay_as::<i64>(&holes, OverlayRule::Difference, FillRule::NonZero)
        };
        Region {
            rings: shapes.into_iter().flatten().collect(),
        }
    }
    /// 多角形をまとめた形。回る向きはそろえるので、どちら回りでもよい。
    pub fn from_polygons(list: impl IntoIterator<Item = Vec<Pt>>) -> Region {
        let rings: Vec<Ring> = list
            .into_iter()
            .filter(|p| p.len() > 2)
            .map(|mut p| {
                let n = p.len();
                if (0..n).map(|i| p[i].cross(p[(i + 1) % n])).sum::<f64>() < 0.0 {
                    p.reverse();
                }
                p.iter().map(|q| [q.x, q.y]).collect()
            })
            .collect();
        Region::union(&[Region { rings }])
    }
    /// この形から `o` を引いた残り。細かいくずは捨てる。
    pub fn subtract(&self, o: &Region) -> Region {
        let shapes =
            self.rings
                .overlay_as::<i64>(&o.rings, OverlayRule::Difference, FillRule::NonZero);
        let mut rings: Vec<Ring> = shapes.into_iter().flatten().collect();
        rings.retain(|r| {
            let r = Region {
                rings: vec![r.clone()],
            };
            r.area().abs() > 0.05
        });
        Region { rings }
    }
    /// 画面で塗るための多角形。穴も 1 つの多角形なので、偶奇の規則で塗る。
    pub fn polygons(&self) -> Vec<Vec<Pt>> {
        self.rings
            .iter()
            .map(|r| r.iter().map(|q| pt(q[0], q[1])).collect())
            .collect()
    }
    /// 原点を基準に、縦横の倍率を掛けた形。
    pub fn scaled(&self, x: f64, y: f64) -> Region {
        Region {
            rings: self
                .rings
                .iter()
                .map(|r| r.iter().map(|q| [q[0] * x, q[1] * y]).collect())
                .collect(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.rings.is_empty()
    }
    pub fn bounds(&self) -> Option<Rect> {
        Rect::of(self.rings.iter().flatten().map(|p| pt(p[0], p[1])))
    }
    pub fn area(&self) -> f64 {
        self.rings
            .iter()
            .map(|r| {
                let n = r.len();
                (0..n)
                    .map(|i| {
                        pt(r[i][0], r[i][1]).cross(pt(r[(i + 1) % n][0], r[(i + 1) % n][1])) / 2.0
                    })
                    .sum::<f64>()
            })
            .sum()
    }
    pub fn contains(&self, p: Pt) -> bool {
        self.rings
            .iter()
            .filter(|r| in_polygon(&r.iter().map(|q| pt(q[0], q[1])).collect::<Vec<_>>(), p))
            .count()
            % 2
            == 1
    }
    /// 線のうち、材料の上にある部分。円弧は円弧のまま。縁に重なる所は、上にあるとみなす。
    pub fn clip_line(&self, path: &Path) -> Vec<Path> {
        const EDGE: f64 = 0.02;
        let near = path.bounds().map(|b| b.grow(EDGE));
        // 線に届かない辺は、初めに除く
        let edges: Vec<(Pt, Pt)> = self
            .rings
            .iter()
            .flat_map(|r| r.iter().zip(r.iter().cycle().skip(1)))
            .map(|(a, b)| (pt(a[0], a[1]), pt(b[0], b[1])))
            .filter(|(a, b)| near.is_some_and(|n| n.touches(&Rect::new(*a, *b).grow(EDGE))))
            .collect();
        let flat = |a: Pt, b: Pt| Seg { a, b, bulge: 0.0 };
        let on = |p: Pt| self.contains(p) || edges.iter().any(|e| flat(e.0, e.1).dist(p) < EDGE);
        let mut out = Vec::new();
        let mut run: Vec<Seg> = Vec::new();
        for s in path.segs().filter(|s| !s.is_empty()) {
            let mut at: Vec<f64> = edges.iter().flat_map(|e| s.meets(e.0, e.1)).collect();
            at.extend([0.0, 1.0]);
            at.iter_mut().for_each(|t| *t = t.clamp(0.0, 1.0));
            at.sort_by(f64::total_cmp);
            // 角を通ると、ほとんど同じ所で 2 回交わる
            at.dedup_by(|b, a| (*b - *a) * s.len() < 1e-6);
            // 最後の点が、すぐ手前の交点にまとめられても、端まで届かせる
            if let Some(last) = at.last_mut().filter(|t| **t > 0.0) {
                *last = 1.0;
            }
            for w in at.windows(2) {
                if on(s.at((w[0] + w[1]) / 2.0)) {
                    match run.last_mut() {
                        // 同じ線の続きは、1 本に戻す
                        Some(l) if w[0] > 0.0 => {
                            let from = l.a;
                            let quarter = l.bulge.atan() + s.slice(w[0], w[1]).bulge.atan();
                            *l = Seg {
                                a: from,
                                b: s.at(w[1]),
                                bulge: quarter.tan(),
                            };
                        }
                        _ => run.push(s.slice(w[0], w[1])),
                    }
                } else {
                    out.extend(Path::joined(&std::mem::take(&mut run)));
                }
            }
        }
        out.extend(Path::joined(&run));
        out.retain(|p| p.length() > 0.01);
        if path.closed {
            // 一周つながっていれば閉じたまま、始まりの点で切れただけなら 1 本に戻す
            let whole: f64 = out.iter().map(Path::length).sum();
            if whole >= path.length() - 1e-6 {
                return vec![path.clone()];
            }
            let first = path.v[0].p;
            let ends = |p: &Path| p.v[p.v.len() - 1].p.dist(first) < 1e-6;
            if out.len() > 1 && out[0].v[0].p.dist(first) < 1e-6 && out.last().is_some_and(ends) {
                let mut last = out.pop().expect("2 本以上ある");
                last.v.pop();
                last.v.append(&mut out[0].v);
                out[0] = last;
            }
        }
        out
    }
    /// 2 つの形の重なりの面積。
    pub fn overlap(&self, o: &Region) -> f64 {
        let s = self
            .rings
            .overlay_as::<i64>(&o.rings, OverlayRule::Intersect, FillRule::NonZero);
        Region {
            rings: s.into_iter().flatten().collect(),
        }
        .area()
    }
    pub fn union(parts: &[Region]) -> Region {
        let all: Vec<Ring> = parts.iter().flat_map(|r| r.rings.iter().cloned()).collect();
        let none: Vec<Ring> = Vec::new();
        let s = all.overlay_as::<i64>(&none, OverlayRule::Subject, FillRule::NonZero);
        Region {
            rings: s.into_iter().flatten().collect(),
        }
    }
    /// 縦 (axis 0: x = c) か横 (axis 1: y = c) の線が、材料の上を通る区間。
    pub(crate) fn spans(&self, axis: usize, c: f64) -> Vec<(f64, f64)> {
        let mut at: Vec<f64> = Vec::new();
        for r in &self.rings {
            for i in 0..r.len() {
                let (a, b) = (r[i], r[(i + 1) % r.len()]);
                if (a[axis] > c) != (b[axis] > c) {
                    let t = (c - a[axis]) / (b[axis] - a[axis]);
                    at.push(a[1 - axis] + (b[1 - axis] - a[1 - axis]) * t);
                }
            }
        }
        at.sort_by(f64::total_cmp);
        at.as_chunks::<2>()
            .0
            .iter()
            .map(|w| (w[0], w[1]))
            .filter(|w| w.1 - w.0 > 1e-6)
            .collect()
    }
}

/// つなぎ目 1 本。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joint {
    /// 型紙の左端 (横に並べる切れ目は下端) からの距離
    pub at: f64,
    pub overlap: f64,
    /// 合わせ印の位置。空なら自動
    #[serde(default)]
    pub marks: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Split {
    /// 左右に分ける位置
    pub x: Vec<Joint>,
    /// 上下に分ける位置
    pub y: Vec<Joint>,
    pub paper: (f64, f64),
    pub mark_len: f64,
    /// つなぎ目 1 か所あたりの合わせ印の数
    pub mark_count: usize,
    /// 端から合わせ印までの距離
    pub mark_inset: f64,
}

#[derive(Clone, Debug)]
pub struct Piece {
    /// 1 から始まる番号
    pub no: usize,
    pub col: usize,
    pub row: usize,
    /// 分割前と同じ座標
    pub lines: Vec<Shape>,
    pub bounds: Rect,
}

#[derive(Clone, Debug, Default)]
pub struct Pieces {
    pub list: Vec<Piece>,
    pub warnings: Vec<(String, Pt)>,
    /// つないだ後に測る場所と、正しい寸法
    pub checks: Vec<(String, f64)>,
}

/// 切れ目で区切った、片ごとの範囲 (始まりと終わり)。
fn cells(list: &[Joint], min: f64, max: f64) -> Vec<(f64, f64)> {
    let mut from = min - 1.0;
    let mut out: Vec<(f64, f64)> = Vec::new();
    for j in list {
        out.push((from, min + j.at + j.overlap / 2.0));
        from = min + j.at - j.overlap / 2.0;
    }
    out.push((from, max + 1.0));
    out
}

/// 紙に合わせた、いちばんよい分け方。
#[derive(Clone, Debug, PartialEq)]
pub struct Best {
    /// 使う紙 (向きを決めた幅、高さ)
    pub paper: (f64, f64),
    pub x: Vec<Joint>,
    pub y: Vec<Joint>,
    /// できる片の数
    pub count: usize,
    /// 穴や、くびれた所を横切る量。0 なら横切らない
    pub crossing: usize,
}

/// 片の数の上限
const MAX_PIECES: usize = 200;
/// 手で決める分け方の、区画の数の上限 (枚数を決めて等分する欄の 50×50 まで)
const MAX_CELLS: usize = 2500;
const TOO_MANY: &str = "分ける数が多すぎます。大きい紙にしてください。";

/// 1 方向の切れ目の位置と、合わせ印を付ける前の片が `limit` に収まること。
fn joints(
    region: &Region,
    axis: usize,
    (origin, len): (f64, f64),
    limit: f64,
    overlap: f64,
) -> Result<Vec<Joint>, String> {
    let list = suggest_axis(region, axis, origin, len, limit, overlap)?;
    let fits = cells(&list, 0.0, len).iter().all(|c| {
        let (from, to) = (c.0.max(0.0), c.1.min(len));
        to - from <= limit + 1e-6
    });
    if fits {
        Ok(list)
    } else {
        // 位置を 0.1 mm に丸めた分だけ、はみ出すことがある
        suggest_axis(region, axis, origin, len, limit - 0.1, overlap)
    }
}

/// `papers` の紙を縦と横の両方で試し、片がいちばん少ない分け方を選ぶ。
/// 同じ数なら、紙の面積の合計が小さいもの、穴や細い所を横切らないものの順。
/// `scale` は実測の補正の倍率。`range` より大きい紙は切り詰める。
pub fn best(
    region: &Region,
    papers: &[(f64, f64)],
    range: (f64, f64),
    scale: (f64, f64),
    overlap: f64,
) -> Result<Best, String> {
    let b = region.bounds().ok_or("分ける形がありません。")?;
    let spans = [(b.min.x, b.w()), (b.min.y, b.h())];
    // 同じ向きと大きさの計算は、1 回で済ませる
    let mut known: Vec<(usize, u64, Result<Vec<Joint>, String>)> = Vec::new();
    let mut side = |axis: usize, limit: f64| {
        let key = limit.to_bits();
        if let Some(k) = known.iter().find(|k| k.0 == axis && k.1 == key) {
            return k.2.clone();
        }
        let r = joints(region, axis, spans[axis], limit, overlap);
        known.push((axis, key, r.clone()));
        r
    };
    let mut best: Option<((usize, f64, usize), Best)> = None;
    let mut reason = None;
    let turned = papers.iter().flat_map(|p| [*p, (p.1, p.0)]);
    for paper in turned {
        let x = side(0, paper.0.min(range.0) / scale.0);
        let y = side(1, paper.1.min(range.1) / scale.1);
        let (x, y) = match (x, y) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => {
                reason.get_or_insert(e);
                continue;
            }
        };
        if (x.len() + 1) * (y.len() + 1) > MAX_PIECES * 4 {
            reason.get_or_insert(TOO_MANY.into());
            continue;
        }
        let count = count_pieces(
            region,
            &cells(&x, b.min.x, b.max.x),
            &cells(&y, b.min.y, b.max.y),
        );
        if count > MAX_PIECES {
            reason.get_or_insert(TOO_MANY.into());
            continue;
        }
        let crossing =
            crossing(region, 0, b.min.x, &x, overlap) + crossing(region, 1, b.min.y, &y, overlap);
        let key = (count, count as f64 * paper.0 * paper.1, crossing);
        let better = best.as_ref().is_none_or(|(k, _)| {
            key.0 < k.0
                || (key.0 == k.0 && (key.1 < k.1 - 1e-6 || (key.1 < k.1 + 1e-6 && key.2 < k.2)))
        });
        if better {
            let found = Best {
                paper,
                x,
                y,
                count,
                crossing,
            };
            best = Some((key, found));
        }
    }
    best.map(|b| b.1)
        .ok_or_else(|| reason.unwrap_or_else(|| "使う紙を 1 つ以上選んでください。".into()))
}

fn count_pieces(region: &Region, cols: &[(f64, f64)], rows: &[(f64, f64)]) -> usize {
    let mut count = 0;
    for r in rows {
        for c in cols {
            let clip: Vec<Ring> = vec![vec![[c.0, r.0], [c.1, r.0], [c.1, r.1], [c.0, r.1]]];
            let shapes =
                region
                    .rings
                    .overlay_as::<i64>(&clip, OverlayRule::Intersect, FillRule::NonZero);
            count += shapes
                .into_iter()
                .filter(|s| Region { rings: s.clone() }.area() >= 1.0)
                .count();
        }
    }
    count
}

/// 切れ目が、穴をまたぐ回数と、細い所を通る回数。
fn crossing(region: &Region, axis: usize, origin: f64, list: &[Joint], overlap: f64) -> usize {
    list.iter()
        .map(|j| {
            let s = region.spans(axis, origin + j.at);
            let narrow = s
                .iter()
                .filter(|w| w.1 - w.0 < overlap.max(20.0) * 1.5)
                .count();
            s.len().saturating_sub(1) * 2 + narrow
        })
        .sum()
}

/// 入力の間違いを、直し方と一緒に返す。`size` は型紙の幅と高さ。
pub fn validate(s: &Split, size: (f64, f64)) -> Result<(), String> {
    if (s.x.len() + 1).saturating_mul(s.y.len() + 1) > MAX_CELLS {
        return Err(TOO_MANY.into());
    }
    for (list, len, name, from) in [
        (&s.x, size.0, "左右に分ける", "左端"),
        (&s.y, size.1, "上下に分ける", "下端"),
    ] {
        let mut prev: Option<&Joint> = None;
        for j in list {
            if !(j.at > 0.0 && j.at < len) {
                return Err(format!(
                    "{name}位置 {:.1} mm は型紙の外です。{from}から 0 より大きく {len:.1} mm より小さい値にしてください。",
                    j.at
                ));
            }
            if !(j.overlap >= 0.0) {
                return Err(format!(
                    "重ね幅 {:.1} mm は使えません。0 以上にしてください。",
                    j.overlap
                ));
            }
            if j.at - j.overlap / 2.0 <= 0.0 || j.at + j.overlap / 2.0 >= len {
                return Err(format!(
                    "位置 {:.1} mm の重ね幅 {:.1} mm が、型紙の端からはみ出します。重ね幅を小さくするか、位置を離してください。",
                    j.at, j.overlap
                ));
            }
            if let Some(p) = prev {
                let gap = j.at - p.at;
                if gap <= 0.0 {
                    return Err(format!(
                        "{name}位置 {:.1} mm が、前の位置と同じか、順番が逆です。",
                        j.at
                    ));
                }
                if j.overlap >= gap || p.overlap >= gap || (j.overlap + p.overlap) / 2.0 >= gap {
                    return Err(format!(
                        "重ね幅が、隣の位置までの距離 {gap:.1} mm 以上です。重ね幅を小さくしてください。"
                    ));
                }
            }
            prev = Some(j);
        }
    }
    if s.mark_len < 0.5 {
        return Err("合わせ印の長さは 0.5 mm 以上にしてください。".into());
    }
    if s.mark_count < 2 && (!s.x.is_empty() || !s.y.is_empty()) {
        return Err("合わせ印は、1 つのつなぎ目に 2 か所以上にしてください。".into());
    }
    if !(s.paper.0 > 0.0 && s.paper.1 > 0.0) {
        return Err("紙の幅と高さは、0 より大きい値にしてください。".into());
    }
    Ok(())
}

/// 重なりがこれより狭いつなぎ目では、端に直角の印を付ける
const NARROW: f64 = 4.0;

/// 形を分けて、合わせ印を付ける。`scale` は実測補正の倍率、`range` は機械のカット範囲。
pub fn split(
    region: &Region,
    s: &Split,
    range: (f64, f64),
    scale: (f64, f64),
) -> Result<Pieces, String> {
    let b = region
        .bounds()
        .ok_or("分ける形がありません。外形を閉じた線にしてください。")?;
    validate(s, (b.w(), b.h()))?;
    let (cols, rows) = (cells(&s.x, b.min.x, b.max.x), cells(&s.y, b.min.y, b.max.y));
    let mut out = Pieces::default();
    // 左上から右へ番号を付ける
    for row in (0..rows.len()).rev() {
        for (col, c) in cols.iter().enumerate() {
            let r = rows[row];
            let clip: Vec<Ring> = vec![vec![[c.0, r.0], [c.1, r.0], [c.1, r.1], [c.0, r.1]]];
            let shapes =
                region
                    .rings
                    .overlay_as::<i64>(&clip, OverlayRule::Intersect, FillRule::NonZero);
            for shape in shapes {
                let part = Region { rings: shape };
                if part.area() < 1.0 {
                    continue;
                }
                let Some(bounds) = part.bounds() else {
                    continue;
                };
                let lines = part
                    .rings
                    .iter()
                    .enumerate()
                    .map(|(i, ring)| {
                        let cut = |k: usize, v: f64| {
                            ring.iter()
                                .zip(ring.iter().cycle().skip(1))
                                .any(|(a, b)| (a[k] - v).abs() < 1e-6 && (b[k] - v).abs() < 1e-6)
                        };
                        let on_joint = cut(0, c.0) || cut(0, c.1) || cut(1, r.0) || cut(1, r.1);
                        let layer = if on_joint {
                            Layer::Joint
                        } else if i == 0 {
                            Layer::Outer
                        } else {
                            Layer::Hole
                        };
                        (layer, path_of(ring), None)
                    })
                    .collect();
                out.list.push(Piece {
                    no: out.list.len() + 1,
                    col,
                    row,
                    lines,
                    bounds,
                });
            }
        }
    }
    marks(region, s, b, &cols, &rows, &mut out);
    let limit = (s.paper.0.min(range.0), s.paper.1.min(range.1));
    for p in &out.list {
        // 印は片の中に収まるので、片の大きさだけを比べる
        for (len, max, side) in [
            (p.bounds.w() * scale.0, limit.0, "幅"),
            (p.bounds.h() * scale.1, limit.1, "高さ"),
        ] {
            if len > max + 1e-6 {
                out.warnings.push((
                    format!("片 {} の{side}が {len:.1} mm で、使える {max:.1} mm を {:.1} mm 超えています。", p.no, len - max),
                    p.bounds.center(),
                ));
            }
        }
    }
    out.checks.push(("つないだ全体の幅".into(), b.w()));
    out.checks.push(("つないだ全体の高さ".into(), b.h()));
    for (list, side, edge) in [
        (&s.x, "左右のつなぎ目", "左端"),
        (&s.y, "上下のつなぎ目", "下端"),
    ] {
        for (i, j) in list.iter().enumerate() {
            out.checks.push((
                format!("{side} {}: 型紙の{edge}から重なりの中心まで", i + 1),
                j.at,
            ));
            if j.overlap > 0.0 {
                out.checks
                    .push((format!("{side} {}: 重なりの幅", i + 1), j.overlap));
            }
        }
    }
    Ok(out)
}

fn marks(
    region: &Region,
    s: &Split,
    b: Rect,
    cols: &[(f64, f64)],
    rows: &[(f64, f64)],
    out: &mut Pieces,
) {
    for axis in 0..2 {
        // axis 0 は左右に分けるつなぎ目 (縦の線)
        let (list, cross, origin, base) = if axis == 0 {
            (&s.x, rows, b.min.x, b.min.y)
        } else {
            (&s.y, cols, b.min.y, b.min.x)
        };
        let place = |across: f64, along: f64| {
            if axis == 0 {
                pt(across, along)
            } else {
                pt(along, across)
            }
        };
        for (i, j) in list.iter().enumerate() {
            let c = origin + j.at;
            let half = j.overlap / 2.0;
            for (k, cell) in cross.iter().enumerate() {
                let keep = s.mark_len / 2.0 + 1.0;
                // 重なりの両端と中心のどこでも材料がある区間
                let mut spans = vec![*cell];
                for x in [c - half + 1e-4, c, c + half - 1e-4] {
                    let here = region.spans(axis, x);
                    spans = spans
                        .iter()
                        .flat_map(|a| here.iter().map(move |b| (a.0.max(b.0), a.1.min(b.1))))
                        .filter(|w| w.1 > w.0)
                        .collect();
                }
                if spans.is_empty() {
                    continue;
                }
                let at: Vec<f64> = if j.marks.is_empty() {
                    let room: Vec<_> = spans
                        .iter()
                        .map(|w| (w.0 + keep, w.1 - keep))
                        .filter(|w| w.1 >= w.0)
                        .collect();
                    let each = s.mark_count.div_ceil(room.len().max(1));
                    room.iter()
                        .flat_map(|w| {
                            let len = w.1 - w.0;
                            // 短い区間に詰め込まない
                            let n = each.min((len / (s.mark_len + 1.0)) as usize + 1);
                            let inset = s.mark_inset.min(len * 0.25);
                            (0..n).map(move |i| {
                                if n == 1 {
                                    (w.0 + w.1) / 2.0
                                } else {
                                    w.0 + inset + (len - inset * 2.0) * i as f64 / (n - 1) as f64
                                }
                            })
                        })
                        .collect()
                } else {
                    j.marks
                        .iter()
                        .map(|m| base + m)
                        .filter(|m| {
                            let hit = spans.iter().any(|w| *m - s.mark_len / 2.0 >= w.0 && *m + s.mark_len / 2.0 <= w.1);
                            if !hit && *m >= cell.0 && *m <= cell.1 {
                                out.warnings.push((format!("合わせ印の位置 {:.1} mm は、つなぎ目の材料の上にありません。", m - base), place(c, *m)));
                            }
                            hit
                        })
                        .collect()
                };
                if at.len() < 2 {
                    out.warnings.push((
                        "つなぎ目が短く、合わせ印を 2 か所付けられません。位置を変えるか、印を短くしてください。".into(),
                        place(c, (spans[0].0 + spans[0].1) / 2.0),
                    ));
                }
                for p in &mut out.list {
                    let (side, along) = if axis == 0 {
                        (p.col, p.row)
                    } else {
                        (p.row, p.col)
                    };
                    if along != k || (side != i && side != i + 1) {
                        continue;
                    }
                    let body = Region::new(
                        p.lines
                            .iter()
                            .filter(|l| l.0 != Layer::Mark)
                            .map(|l| (&l.1, l.0 == Layer::Hole)),
                    );
                    // この片から見て、つなぎ目の側の端
                    let first = side == i;
                    let edge = if first { c + half } else { c - half };
                    for m in &at {
                        let ticks: Vec<[Pt; 2]> = if j.overlap >= NARROW {
                            // 相手の端が来る所と、重なりの中心
                            [if first { c - half } else { c + half }, c]
                                .map(|x| {
                                    [
                                        place(x, m - s.mark_len / 2.0),
                                        place(x, m + s.mark_len / 2.0),
                                    ]
                                })
                                .to_vec()
                        } else {
                            let inner = if first {
                                edge - s.mark_len
                            } else {
                                edge + s.mark_len
                            };
                            vec![[place(inner, *m), place(edge, *m)]]
                        };
                        if body.contains(ticks[0][0].lerp(ticks[0][1], 0.5)) {
                            p.lines.extend(
                                ticks
                                    .into_iter()
                                    .map(|t| (Layer::Mark, Path::poly(t, false), None)),
                            );
                        }
                    }
                }
            }
        }
    }
}

/// 使える大きさ `limit` に収まる位置を提案する。穴・細い所・曲線のきつい所を避ける。
pub fn suggest(
    region: &Region,
    limit: (f64, f64),
    overlap: f64,
) -> Result<(Vec<Joint>, Vec<Joint>), String> {
    let b = region.bounds().ok_or("分ける形がありません。")?;
    Ok((
        suggest_axis(region, 0, b.min.x, b.w(), limit.0, overlap)?,
        suggest_axis(region, 1, b.min.y, b.h(), limit.1, overlap)?,
    ))
}

fn suggest_axis(
    region: &Region,
    axis: usize,
    origin: f64,
    len: f64,
    max: f64,
    overlap: f64,
) -> Result<Vec<Joint>, String> {
    if len <= max {
        return Ok(vec![]);
    }
    if max <= overlap * 2.0 {
        return Err(format!(
            "使える大きさ {max:.1} mm に対して、重ね幅 {overlap:.1} mm が大きすぎます。"
        ));
    }
    // 位置の表は切れ目の数に比例して大きくなる。作る前に断る
    if max > 0.0 && len / max > 60.0 {
        return Err(TOO_MANY.into());
    }
    let count = 2
        + ((len - (max * 2.0 - overlap)) / (max - overlap) - 1e-9)
            .ceil()
            .max(0.0) as usize;
    let steps = (len.ceil() as usize).clamp(50, 900);
    let at = |i: usize| len * i as f64 / steps as f64;
    let ends = |i: usize| region.spans(axis, origin + at(i));
    let all: Vec<_> = (0..=steps).map(ends).collect();
    let cost = |i: usize, k: usize| -> f64 {
        let (s, near) = (&all[i], &all[i.saturating_sub(1)]);
        let mut c = 60.0 * s.len().saturating_sub(1) as f64;
        c += s
            .iter()
            .filter(|w| w.1 - w.0 < overlap.max(20.0) * 1.5)
            .count() as f64
            * 30.0;
        if s.len() == near.len() {
            // 縁が切れ目に対して斜めなほど合わせにくい
            let d = at(1);
            c += s
                .iter()
                .zip(near)
                .map(|(a, b)| ((a.0 - b.0).abs() + (a.1 - b.1).abs()) / d)
                .sum::<f64>()
                .min(6.0)
                * 5.0;
        } else {
            c += 40.0;
        }
        let even = len * k as f64 / count as f64;
        c + ((at(i) - even) / len * count as f64).powi(2) * 12.0
    };
    // 左から順に、費用の合計がいちばん小さい組を選ぶ
    let n = count - 1;
    let mut best = vec![vec![(f64::INFINITY, 0usize); steps + 1]; n + 1];
    best[0][0].0 = 0.0;
    for k in 1..=n {
        for i in 1..steps {
            let c = cost(i, k);
            for h in 0..i {
                let gap = at(i) - at(h);
                let need = gap + if k == 1 { overlap / 2.0 } else { overlap };
                if need > max || gap <= overlap * 1.5 || best[k - 1][h].0.is_infinite() {
                    continue;
                }
                let total = best[k - 1][h].0 + c;
                if total < best[k][i].0 {
                    best[k][i] = (total, h);
                }
            }
        }
    }
    let mut i = (1..steps)
        .filter(|i| len - at(*i) + overlap / 2.0 <= max && len - at(*i) > overlap)
        .min_by(|a, b| best[n][*a].0.total_cmp(&best[n][*b].0))
        .filter(|i| best[n][*i].0.is_finite())
        .ok_or("この紙の大きさと重ね幅では、分ける位置が見つかりません。")?;
    let mut out = Vec::new();
    for k in (1..=n).rev() {
        out.push(Joint {
            at: (at(i) * 10.0).round() / 10.0,
            overlap,
            marks: vec![],
        });
        i = best[k][i].1;
    }
    out.reverse();
    Ok(out)
}

/// 枚数を決めて等分する。
pub fn equal(len: f64, count: usize, overlap: f64) -> Vec<Joint> {
    (1..count.max(1))
        .map(|k| Joint {
            at: len * k as f64 / count as f64,
            overlap,
            marks: vec![],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Affine;

    /// 一度に広げた形と、面積の差で比べる
    #[test]
    fn 少しずつ広げても_一度に広げた形と同じになる() {
        let mut seed = 7u32;
        let rough: Ring = (0..600)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let a = i as f64 / 600.0 * std::f64::consts::TAU;
                let r = 60.0 + 20.0 * (a * 5.0).sin() + (seed >> 24) as f64 / 255.0 * 0.5;
                [r * a.cos(), r * a.sin()]
            })
            .collect();
        // 口の狭い C の字。広げると口がふさがり、中に穴が残る
        let c: Ring = vec![
            [0.0, 0.0],
            [50.0, 0.0],
            [50.0, 23.0],
            [40.0, 23.0],
            [40.0, 10.0],
            [10.0, 10.0],
            [10.0, 40.0],
            [40.0, 40.0],
            [40.0, 27.0],
            [50.0, 27.0],
            [50.0, 50.0],
            [0.0, 50.0],
        ];
        for r in [&rough, &c] {
            for (d, round) in [
                (5.0, true),
                (5.0, false),
                (-3.0, true),
                (-3.0, false),
                (0.3, true),
                (30.0, true),
            ] {
                let join = if round {
                    LineJoin::Round(round_step(d))
                } else {
                    LineJoin::Miter(MITER)
                };
                let want: Vec<Ring> = r
                    .outline_as::<i64>(&OutlineStyle::new(d).line_join(join))
                    .into_iter()
                    .flatten()
                    .collect();
                let got = grow(r, d, round);
                let diff = Region {
                    rings: got
                        .overlay_as::<i64>(&want, OverlayRule::Xor, FillRule::NonZero)
                        .into_iter()
                        .flatten()
                        .collect(),
                };
                let big = |l: &[Ring]| {
                    l.iter()
                        .filter(|r| {
                            Region {
                                rings: vec![r.to_vec()],
                            }
                            .area()
                            .abs()
                                > 1e-3
                        })
                        .count()
                };
                // 境目 1 mm あたりの差は、線のずれと同じ長さになる
                let edge: f64 = want
                    .iter()
                    .flat_map(|r| r.iter().zip(r.iter().cycle().skip(1)))
                    .map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]))
                    .sum();
                assert!(
                    diff.area() < 0.002 * edge,
                    "{d} {round}: ずれ {} mm",
                    diff.area() / edge
                );
                assert_eq!(big(&got), big(&want), "{d} {round}: 線の数");
            }
        }
    }
    fn conf(x: Vec<Joint>, y: Vec<Joint>) -> Split {
        Split {
            x,
            y,
            paper: (1500.0, 1200.0),
            mark_len: 5.0,
            mark_count: 2,
            mark_inset: 10.0,
        }
    }
    fn joint(at: f64, overlap: f64) -> Joint {
        Joint {
            at,
            overlap,
            marks: vec![],
        }
    }
    fn body(p: &Piece) -> Region {
        Region::new(
            p.lines
                .iter()
                .filter(|l| l.0 != Layer::Mark)
                .map(|l| (&l.1, l.0 == Layer::Hole)),
        )
    }
    fn outlines(p: &Piece) -> impl Iterator<Item = &Path> {
        p.lines.iter().filter(|l| l.0 != Layer::Mark).map(|l| &l.1)
    }
    const BIG: (f64, f64) = (1500.0, 1200.0);

    #[test]
    fn 円を外へ_5_広げると直径_60_内へ_1_縮めると_48() {
        // T6・T18。画像から取った線のように、円弧の集まりでも同じ
        let many = fit(
            &(0..720)
                .map(|i| {
                    let a = (i as f64 / 2.0).to_radians();
                    pt(25.0 * a.cos(), 25.0 * a.sin())
                })
                .collect::<Vec<_>>(),
            true,
            0.001,
        );
        for c in [Path::circle(pt(0.0, 0.0), 25.0), many] {
            for (d, want) in [(5.0, 60.0), (-1.0, 48.0)] {
                for round in [true, false] {
                    let o = offset(&c, d, round);
                    let b = o[0].bounds().unwrap();
                    assert!(
                        o.len() == 1 && (b.w() - want).abs() < 0.02 && (b.h() - want).abs() < 0.02,
                        "{b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn 角は_丸くもとがったままにもできる() {
        let sq = Path::rect(Rect::new(pt(0.0, 0.0), pt(100.0, 60.0)));
        let sharp = offset(&sq, 5.0, false);
        assert_eq!(sharp[0].v.len(), 4);
        assert!((sharp[0].area().abs() - 110.0 * 70.0).abs() < 0.1);
        let round = offset(&sq, 5.0, true);
        let want = 110.0 * 70.0 - (100.0 - 25.0 * std::f64::consts::PI);
        assert!(
            (round[0].area().abs() - want).abs() < 0.1,
            "{}",
            round[0].area()
        );
        assert!(round[0].dist(pt(-5.0, 30.0)) < 0.01);
        // 向きが逆の線でも、同じだけ外へ広がる
        assert!((offset(&sq.reversed(), 5.0, false)[0].area().abs() - 7700.0).abs() < 0.1);
    }

    #[test]
    fn 縮めて細い所が消えると_分かれるかなくなる() {
        // 2 つの四角を細い橋でつないだ形
        let p = Path::poly(
            [
                (0., 0.),
                (40., 0.),
                (40., 18.),
                (60., 18.),
                (60., 0.),
                (100., 0.),
                (100., 40.),
                (60., 40.),
                (60., 22.),
                (40., 22.),
                (40., 40.),
                (0., 40.),
            ]
            .map(|(x, y)| pt(x, y)),
            true,
        );
        assert_eq!(offset(&p, -3.0, true).len(), 2);
        assert_eq!(offset(&p, -25.0, true).len(), 0);
        assert!(offset(&Path::circle(pt(0.0, 0.0), 3.0), -4.0, true).is_empty());
    }

    #[test]
    fn 大きい型紙を_2_つに分けて並べ直すと元に戻る() {
        // T12
        let whole = Path::rect(Rect::new(pt(0.0, 0.0), pt(1800.0, 1200.0)));
        let region = Region::new([(&whole, false)]);
        let r = split(
            &region,
            &conf(vec![joint(900.0, 30.0)], vec![]),
            BIG,
            (1.0, 1.0),
        )
        .unwrap();
        assert_eq!(r.list.len(), 2);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        for p in &r.list {
            assert!((p.bounds.w() - 915.0).abs() < 1e-6 && (p.bounds.h() - 1200.0).abs() < 1e-6);
            assert!(outlines(p).all(|p| p.closed));
            assert_eq!(
                p.lines.iter().filter(|l| l.0 == Layer::Mark).count(),
                4,
                "印は 2 か所に 2 本ずつ"
            );
        }
        let joined = Region::union(&r.list.iter().map(body).collect::<Vec<_>>());
        let b = joined.bounds().unwrap();
        assert!((b.w() - 1800.0).abs() < 0.01 && (b.h() - 1200.0).abs() < 0.01);
        assert!((joined.area() - 1800.0 * 1200.0).abs() < 1.0);
        assert_eq!(r.checks[0].1, 1800.0);
    }

    #[test]
    fn 印は_両方の片の同じ場所に付く() {
        let whole = Path::rect(Rect::new(pt(50.0, 70.0), pt(450.0, 270.0)));
        let region = Region::new([(&whole, false)]);
        for w in [30.0, 0.0, 2.0] {
            let r = split(
                &region,
                &conf(vec![joint(200.0, w)], vec![]),
                BIG,
                (1.0, 1.0),
            )
            .unwrap();
            let ys = |p: &Piece| -> Vec<f64> {
                let mut y: Vec<f64> = p
                    .lines
                    .iter()
                    .filter(|l| l.0 == Layer::Mark)
                    .map(|l| l.1.bounds().unwrap().center().y)
                    .collect();
                y.sort_by(f64::total_cmp);
                y.dedup();
                y
            };
            assert_eq!(ys(&r.list[0]), ys(&r.list[1]));
            assert_eq!(ys(&r.list[0]).len(), 2);
            // 印は片の中に収まり、長さは指定どおり
            for p in &r.list {
                for (_, m, _) in p.lines.iter().filter(|l| l.0 == Layer::Mark) {
                    assert!(
                        (m.length() - 5.0).abs() < 1e-9
                            && p.bounds.grow(1e-6).contains_rect(&m.bounds().unwrap())
                    );
                }
            }
        }
        // 重なりの中心の印は、2 つの片でぴったり重なる
        let r = split(
            &region,
            &conf(vec![joint(200.0, 30.0)], vec![]),
            BIG,
            (1.0, 1.0),
        )
        .unwrap();
        for p in &r.list {
            assert!(
                p.lines
                    .iter()
                    .any(|(l, m, _)| *l == Layer::Mark && (m.v[0].p.x - 250.0).abs() < 1e-9)
            );
        }
    }

    #[test]
    fn 穴を横切って分けても_閉じた線になり_元の形に戻る() {
        // T13。縦と横の両方で、穴の真ん中を分ける
        let whole = Path::rect(Rect::new(pt(0.0, 0.0), pt(600.0, 400.0)));
        let hole = Path::circle(pt(300.0, 200.0), 80.0);
        let region = Region::new([(&whole, false), (&hole, true)]);
        let r = split(
            &region,
            &conf(vec![joint(300.0, 20.0)], vec![joint(200.0, 10.0)]),
            BIG,
            (1.0, 1.0),
        )
        .unwrap();
        assert_eq!(r.list.len(), 4);
        assert!(
            r.list
                .iter()
                .all(|p| outlines(p).all(|q| q.closed) && p.lines[0].0 == Layer::Joint)
        );
        let joined = Region::union(&r.list.iter().map(body).collect::<Vec<_>>());
        assert!(
            (joined.area() - region.area()).abs() < 1.0,
            "{} {}",
            joined.area(),
            region.area()
        );
        assert_eq!(joined.rings.len(), 2);
        let back = path_of(
            joined
                .rings
                .iter()
                .min_by(|a, b| a.len().cmp(&b.len()).reverse())
                .unwrap(),
        );
        let (c, radius) = back.as_circle(0.03).expect("穴が円に戻らない");
        assert!(c.dist(pt(300.0, 200.0)) < 0.02 && (radius - 80.0).abs() < 0.02);
    }

    #[test]
    fn 紙に収まる位置を_少ない枚数で提案する() {
        // T14 の位置の提案
        let whole = Path::rect(Rect::new(pt(0.0, 0.0), pt(400.0, 300.0)));
        let region = Region::new([(&whole, false)]);
        let (x, y) = suggest(&region, (210.0, 297.0), 10.0).unwrap();
        assert_eq!((x.len(), y.len()), (1, 1));
        let mut s = conf(x, y);
        s.paper = (210.0, 297.0);
        let r = split(&region, &s, BIG, (1.0, 1.0)).unwrap();
        assert_eq!(r.list.len(), 4);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(suggest(&region, (500.0, 500.0), 10.0).unwrap().0.is_empty());
        assert!(suggest(&region, (15.0, 500.0), 10.0).is_err());
        // ぎりぎり 3 枚になる大きさ
        let (x, _) = suggest(&region, (140.0, 500.0), 10.0).unwrap();
        assert_eq!(x.len(), 2);
    }

    #[test]
    fn 提案は穴を避ける() {
        let whole = Path::rect(Rect::new(pt(0.0, 0.0), pt(1000.0, 300.0)));
        let hole = Path::circle(pt(500.0, 150.0), 60.0);
        let region = Region::new([(&whole, false), (&hole, true)]);
        let (x, _) = suggest(&region, (800.0, 300.0), 10.0).unwrap();
        assert!((x[0].at - 500.0).abs() > 60.0, "{}", x[0].at);
    }

    #[test]
    fn 使えない値は_理由を示して断る() {
        // T15
        let size = (400.0, 300.0);
        for (x, word) in [
            (vec![joint(400.0, 10.0)], "型紙の外"),
            (vec![joint(-5.0, 10.0)], "型紙の外"),
            (vec![joint(f64::NAN, 10.0)], "型紙の外"),
            (vec![joint(200.0, -1.0)], "0 以上"),
            (vec![joint(100.0, 10.0), joint(105.0, 10.0)], "隣の位置まで"),
            (vec![joint(3.0, 10.0)], "端からはみ出"),
        ] {
            let e = validate(&conf(x, vec![]), size).unwrap_err();
            assert!(e.contains(word), "{e}");
        }
        let mut s = conf(vec![joint(200.0, 0.0)], vec![]);
        assert!(validate(&s, size).is_ok());
        s.mark_len = 0.4;
        assert!(validate(&s, size).unwrap_err().contains("0.5 mm 以上"));
    }

    #[test]
    fn 収まらない片は_番号と超えた長さを知らせる() {
        let whole = Path::rect(Rect::new(pt(0.0, 0.0), pt(1000.0, 300.0)));
        let region = Region::new([(&whole, false)]);
        let mut s = conf(vec![joint(600.0, 10.0)], vec![]);
        s.paper = (600.0, 300.0);
        let r = split(&region, &s, BIG, (1.0, 1.0)).unwrap();
        assert_eq!(r.warnings.len(), 1);
        assert!(r.warnings[0].0.contains("片 1 の幅") && r.warnings[0].0.contains("5.0 mm 超え"));
        // 実測補正で伸ばす分も含める
        s.x[0].at = 595.0;
        assert_eq!(
            split(&region, &s, BIG, (1.0, 1.0)).unwrap().warnings.len(),
            0
        );
        assert_eq!(
            split(&region, &s, BIG, (1.001, 1.0))
                .unwrap()
                .warnings
                .len(),
            1
        );
    }

    #[test]
    fn 斜めに置いた形でも_全部の片を足すと元の面積になる() {
        let p = Path::rect(Rect::new(pt(0.0, 0.0), pt(500.0, 200.0)))
            .transform(&Affine::rotate(0.4), 0.01);
        let region = Region::new([(&p, false)]);
        let b = region.bounds().unwrap();
        let s = conf(equal(b.w(), 3, 12.0), equal(b.h(), 2, 12.0));
        let r = split(&region, &s, BIG, (1.0, 1.0)).unwrap();
        let joined = Region::union(&r.list.iter().map(body).collect::<Vec<_>>());
        assert!((joined.area() - 100_000.0).abs() < 1.0);
        assert!(r.list.iter().map(|p| p.no).eq(1..=r.list.len()));
    }

    fn region(paths: &[(Path, bool)]) -> Region {
        Region::new(paths.iter().map(|p| (&p.0, p.1)))
    }

    fn box_of(w: f64, h: f64) -> (Path, bool) {
        (Path::rect(Rect::new(pt(0.0, 0.0), pt(w, h))), false)
    }

    const A4: (f64, f64) = (210.0, 297.0);
    const A3: (f64, f64) = (297.0, 420.0);
    const RANGE: (f64, f64) = (1500.0, 1200.0);

    fn choose(r: &Region, papers: &[(f64, f64)], scale: f64) -> Best {
        best(r, papers, RANGE, (scale, scale), 10.0).unwrap()
    }

    #[test]
    fn 細長い形は_a3_を選び_片が最少になる() {
        let r = region(&[box_of(200.0, 500.0)]);
        let b = choose(&r, &[A4, A3], 1.0);
        assert_eq!((b.count, b.paper.0.min(b.paper.1)), (2, 210.0), "{b:?}");
        let only = choose(&r, &[A3], 1.0);
        assert_eq!(only.count, 2);
    }

    #[test]
    fn 縦と横で枚数が変わる形は_少ないほうを選ぶ() {
        // 横に置いた A4 なら 2 枚、縦だと 3 枚
        let r = region(&[box_of(580.0, 200.0)]);
        let b = choose(&r, &[A4], 1.0);
        assert_eq!((b.count, b.paper), (2, (297.0, 210.0)), "{b:?}");
    }

    #[test]
    fn 枚数が同じなら_穴を避ける() {
        let hole = (Path::circle(pt(200.0, 100.0), 30.0), true);
        let r = region(&[box_of(400.0, 200.0), hole]);
        let b = choose(&r, &[A4], 1.0);
        assert_eq!((b.count, b.crossing), (2, 0), "{b:?}");
        assert!((b.x[0].at - 200.0).abs() > 30.0, "{b:?}");
    }

    #[test]
    fn 補正の倍率を掛けても_片は紙に収まる() {
        let r = region(&[box_of(880.0, 610.0)]);
        for scale in [1.0, 1.005] {
            let b = choose(&r, &[A4, A3], scale);
            let split = Split {
                x: b.x.clone(),
                y: b.y.clone(),
                paper: b.paper,
                mark_len: 5.0,
                mark_count: 2,
                mark_inset: 20.0,
            };
            let pieces = split_of(&r, &split, scale);
            assert_eq!(pieces.list.len(), b.count);
            for p in &pieces.list {
                assert!(p.bounds.w() * scale <= b.paper.0 + 1e-6, "{b:?}");
                assert!(p.bounds.h() * scale <= b.paper.1 + 1e-6, "{b:?}");
            }
            for j in b.x.iter().chain(&b.y) {
                assert_eq!(j.overlap, 10.0);
            }
        }
    }

    fn split_of(r: &Region, s: &Split, scale: f64) -> Pieces {
        split(r, s, RANGE, (scale, scale)).unwrap()
    }

    #[test]
    fn 一枚に収まる形と_紙が小さすぎる理由() {
        let r = region(&[box_of(100.0, 250.0)]);
        let b = choose(&r, &[A4, A3], 1.0);
        assert!(b.count == 1 && b.x.is_empty() && b.y.is_empty());
        assert_eq!(b.paper, A4);
        let e = best(&r, &[(20.0, 20.0)], RANGE, (1.0, 1.0), 10.0).unwrap_err();
        assert!(e.contains("重ね幅"), "{e}");
        assert!(best(&r, &[], RANGE, (1.0, 1.0), 10.0).is_err());
    }

    /// 時間を測る。release で --ignored --nocapture
    #[test]
    #[ignore]
    fn 最適な並びの時間() {
        let outline: Vec<Pt> = (0..2000)
            .map(|i| {
                let a = i as f64 / 2000.0 * std::f64::consts::TAU;
                let k = 1.0 + 0.1 * (a * 9.0).sin();
                pt(700.0 * k * a.cos(), 500.0 * k * a.sin())
            })
            .collect();
        let r = region(&[
            (Path::poly(outline, true), false),
            (Path::circle(pt(0.0, 0.0), 120.0), true),
        ]);
        let papers: Vec<(f64, f64)> = (0..10)
            .map(|i| (210.0 + 30.0 * i as f64, 297.0 + 40.0 * i as f64))
            .collect();
        let start = std::time::Instant::now();
        let b = choose(&r, &papers, 1.005);
        println!("{:?} {} 枚 {:?}", start.elapsed(), b.count, b.paper);
    }

    #[test]
    fn 穴の中の外形は_分けた片にも残る() {
        let r = |a: f64, b: f64| Path::rect(Rect::new(pt(a, a), pt(b, b)));
        // 枠の穴の中に島があり、島の中にも穴と島がある
        let paths = [
            (r(0.0, 500.0), false),
            (r(100.0, 400.0), true),
            (r(150.0, 350.0), false),
            (r(200.0, 300.0), true),
            (r(230.0, 270.0), false),
        ];
        let region = Region::new(paths.iter().map(|p| (&p.0, p.1)));
        let want = 250000.0 - 90000.0 + 40000.0 - 10000.0 + 1600.0;
        assert!((region.area() - want).abs() < 1.0, "{}", region.area());
    }

    #[test]
    fn 回転と反転と補正_1_005_と重ね幅_0_の最適な分け方は_紙に収まり欠けない() {
        let outer = Path::rect(Rect::new(pt(0.0, 0.0), pt(297.0, 200.0)));
        let hole = Path::circle(pt(90.0, 80.0), 30.0);
        let range = (1500.0, 1200.0);
        let scale = (1.005, 1.005);
        for (rot, flip) in [(0.0f64, false), (20.0, true), (90.0, false)] {
            let m = Affine::scale(if flip { -1.0 } else { 1.0 }, 1.0)
                .then(&Affine::scale(1.0, 0.7))
                .then(&Affine::rotate(rot.to_radians()));
            let lines = [outer.transform(&m, 0.01), hole.transform(&m, 0.01)];
            let region = Region::new([(&lines[0], false), (&lines[1], true)]);
            let best = best(&region, &[(297.0, 210.0)], range, scale, 0.0).unwrap();
            let s = Split {
                x: best.x,
                y: best.y,
                paper: best.paper,
                mark_len: 5.0,
                mark_count: 2,
                mark_inset: 10.0,
            };
            let pieces = split(&region, &s, range, scale).unwrap();
            assert_eq!(pieces.list.len(), best.count);
            let mut area = 0.0;
            for p in &pieces.list {
                assert!(
                    p.bounds.w() * scale.0 <= s.paper.0 + 1e-6,
                    "{rot} {:?}",
                    p.bounds
                );
                assert!(
                    p.bounds.h() * scale.1 <= s.paper.1 + 1e-6,
                    "{rot} {:?}",
                    p.bounds
                );
                area += Region::new(
                    p.lines
                        .iter()
                        .filter(|l| l.0 != Layer::Mark)
                        .enumerate()
                        .map(|(i, l)| (&l.1, i > 0 && region_hole(&p.lines[0].1, &l.1))),
                )
                .area();
            }
            assert!(
                (area - region.area()).abs() < 1.0,
                "{rot}: {area} {}",
                region.area()
            );
        }
    }
    /// 片の外形の内側にある線は穴
    fn region_hole(outer: &Path, line: &Path) -> bool {
        line.area().abs() < outer.area().abs() && outer.contains(line.v[0].p.lerp(line.v[1].p, 0.5))
    }

    #[test]
    fn 多すぎる分け方は_計算する前に断る() {
        let r = region(&[box_of(100_000.0, 100_000.0)]);
        // 提案は、位置の表を作る前に断る
        assert!(suggest(&r, (20.0, 20.0), 5.0).is_err());
        let small = region(&[box_of(400.0, 400.0)]);
        let many = conf(equal(400.0, 200, 0.0), equal(400.0, 200, 0.0));
        assert!(validate(&many, (400.0, 400.0)).is_err());
        assert!(split(&small, &many, (600.0, 400.0), (1.0, 1.0)).is_err());
    }
}
