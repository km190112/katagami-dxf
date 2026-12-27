//! 点の並びを、少ない直線と円弧に置き換える。滑らかにする・形を整える・短い線をなくす処理もここ。

use crate::geom::{Path, Pt, Seg, Vertex, pt};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// 点の並びを直線と円弧で近似する。どの点からもずれは `tol` 以下。
pub fn fit(points: &[Pt], closed: bool, tol: f64) -> Path {
    fit_with(points, closed, tol, true)
}

fn dedup(points: &[Pt], closed: bool) -> Vec<Pt> {
    let mut p: Vec<Pt> = Vec::with_capacity(points.len());
    for &q in points {
        if p.last().is_none_or(|l| l.dist(q) > 1e-9) {
            p.push(q);
        }
    }
    while closed && p.len() > 1 && p[0].dist(p[p.len() - 1]) <= 1e-9 {
        p.pop();
    }
    p
}

fn fit_with(points: &[Pt], closed: bool, tol: f64, arcs: bool) -> Path {
    let mut p = dedup(points, closed);
    if p.len() < 3 {
        return Path::poly(p, closed);
    }
    if closed {
        // いちばん鋭い角から始めると、角が線の途中に埋もれない
        let start = sharpest(&p, tol * 4.0);
        p.rotate_left(start);
        p.push(p[0]);
    }
    let last = p.len() - 1;
    let mut cuts = vec![0];
    let mut i = 0;
    while i < last {
        // 倍々に伸ばして、通る範囲を見つけてから二分探索する
        let ok = |j: usize| one_piece(&p[i..=j], tol, arcs).is_some();
        let mut good = i + 1;
        let mut step = 2;
        let mut hi = last + 1;
        while i + step <= last {
            if !ok(i + step) {
                hi = i + step;
                break;
            }
            good = i + step;
            step *= 2;
        }
        while hi - good > 1 {
            let mid = (good + hi) / 2;
            if ok(mid) { good = mid } else { hi = mid }
        }
        cuts.push(good);
        i = good;
    }
    settle(&p, &mut cuts, tol, arcs);
    let mut out: Vec<Vertex> = cuts
        .windows(2)
        .map(|w| Vertex {
            p: p[w[0]],
            bulge: piece(&p[w[0]..=w[1]], tol, arcs).0,
        })
        .collect();
    if closed {
        if out.len() == 1 {
            // 1 本では閉じた形にならない
            let mid = p[last / 2];
            out = vec![
                Vertex {
                    p: p[0],
                    bulge: 0.0,
                },
                Vertex { p: mid, bulge: 0.0 },
            ];
        }
    } else {
        out.push(Vertex {
            p: p[last],
            bulge: 0.0,
        });
    }
    Path { v: out, closed }
}

/// 区切りの位置を前後に動かし、両側のずれの大きいほうを小さくする。角の少し先で切れた区切りが角へ戻る。
fn settle(p: &[Pt], cuts: &mut [usize], tol: f64, arcs: bool) {
    let worst = |a: usize, k: usize, b: usize| {
        let (x, y) = (piece(&p[a..=k], tol, arcs).1, piece(&p[k..=b], tol, arcs).1);
        (x.max(y), x + y)
    };
    for _ in 0..3 {
        let mut changed = false;
        for i in 1..cuts.len().saturating_sub(1) {
            let (a, b) = (cuts[i - 1], cuts[i + 1]);
            let mut best = worst(a, cuts[i], b);
            let mut step = ((b - a) / 8).clamp(1, 64);
            while best.0 > tol * 0.02 {
                let k = cuts[i];
                let next = [k.saturating_sub(step), k + step]
                    .into_iter()
                    .filter(|k| *k > a && *k < b)
                    .map(|k| (worst(a, k, b), k))
                    .min_by(|x, y| x.0.0.total_cmp(&y.0.0).then(x.0.1.total_cmp(&y.0.1)));
                match next {
                    Some((w, k)) if w.0 < best.0 * 0.999 => {
                        (best, cuts[i], changed) = (w, k, true);
                    }
                    _ if step == 1 => break,
                    _ => step /= 2,
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// 点の並びにいちばん合う直線か円弧の、曲がりとずれ。差が小さければ直線を選ぶ。
fn piece(p: &[Pt], tol: f64, arcs: bool) -> (f64, f64) {
    let line = Seg {
        a: p[0],
        b: p[p.len() - 1],
        bulge: 0.0,
    };
    let d = p.iter().map(|q| line.dist(*q)).fold(0.0, f64::max);
    if d <= tol * 0.5 || !arcs {
        return (0.0, d);
    }
    match arc_through(p) {
        Some((bulge, e)) if e < d * 0.8 || d > tol => (bulge, e),
        _ => (0.0, d),
    }
}

/// 前後 `reach` の長さだけ離れた点との角度で、いちばん鋭い点を選ぶ。
fn sharpest(p: &[Pt], reach: f64) -> usize {
    let n = p.len();
    let far = |i: usize, dir: usize| {
        let (mut k, mut l) = (i, 0.0);
        for _ in 0..n.min(60) {
            let next = (k + dir) % n;
            l += p[k].dist(p[next]);
            k = next;
            if l >= reach {
                break;
            }
        }
        p[k]
    };
    let mut best = (f64::INFINITY, 0);
    for (i, q) in p.iter().enumerate() {
        let (a, b) = (far(i, 1) - *q, far(i, n - 1) - *q);
        let turn = a.unit().dot(b.unit()).clamp(-1.0, 1.0).acos();
        if turn < best.0 - 1e-6 {
            best = (turn, i);
        }
    }
    best.1
}

/// 点の並びが 1 本の直線か円弧で表せるなら、その曲がりを返す。
fn one_piece(p: &[Pt], tol: f64, arcs: bool) -> Option<f64> {
    let (a, b) = (p[0], p[p.len() - 1]);
    let inner = &p[1..p.len() - 1];
    if a.dist(b) < 1e-9 {
        return None;
    }
    let line = Seg { a, b, bulge: 0.0 };
    if inner.iter().all(|q| line.dist(*q) <= tol) {
        return Some(0.0);
    }
    if !arcs || inner.len() < 2 {
        return None;
    }
    arc_through(p).filter(|(_, d)| *d <= tol).map(|(b, _)| b)
}

/// 両端を通り、途中の点にいちばん近い円弧の、曲がりとずれ。
fn arc_through(p: &[Pt]) -> Option<(f64, f64)> {
    let (a, b) = (p[0], p[p.len() - 1]);
    if p.len() < 4 || a.dist(b) < 1e-9 {
        return None;
    }
    let inner = &p[1..p.len() - 1];
    // 途中の点から見た両端の角度で、曲がりが 1 つ決まる (円周角)。弦から遠い点ほど確か
    let u = (b - a).unit();
    let (mut sum, mut weight) = (0.0, 0.0);
    for q in inner {
        let v = u.cross(*q - a);
        let (x, y) = (a - *q, b - *q);
        let phi = x.cross(y).atan2(x.dot(y));
        // 弦の右側 (v < 0) を通るとき、曲がりは正
        let k = ((PI - phi.abs()) / 2.0).tan() * if v < 0.0 { 1.0 } else { -1.0 };
        if k.is_finite() {
            sum += k * v * v;
            weight += v * v;
        }
    }
    let bulge = sum / weight;
    if !bulge.is_finite() || bulge.abs() > 1.0 {
        return None;
    }
    let s = Seg { a, b, bulge };
    let arc = s.arc()?;
    let at = inner
        .iter()
        .map(|q| (q.dist(arc.c) - arc.r).abs().max(s.dist(*q)));
    // 点と点の間も円弧から離れていないこと (粗い折れ線を円弧と取り違えない)
    let between = p
        .windows(2)
        .map(|w| (w[0].lerp(w[1], 0.5).dist(arc.c) - arc.r).abs());
    Some((bulge, at.chain(between).fold(0.0, f64::max)))
}

/// `a` の線を細かくたどったときの、`b` からのずれの最大。
pub fn deviation(a: &Path, b: &Path) -> f64 {
    let step = (a.length() / 1500.0).max(1e-6);
    let segs: Vec<Seg> = b.segs().collect();
    let n = segs.len();
    let (mut worst, mut near) = (0.0, 0);
    for p in resample(a, step) {
        // 隣の点に近かった線の近くを先に見る。今の最大より近ければ、答えは変わらないので次へ進む
        let around = (0..n.min(9)).map(|i| (near + n + i - n.min(9) / 2) % n);
        let by_dist = |x: &(f64, usize), y: &(f64, usize)| x.0.total_cmp(&y.0);
        let hit = around.map(|i| (segs[i].dist(p), i)).min_by(by_dist);
        let Some((mut d, i)) = hit else {
            return f64::INFINITY;
        };
        near = i;
        if d > worst {
            (d, near) = (0..n)
                .map(|i| (segs[i].dist(p), i))
                .min_by(by_dist)
                .unwrap_or((d, near));
        }
        worst = f64::max(worst, d);
    }
    worst
}

/// ほぼ等しい間隔の点にする。角の点は必ず含む。
pub fn resample(path: &Path, step: f64) -> Vec<Pt> {
    let mut out = Vec::new();
    for s in path.segs() {
        let n = (s.len() / step).ceil().clamp(1.0, 100_000.0) as usize;
        out.extend((0..n).map(|i| s.at(i as f64 / n as f64)));
    }
    if !path.closed {
        out.extend(path.v.last().map(|v| v.p));
    }
    out
}

/// 滑らかにした結果と、元の線から動いた最大の幅。
#[derive(Clone, Debug)]
pub struct Tidied {
    pub path: Path,
    pub moved: f64,
}

/// 細かいがたつきをならす。元の線からのずれは `tol` 以下。はっきりした角は残す。
pub fn smooth(path: &Path, tol: f64) -> Tidied {
    let same = Tidied {
        path: path.clone(),
        moved: 0.0,
    };
    let length = path.length();
    if tol <= 0.0 || length <= 0.0 || path.v.len() < 3 {
        return same;
    }
    let step = (tol * 0.5).max(length / 20_000.0);
    let src = resample(path, step);
    let n = src.len();
    if n < 8 {
        return same;
    }
    let reach = ((tol * 6.0 / step) as usize).clamp(2, n / 4);
    let keep: Vec<bool> = corners(&src, path.closed, reach);
    let mut cur = src.clone();
    for _ in 0..(reach * reach * 2).min(400) {
        let prev = cur.clone();
        for i in 0..n {
            if keep[i] || (!path.closed && (i == 0 || i == n - 1)) {
                continue;
            }
            let (a, b) = (prev[(i + n - 1) % n], prev[(i + 1) % n]);
            let m = prev[i] * 0.5 + (a + b) * 0.25;
            // 元の位置から離れすぎない
            let d = m - src[i];
            let k = (tol * 0.5 / d.len().max(1e-300)).min(1.0);
            cur[i] = src[i] + d * k;
        }
    }
    let out = fit(&cur, path.closed, tol * 0.35);
    let moved = deviation(path, &out).max(deviation(&out, path));
    if moved > tol || out.v.len() < 2 {
        return same;
    }
    Tidied { path: out, moved }
}

/// 前後 `reach` 点で見て 40 度以上曲がり、その近くでいちばん鋭い点。
fn corners(p: &[Pt], closed: bool, reach: usize) -> Vec<bool> {
    let n = p.len();
    let turn: Vec<f64> = (0..n)
        .map(|i| {
            if !closed && (i < reach || i + reach >= n) {
                return 0.0;
            }
            let (a, b) = (p[(i + n - reach) % n], p[(i + reach) % n]);
            let (u, v) = (p[i] - a, b - p[i]);
            u.cross(v).atan2(u.dot(v)).abs()
        })
        .collect();
    (0..n)
        .map(|i| {
            turn[i] > 40f64.to_radians()
                && (1..=reach)
                    .all(|k| turn[i] >= turn[(i + k) % n] && turn[i] > turn[(i + n - k) % n])
        })
        .collect()
}

/// 最小二乗の円。
fn circle_of(p: &[Pt]) -> Option<(Pt, f64)> {
    let n = p.len() as f64;
    let m = p.iter().fold(pt(0.0, 0.0), |a, b| a + *b) * (1.0 / n);
    let (mut suu, mut suv, mut svv, mut su3, mut sv3) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for q in p {
        let d = *q - m;
        let l = d.dot(d);
        suu += d.x * d.x;
        suv += d.x * d.y;
        svv += d.y * d.y;
        su3 += d.x * l;
        sv3 += d.y * l;
    }
    let det = suu * svv - suv * suv;
    if det.abs() < 1e-12 {
        return None;
    }
    let c = pt(
        (su3 * svv - sv3 * suv) / (2.0 * det),
        (sv3 * suu - su3 * suv) / (2.0 * det),
    );
    let r = (c.dot(c) + (suu + svv) / n).sqrt();
    Some((c + m, r))
}

struct Line {
    c: Pt,
    dir: f64,
    len: f64,
}

fn line_of(p: &[Pt]) -> Line {
    let c = p.iter().fold(pt(0.0, 0.0), |a, b| a + *b) * (1.0 / p.len() as f64);
    let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
    for q in p {
        let d = *q - c;
        xx += d.x * d.x;
        xy += d.x * d.y;
        yy += d.y * d.y;
    }
    let along = p[p.len() - 1] - p[0];
    let mut dir = 0.5 * (2.0 * xy).atan2(xx - yy);
    if pt(dir.cos(), dir.sin()).dot(along) < 0.0 {
        dir += PI;
    }
    Line {
        c,
        dir,
        len: along.len(),
    }
}

fn cross_point(a: &Line, b: &Line) -> Option<Pt> {
    let (u, v) = (pt(a.dir.cos(), a.dir.sin()), pt(b.dir.cos(), b.dir.sin()));
    let k = u.cross(v);
    (k.abs() > 0.05).then(|| a.c + u * ((b.c - a.c).cross(v) / k))
}

/// `min` より長く、ほぼまっすぐな辺について、もとの点 `src` に合う直線を引き直す。
fn lines_of(rough: &Path, src: &[Pt], min: f64, sagitta: f64) -> Vec<Option<Line>> {
    let (n, m) = (rough.v.len(), src.len());
    let near = |p: Pt| {
        (0..m)
            .min_by(|a, b| src[*a].dist(p).total_cmp(&src[*b].dist(p)))
            .unwrap_or(0)
    };
    let at: Vec<usize> = rough.v.iter().map(|v| near(v.p)).collect();
    rough
        .segs()
        .enumerate()
        .map(|(i, s)| {
            let chord = s.a.dist(s.b);
            if chord <= min || s.bulge.abs() * chord / 2.0 > sagitta {
                return None;
            }
            let count = (at[(i + 1) % n] + m - at[i]) % m;
            // 角の近くの点は使わない
            let cut = (count / 20).max(2);
            if count < cut * 2 + 2 {
                return None;
            }
            let p: Vec<Pt> = (cut..=count - cut).map(|k| src[(at[i] + k) % m]).collect();
            Some(line_of(&p))
        })
        .collect()
}

/// 直線どうしの角は、その交点に置き直す。
fn rebuild(rough: &Path, lines: &[Option<Line>]) -> Path {
    let n = rough.v.len();
    let v = (0..n)
        .map(|i| {
            let (before, after) = (&lines[(i + n - 1) % n], &lines[i]);
            let old = rough.v[i].p;
            let foot = |l: &Line| {
                let u = pt(l.dir.cos(), l.dir.sin());
                l.c + u * (old - l.c).dot(u)
            };
            let p = match (before, after) {
                (Some(a), Some(b)) => cross_point(a, b).unwrap_or(old),
                (Some(l), None) | (None, Some(l)) => foot(l),
                (None, None) => old,
            };
            let bulge = if after.is_some() {
                0.0
            } else {
                rough.v[i].bulge
            };
            Vertex { p, bulge }
        })
        .collect();
    Path { v, closed: true }
}

/// 画像からたどった閉じた点の並びを線にする。欠けた角は、両側の辺を延ばして元の角に戻す。
pub fn fit_traced(points: &[Pt], tol: f64) -> Path {
    let src = dedup(points, true);
    let rough = fit_with(&src, true, tol, true);
    if rough.v.len() < 2 {
        return rough;
    }
    let sharp = rebuild(&rough, &lines_of(&rough, &src, tol * 20.0, tol * 0.5));
    // 交点が遠くへ飛んだ所は、元の頂点のままにする
    let far = |i: usize| sharp.v[i].p.dist(rough.v[i].p) > tol * 4.0;
    if (0..rough.v.len()).any(far) || src.iter().any(|p| sharp.dist(*p) > tol * 2.5) {
        return rough;
    }
    sharp
}

/// ほぼまっすぐな辺を直線に、ほぼ直角の角を直角に、ほぼ丸い線を円にする。動く幅は `tol` 以下。
pub fn regularize(path: &Path, tol: f64) -> Tidied {
    let same = Tidied {
        path: path.clone(),
        moved: 0.0,
    };
    let length = path.length();
    if tol <= 0.0 || length <= 0.0 || !path.closed {
        return same;
    }
    let src = resample(path, (tol * 0.5).max(length / 6000.0));
    if let Some((c, r)) = circle_of(&src)
        && r < length
        && src.iter().all(|p| (p.dist(c) - r).abs() <= tol)
    {
        let path = Path::circle(c, r);
        let moved = src.iter().map(|p| path.dist(*p)).fold(0.0, f64::max);
        return Tidied { path, moved };
    }
    // 角を残して、辺ごとに分ける
    let rough = fit_with(&src, true, tol, true);
    let lines = lines_of(&rough, &src, tol * 8.0, tol);
    let build = |lines: &[Option<Line>]| rebuild(&rough, lines);
    let fits = |p: &Path| {
        let moved = src
            .iter()
            .map(|q| p.dist(*q))
            .chain(p.v.iter().map(|v| path.dist(v.p)))
            .fold(0.0, f64::max);
        (moved <= tol).then_some(moved)
    };
    let mut best = same;
    let plain = build(&lines);
    if let Some(moved) = fits(&plain) {
        best = Tidied { path: plain, moved };
    }
    // いちばん長い辺の向きを基準に、直角にそろえられる辺をそろえる
    let Some(base) = lines
        .iter()
        .flatten()
        .max_by(|a, b| a.len.total_cmp(&b.len))
        .map(|l| l.dir)
    else {
        return best;
    };
    let off = |d: f64| {
        let q = (d - base) / FRAC_PI_2;
        (q - q.round()) * FRAC_PI_2
    };
    let snaps: Vec<bool> = lines
        .iter()
        .map(|l| {
            l.as_ref()
                .is_some_and(|l| off(l.dir).abs() < 0.09 && l.len / 2.0 * off(l.dir).abs() <= tol)
        })
        .collect();
    // 基準そのものも、そろえる辺の平均に合わせる
    let (mut num, mut den) = (0.0, 0.0);
    for (l, s) in lines.iter().zip(&snaps) {
        if let (Some(l), true) = (l, s) {
            num += off(l.dir) * l.len;
            den += l.len;
        }
    }
    let shift = if den > 0.0 { num / den } else { 0.0 };
    let turned: Vec<f64> = lines
        .iter()
        .map(|l| l.as_ref().map_or(0.0, |l| off(l.dir)))
        .collect();
    let mut square: Vec<Option<Line>> = Vec::new();
    for ((l, s), t) in lines.into_iter().zip(&snaps).zip(&turned) {
        square.push(l.map(|l| Line {
            dir: if *s {
                (l.dir - t + shift).rem_euclid(TAU)
            } else {
                l.dir
            },
            ..l
        }));
    }
    let square = build(&square);
    if let Some(moved) = fits(&square) {
        best = Tidied {
            path: square,
            moved,
        };
    }
    best
}

/// 短い線のなくし方。ずれ、消す点、手前の線の曲がり、残る点の新しい場所と曲がり
type Joined = (f64, usize, f64, Option<(Pt, f64)>);

/// `min` より短い線を隣とまとめる。ずれが `limit` を超える所は残す。戻り値は (線, 残った本数, 最大のずれ)。
pub fn drop_short(path: &Path, min: f64, limit: f64) -> (Path, usize, f64) {
    let mut v = path.v.clone();
    let n = v.len();
    let floor = if path.closed { 3 } else { 3.min(n) };
    if n < 3 {
        let left = path.segs().filter(|s| s.len() < min).count();
        return (path.clone(), left, 0.0);
    }
    // 点を消しても番号が変わらないように、前後の番号でつなぐ
    let mut next: Vec<usize> = (0..n).map(|i| (i + 1) % n).collect();
    let mut prev: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut alive = vec![true; n];
    // 線が変わるたびに増やし、待ち行列に残った古い記録を見分ける
    let mut age = vec![0u32; n];
    let mut count = n;
    let mut moved: f64 = 0.0;
    let last = n - 1;
    let is_line = |i: usize| path.closed || i != last;
    let mut queue = BinaryHeap::new();
    // 短い順に取り出す。長さは正の数なので、ビットの並びの順が大きさの順になる
    let push = |queue: &mut BinaryHeap<_>, s: Seg, i: usize, age: u32| {
        if s.len() < min {
            queue.push(Reverse((s.len().to_bits(), i, age)));
        }
    };
    for (i, s) in path.segs().enumerate() {
        push(&mut queue, s, i, 0);
    }
    while let Some(Reverse((_, i, old))) = queue.pop() {
        if !alive[i] || age[i] != old {
            continue;
        }
        if count <= floor.max(2) {
            break;
        }
        let seg = |i: usize| Seg {
            a: v[i].p,
            b: v[next[i]].p,
            bulge: v[i].bulge,
        };
        let mut best: Option<Joined> = None;
        // 短い線のどちらかの端を消して、隣の線につなぐ
        for k in [i, next[i]] {
            if !path.closed && (k == 0 || k == last) {
                continue;
            }
            let (a, b) = (prev[k], next[k]);
            let mut pts = Vec::with_capacity(17);
            for s in [seg(a), seg(k)] {
                pts.extend((0..8).map(|t| s.at(t as f64 / 8.0)));
            }
            pts.push(v[b].p);
            for bulge in [Some(0.0), join_bulge(&pts)].into_iter().flatten() {
                let s = Seg {
                    a: v[a].p,
                    b: v[b].p,
                    bulge,
                };
                let d = pts.iter().map(|p| s.dist(*p)).fold(0.0, f64::max);
                if best.is_none_or(|x| d < x.0) {
                    best = Some((d, k, bulge, None));
                }
            }
        }
        // 短い線を 1 点に縮め、両隣をそこまで伸ばす。滑らかな曲線の途中では、こちらのほうがずれない
        if path.closed || (i != 0 && next[i] != last) {
            let (before, short, after) = (seg(prev[i]), seg(i), seg(next[i]));
            let pts: Vec<Pt> = [before, short, after]
                .iter()
                .flat_map(|s| (0..=8).map(|t| s.at(t as f64 / 8.0)))
                .collect();
            let (u, w) = (before.b - before.a, after.b - after.a);
            let cross = u.cross(w);
            let corner = (before.bulge == 0.0 && after.bulge == 0.0 && cross.abs() > 1e-9)
                .then(|| before.a + u * ((after.a - before.a).cross(w) / cross));
            // はっきりした角を真ん中へ縮めると、辺が内側へ傾いて寸法が変わる
            let sharp = corner.is_some() && cross.abs() > 0.3 * u.len() * w.len();
            let middle = (!sharp).then(|| short.at(0.5));
            for m in [middle, corner].into_iter().flatten() {
                let bend = |s: Seg, a: Pt, b: Pt| {
                    if s.bulge == 0.0 {
                        Some(0.0)
                    } else {
                        join_bulge(&[a, s.at(0.5), b])
                    }
                };
                let (Some(p), Some(q)) = (bend(before, before.a, m), bend(after, m, after.b))
                else {
                    continue;
                };
                let x = Seg {
                    a: before.a,
                    b: m,
                    bulge: p,
                };
                let y = Seg {
                    a: m,
                    b: after.b,
                    bulge: q,
                };
                let d = pts
                    .iter()
                    .map(|p| x.dist(*p).min(y.dist(*p)))
                    .fold(0.0, f64::max);
                if best.is_none_or(|o| d < o.0) {
                    best = Some((d, i, p, Some((m, q))));
                }
            }
        }
        let Some((d, k, bulge, merged)) = best.filter(|b| b.0 <= limit) else {
            continue;
        };
        moved = moved.max(d);
        let (a, b) = (prev[k], next[k]);
        v[a].bulge = bulge;
        if let Some((p, q)) = merged {
            v[b] = Vertex { p, bulge: q };
        }
        alive[k] = false;
        (next[a], prev[b]) = (b, a);
        count -= 1;
        // 変わった線と、その隣をもう一度調べる
        for j in [prev[a], a, b, next[b]] {
            if is_line(j) {
                age[j] += 1;
                push(
                    &mut queue,
                    Seg {
                        a: v[j].p,
                        b: v[next[j]].p,
                        bulge: v[j].bulge,
                    },
                    j,
                    age[j],
                );
            }
        }
    }
    let out = Path {
        v: (0..n).filter(|i| alive[*i]).map(|i| v[i]).collect(),
        closed: path.closed,
    };
    let left = out.segs().filter(|s| s.len() < min).count();
    (out, left, moved)
}

fn join_bulge(p: &[Pt]) -> Option<f64> {
    let (a, b, m) = (p[0], p[p.len() - 1], p[p.len() / 2]);
    let d = b - a;
    if d.len() < 1e-9 {
        return None;
    }
    let (x, y) = (a - m, b - m);
    let phi = x.cross(y).atan2(x.dot(y));
    let k = ((PI - phi.abs()) / 2.0).tan() * if d.cross(m - a) < 0.0 { 1.0 } else { -1.0 };
    (k.is_finite() && k.abs() <= 1.0).then_some(k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Rect;

    #[test]
    fn ずれの比較は_全部の線と比べたときと同じ答えになる() {
        let wave = |k: f64, n: usize| {
            Path::poly(
                ring(n, |a| {
                    pt(a.cos(), a.sin()) * (50.0 + k * (a * 7.0).sin() + 0.3 * (a * 90.0).cos())
                }),
                true,
            )
        };
        for (a, b) in [
            (wave(4.0, 900), wave(4.3, 700)),
            (wave(9.0, 900), wave(-9.0, 40)),
        ] {
            let step = a.length() / 1500.0;
            let want = resample(&a, step)
                .iter()
                .map(|p| b.dist(*p))
                .fold(0.0, f64::max);
            assert!((deviation(&a, &b) - want).abs() < 1e-12);
        }
    }

    fn ring(n: usize, f: impl Fn(f64) -> Pt) -> Vec<Pt> {
        (0..n).map(|i| f(i as f64 / n as f64)).collect()
    }

    #[test]
    fn 細かい点の円は_少ない円弧になり_半径が合う() {
        let p = ring(2000, |t| pt(25.0 * (t * TAU).cos(), 25.0 * (t * TAU).sin()));
        let f = fit(&p, true, 0.01);
        assert!(f.v.len() <= 5, "{} 個", f.v.len());
        let (c, r) = f.as_circle(0.02).expect("円にならない");
        assert!(c.len() < 0.01 && (r - 25.0).abs() < 0.01);
    }

    #[test]
    fn 近似のずれは決めた値以下で_曲線は折れ線にならない() {
        // 滑らかな曲線 (だ円に波を足した形)
        let g = |t: f64| {
            let a = t * TAU;
            pt(
                (300.0 + 20.0 * (3.0 * a).cos()) * a.cos(),
                (200.0 + 15.0 * (5.0 * a).sin()) * a.sin(),
            )
        };
        let p = ring(20_000, g);
        let f = fit(&p, true, 0.03);
        assert!(p.iter().all(|q| f.dist(*q) <= 0.0301));
        assert!(f.v.len() < 200, "{} 個", f.v.len());
        assert!(f.v.iter().filter(|v| v.bulge != 0.0).count() * 10 > f.v.len() * 8);
    }

    #[test]
    fn 四角は_4_つの角になる() {
        let sq = Path::rect(Rect::new(pt(0.0, 0.0), pt(100.0, 60.0)));
        let mut p = resample(&sq, 0.1);
        p.rotate_left(333); // 途中から始まる点の並び
        let f = fit(&p, true, 0.01);
        assert_eq!(f.v.len(), 4, "{:?}", f.v);
        assert!((f.area().abs() - 6000.0).abs() < 0.1);
    }

    #[test]
    fn 正六角形は円と取り違えない() {
        let hex: Vec<Pt> = (0..6)
            .map(|i| {
                pt(
                    10.0 * (i as f64 * PI / 3.0).cos(),
                    10.0 * (i as f64 * PI / 3.0).sin(),
                )
            })
            .collect();
        let f = fit(&hex, true, 0.05);
        assert_eq!(f.v.len(), 6);
        assert!(f.v.iter().all(|v| v.bulge == 0.0));
    }

    #[test]
    fn 開いた線の両端は動かない() {
        let p: Vec<Pt> = (0..500)
            .map(|i| pt(i as f64 * 0.1, (i as f64 * 0.05).sin()))
            .collect();
        let f = fit(&p, false, 0.02);
        assert_eq!((f.v[0].p, f.v.last().unwrap().p), (p[0], p[499]));
        assert!(p.iter().all(|q| f.dist(*q) <= 0.0201));
    }

    /// 辺が波打つ四角。T17
    fn wavy_square(amp: f64, tilt: f64) -> Path {
        let sq = Path::rect(Rect::new(pt(10.0, 10.0), pt(110.0, 90.0)));
        let p: Vec<Pt> = resample(&sq, 0.2)
            .into_iter()
            .map(|q| {
                let w = amp * (q.x * 1.3 + q.y * 1.7).sin();
                let side = (q.y - 10.0).abs() < 1e-6 || (q.y - 90.0).abs() < 1e-6;
                let q = if side {
                    pt(q.x, q.y + w)
                } else {
                    pt(q.x + w, q.y)
                };
                crate::geom::Affine::rotate(tilt).apply(q)
            })
            .collect();
        Path::poly(p, true)
    }

    #[test]
    fn 波打つ四角は_4_本の直線と_4_つの直角になる() {
        for tilt in [0.0, 0.02, 0.5] {
            let t = regularize(&wavy_square(0.1, tilt), 0.3);
            assert_eq!(t.path.v.len(), 4, "傾き {tilt}: {:?}", t.path.v);
            assert!(t.path.v.iter().all(|v| v.bulge == 0.0));
            let c: Vec<Pt> = t.path.v.iter().map(|v| v.p).collect();
            for i in 0..4 {
                let (a, b) = (
                    (c[(i + 1) % 4] - c[i]).unit(),
                    (c[(i + 3) % 4] - c[i]).unit(),
                );
                assert!(a.dot(b).abs() < 1e-9, "傾き {tilt}: 直角でない");
            }
            assert!(t.moved > 0.0 && t.moved <= 0.3, "{}", t.moved);
        }
    }

    #[test]
    fn 波打つ円は_1_つの円になる() {
        let p = ring(3000, |t| {
            let r = 25.0 + 0.1 * (t * TAU * 37.0).sin();
            pt(50.0 + r * (t * TAU).cos(), 40.0 + r * (t * TAU).sin())
        });
        let t = regularize(&Path::poly(p, true), 0.3);
        let (c, r) = t.path.as_circle(1e-6).expect("円にならない");
        assert!(c.dist(pt(50.0, 40.0)) < 0.02 && (r - 25.0).abs() < 0.02 && t.moved <= 0.3);
    }

    #[test]
    fn 許す幅を超える形は_整えずに残す() {
        // 角を大きく落とした四角は、四角に戻すと 0.3 mm を超えて動く
        let p = Path::poly(
            [
                pt(0.0, 0.0),
                pt(100.0, 0.0),
                pt(100.0, 70.0),
                pt(80.0, 80.0),
                pt(0.0, 80.0),
            ],
            true,
        );
        let t = regularize(&p, 0.3);
        assert!(t.moved <= 0.3);
        assert!(deviation(&p, &t.path) <= 0.3 && deviation(&t.path, &p) <= 0.3);
    }

    #[test]
    fn 滑らかにしても_ずれは上限以下で_角は残る() {
        let src = wavy_square(0.15, 0.0);
        let t = smooth(&src, 0.4);
        assert!(t.moved <= 0.4 && t.moved > 0.0);
        assert!(t.path.v.len() * 4 < src.v.len());
        for corner in [pt(10.0, 10.0), pt(110.0, 90.0)] {
            assert!(
                t.path.dist(corner) < 0.5,
                "角が丸まった {}",
                t.path.dist(corner)
            );
        }
        // がたつきが減っている (長さが短くなる)
        assert!(t.path.length() < src.length());
    }

    #[test]
    fn 短い線がなくなり_ずれは小さい() {
        let p = ring(4000, |t| pt(20.0 * (t * TAU).cos(), 12.0 * (t * TAU).sin()));
        let fine = Path::poly(p.clone(), true); // 1 本が約 0.03 mm
        let (out, left, moved) = drop_short(&fine, 0.5, 0.05);
        assert_eq!(left, 0);
        assert!(out.closed && out.segs().all(|s| s.len() >= 0.5));
        assert!(moved <= 0.05 && p.iter().all(|q| out.dist(*q) <= 0.1));
    }

    #[test]
    fn 消せない短い線は_残して数える() {
        // 0.3 mm の段差は、消すと 0.05 mm を超えて形が変わる
        let p = Path::poly(
            [
                pt(0.0, 0.0),
                pt(50.0, 0.0),
                pt(50.0, 10.0),
                pt(50.3, 10.0),
                pt(50.3, 30.0),
                pt(0.0, 30.0),
            ],
            true,
        );
        let (out, left, _) = drop_short(&p, 0.5, 0.05);
        assert_eq!((out.v.len(), left), (6, 1));
    }

    #[test]
    fn 曲線の途中の短い線は_ほとんど動かさずになくせる() {
        // 半径の少し違う円弧の間に、短い線が挟まった形
        let at = |deg: f64, r: f64| pt(r * deg.to_radians().cos(), r * deg.to_radians().sin());
        let mut v = Vec::new();
        for i in 0..12 {
            let (a, r) = (i as f64 * 30.0, 100.0 + (i % 2) as f64 * 0.1);
            let bend = |d: f64| (d.to_radians() / 4.0).tan();
            v.push(Vertex {
                p: at(a, r),
                bulge: bend(29.8),
            });
            v.push(Vertex {
                p: at(a + 29.8, r),
                bulge: bend(0.2),
            });
        }
        let p = Path { v, closed: true };
        let (out, left, moved) = drop_short(&p, 0.5, 0.15);
        assert_eq!((left, out.v.len()), (0, 12));
        assert!(
            moved <= 0.12 && deviation(&p, &out) <= 0.15,
            "{moved} {}",
            deviation(&p, &out)
        );
    }
}
