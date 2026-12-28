//! 紙への等倍印刷。紙の並べ方、刷り漏れの計算、PDF の書き出し。
//!
//! 座標は作業シートと同じ (mm、左上が原点、y は下向き)。材料の実測補正を掛けるときは、
//! 紙の位置も「補正を掛けた後の座標」で考える。中身の範囲は [`corrected`] を通してから
//! [`arrange`] と [`missing`] に渡す。こうすると紙と中身の関係が崩れず、漏れが出ない。

use crate::cut::Region;
use crate::doc::{Doc, Id, LineKind, Part};
use crate::geom::{Affine, Path, Pt, Rect, pt};
use crate::label::Font;
use crate::output::label_lines;
use crate::pdf::{CATALOG, assemble};
use crate::raster::Binarize;
use crate::raster::{Picture, Rgba};
use crate::store::Material;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::OnceLock;

/// 紙は 500 枚まで
pub const MAX_SHEETS: usize = 500;
/// 紙の 1 辺の上限と下限 (mm)
const PAPER_SIDE: std::ops::RangeInclusive<f64> = 20.0..=5_000.0;
/// ロール紙の幅の上限と下限 (mm)
pub const ROLL_SIDE: std::ops::RangeInclusive<f64> = 100.0..=5_000.0;
/// ロール紙の幅の初期値 (mm)
pub const ROLL_WIDTH: f64 = 850.0;
/// 線の中心の外側に取る幅。刷れる範囲の縁に中心が来る線は、刷れたものとする
const SLACK: f64 = 0.5;
/// 重なりがこれより狭いと、貼り合わせにくい
const NARROW: f64 = 5.0;
/// PDF の 1 mm (ポイント)
const PT: f64 = 72.0 / 25.4;
/// 画像の細かさの上限 (1 mm の画素数。300 dpi)
const DENSITY: f64 = 300.0 / 25.4;
const A4: (f64, f64) = (210.0, 297.0);
const A3: (f64, f64) = (297.0, 420.0);

/// 紙 1 枚。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    /// 紙の左上。補正を掛けた後の座標
    pub at: Pt,
    /// 幅と高さ。縦横はこの値で表す
    pub paper: (f64, f64),
}

impl Sheet {
    pub fn rect(&self) -> Rect {
        Rect::new(self.at, self.at + pt(self.paper.0, self.paper.1))
    }
    /// 刷れる範囲。紙から四辺の余白を引いた四角。
    pub fn printable(&self, margin: f64) -> Rect {
        // 余白が紙より大きくても、裏返った四角にしない
        let most = self.paper.0.min(self.paper.1) / 2.0;
        self.rect().grow(-margin.min(most))
    }
}

/// 使う紙の種類。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Paper {
    /// A4 と A3 から枚数の少ないものを選ぶ
    #[default]
    Auto,
    A4,
    A3,
    Custom(f64, f64),
    /// ロール紙。幅だけを決め、長さは中身から決める
    Roll(f64),
}

/// 刷る画像。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shown {
    #[default]
    None,
    /// 2 値化の前 (レンズと傾きの補正はしてある)
    Original,
    /// 2 値化の後
    Binary,
}

/// 作業に保存する、印刷の設定。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Print {
    pub sheets: Vec<Sheet>,
    pub kind: Paper,
    /// となりの紙と、刷れる範囲どうしを重ねる幅
    pub overlap: f64,
    /// 刷れない端の幅
    pub margin: f64,
    /// シート全部を刷る。しなければ選んだ部品だけ
    pub all: bool,
    pub picture: Shown,
    /// 広げる前の外形と穴
    pub outline: bool,
    /// 広げた後のカット線
    pub cut: bool,
    pub label: bool,
    pub number: bool,
    pub frame: bool,
    pub cross: bool,
    pub ruler: bool,
    /// 紙を手で動かした。動かした後は、自動で並べ直さない
    pub moved: bool,
    /// 材料の実測補正の名前。空なら補正しない
    pub material: String,
}

impl Default for Print {
    fn default() -> Self {
        Print {
            sheets: vec![],
            kind: Paper::Roll(ROLL_WIDTH),
            overlap: 10.0,
            margin: 5.0,
            all: false,
            picture: Shown::Original,
            outline: false,
            cut: true,
            label: true,
            number: true,
            frame: true,
            cross: true,
            ruler: true,
            moved: false,
            material: String::new(),
        }
    }
}

impl Print {
    /// 開いた作業の値が、計算できる範囲にあるか。
    pub fn check(&self) -> Result<(), String> {
        if self.sheets.len() > MAX_SHEETS {
            return Err(format!("紙が {MAX_SHEETS} 枚を超えています。"));
        }
        if let Paper::Roll(w) = self.kind
            && !ROLL_SIDE.contains(&w)
        {
            return Err(format!(
                "ロールの幅は、{}〜{} mm にしてください。",
                ROLL_SIDE.start(),
                ROLL_SIDE.end()
            ));
        }
        let side = |p: (f64, f64)| PAPER_SIDE.contains(&p.0) && PAPER_SIDE.contains(&p.1);
        let at = |p: Pt| p.x.abs() < 1e9 && p.y.abs() < 1e9;
        let custom = match self.kind {
            Paper::Custom(w, h) => side((w, h)),
            _ => true,
        };
        let fine = (0.0..=1000.0).contains(&self.overlap)
            && (0.0..=100.0).contains(&self.margin)
            && custom
            && self.sheets.iter().all(|s| at(s.at) && side(s.paper));
        fine.then_some(())
            .ok_or_else(|| "紙の大きさ・位置・重ね幅・余白に、使えない値があります。".into())
    }

    /// 刷れる範囲を、漏れの判定用に少し広げたもの。
    fn covered(&self, s: &Sheet) -> Rect {
        s.printable(self.margin).grow(SLACK)
    }
}

/// 材料の実測補正を掛けた中身。紙の位置はこの座標で決める。
pub fn corrected(content: &Region, m: &Material) -> Region {
    content.scaled(m.x, m.y)
}

/// 刷る部品。
pub fn chosen<'a>(doc: &'a Doc, parts: &[Id], o: &Print) -> Vec<&'a Part> {
    if o.all {
        return doc.parts.iter().filter(|p| !p.origin).collect();
    }
    let mut list: Vec<&Part> = parts.iter().filter_map(|id| doc.part(*id)).collect();
    // 元の写真は、切り抜いた部品と一緒に刷ると二重になる
    if o.picture != Shown::None && list.iter().any(|p| !p.origin) {
        list.retain(|p| !p.origin);
    }
    list
}

/// 画像を切り抜いた枠 (元の画素)。
fn frame_of(p: &Part, pic: &Picture) -> Vec<Pt> {
    if p.crop.is_empty() {
        pic.bounds().corners().to_vec()
    } else {
        p.crop.clone()
    }
}

/// カット線と元の外形 (シートの座標)。戻り値の 2 つめは、元の外形か。
fn lines_of(doc: &Doc, p: &Part, o: &Print) -> Vec<(Path, bool)> {
    let mut out = Vec::new();
    if o.cut {
        let m = p.placement();
        out.extend(
            doc.finished(p)
                .into_iter()
                .map(|c| (c.path.transform(&m, 0.01), false)),
        );
    }
    if o.outline {
        let m = doc.to_sheet(p);
        out.extend(
            p.lines
                .iter()
                // 穴は、カット線にしていなくても元の形として刷る
                .filter(|l| l.on || l.kind == LineKind::Hole)
                .map(|l| (l.path.transform(&m, 0.01), true)),
        );
    }
    out
}

/// 名札の線 (シートの座標)。
fn labels_of(doc: &Doc, p: &Part, o: &Print) -> Vec<Path> {
    if !o.label {
        return vec![];
    }
    let down = Affine {
        d: -1.0,
        f: doc.sheet.1,
        ..Affine::IDENTITY
    };
    label_lines(doc, p, None, None)
        .0
        .iter()
        .map(|l| l.transform(&down, 0.01))
        .collect()
}

/// 線を、点の並びにする。
fn trace(p: &Path, tol: f64) -> Vec<Pt> {
    let mut out: Vec<Pt> = Vec::new();
    for s in p.segs() {
        let n = s.arc().map_or(1, |a| {
            let step = 2.0 * (1.0 - (tol / a.r).min(0.5)).acos();
            (a.sweep.abs() / step).ceil().clamp(1.0, 2000.0) as usize
        });
        if out.is_empty() {
            out.push(s.a);
        }
        out.extend((1..=n).map(|i| s.at(i as f64 / n as f64)));
    }
    out
}

/// 刷る物が占める範囲。画像は切り抜いた枠、線は両側へ 0.5 mm、名札はその外枠。
pub fn content(doc: &Doc, parts: &[Id], o: &Print) -> Region {
    let mut polys = Vec::new();
    for p in chosen(doc, parts, o) {
        if o.picture != Shown::None
            && let Some(pic) = doc.picture(p)
        {
            let m = doc.to_sheet(p);
            polys.push(frame_of(p, pic).iter().map(|q| m.apply(*q)).collect());
        }
        for (line, _) in lines_of(doc, p, o) {
            for w in trace(&line, 0.02).windows(2) {
                if w[0].dist(w[1]) < 1e-9 {
                    continue;
                }
                let d = (w[1] - w[0]).unit() * SLACK;
                let n = pt(-d.y, d.x);
                polys.push(vec![w[0] - d + n, w[0] - d - n, w[1] + d - n, w[1] + d + n]);
            }
        }
        if let Some(b) = labels_of(doc, p, o)
            .iter()
            .filter_map(Path::bounds)
            .reduce(Rect::union)
        {
            polys.push(b.corners().to_vec());
        }
    }
    Region::from_polygons(polys)
}

/// 線分のうち、四角の中にある範囲 (線分の上の割合)。
fn clip(a: Pt, b: Pt, r: Rect) -> Option<(f64, f64)> {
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
    (t0 <= t1).then_some((t0, t1))
}

/// 線分が四角に掛かるか。
fn crosses(a: Pt, b: Pt, r: Rect) -> bool {
    clip(a, b, r).is_some_and(|(t0, t1)| t0 < t1)
}

/// 紙の格子 1 つ。
struct Grid {
    origin: Pt,
    step: Pt,
    size: Pt,
    nx: usize,
    ny: usize,
}

impl Grid {
    /// 中身が掛かる升。左上から右へ、次の段へ並ぶ。
    fn used(&self, content: &Region, rings: &[Vec<Pt>]) -> Vec<(usize, usize)> {
        // 縁の外にある線の太りだけでは、紙を使わない
        const IN: f64 = 0.4;
        let cell = |i: usize, j: usize| {
            let at = self.origin + pt(i as f64 * self.step.x, j as f64 * self.step.y);
            Rect::new(at, at + self.size).grow(-IN)
        };
        let mut hit = vec![false; self.nx * self.ny];
        let range = |lo: f64, hi: f64, from: f64, step: f64, size: f64, n: usize| {
            let a = ((lo - from - size) / step).floor().max(0.0) as usize;
            let b = ((hi - from) / step).ceil().max(0.0) as usize;
            a..(b + 1).min(n)
        };
        for r in rings {
            for k in 0..r.len() {
                let (a, b) = (r[k], r[(k + 1) % r.len()]);
                let e = Rect::new(a, b);
                for j in range(
                    e.min.y,
                    e.max.y,
                    self.origin.y,
                    self.step.y,
                    self.size.y,
                    self.ny,
                ) {
                    for i in range(
                        e.min.x,
                        e.max.x,
                        self.origin.x,
                        self.step.x,
                        self.size.x,
                        self.nx,
                    ) {
                        if !hit[j * self.nx + i] && crosses(a, b, cell(i, j)) {
                            hit[j * self.nx + i] = true;
                        }
                    }
                }
            }
        }
        // 縁がどれも掛からない升は、丸ごと中身の内か外か。真ん中で調べる
        for j in 0..self.ny {
            let spans = content.spans(1, cell(0, j).center().y);
            for i in 0..self.nx {
                let x = cell(i, j).center().x;
                hit[j * self.nx + i] |= spans.iter().any(|s| s.0 < x && x < s.1);
            }
        }
        (0..self.ny)
            .flat_map(|j| (0..self.nx).map(move |i| (i, j)))
            .filter(|(i, j)| hit[j * self.nx + i])
            .collect()
    }
}

/// 1 方向に何枚要るか。
fn count(len: f64, size: f64, step: f64) -> f64 {
    if len <= size + 1e-6 {
        1.0
    } else {
        ((len - size) / step - 1e-9).ceil() + 1.0
    }
}

/// 真ん中に置くのを先に試し、左右・上下へ寄せると減るかも調べる
const SHIFTS: [f64; 5] = [0.5, 0.0, 1.0, 0.25, 0.75];

fn too_many() -> String {
    format!("紙が {MAX_SHEETS} 枚を超えます。大きい紙にするか、刷る部品を減らしてください。")
}

/// ロール紙の帯。縦に流すのと横に流すのを比べ、枚数、全長の順に少ないほうを選ぶ。
fn roll(content: &Region, o: &Print, width: f64) -> Result<Vec<Sheet>, String> {
    const IN: f64 = 0.4;
    const FAR: f64 = 1e12;
    let across = width - 2.0 * o.margin;
    let step = across - o.overlap;
    if step < 10.0 {
        return Err(
            "重ね幅か余白が大きすぎて、刷れる範囲が残りません。小さくするか、幅の広いロールにしてください。"
                .into(),
        );
    }
    // 1 枚の長さは、紙の上限まで
    let longest = PAPER_SIDE.end() - 2.0 * o.margin;
    let mut best: Option<(usize, f64, Vec<Sheet>)> = None;
    for sideways in [false, true] {
        // 横に流すときは縦横を入れ替えて、同じ計算をする。x が幅、y が長さの向き
        let turn = |p: Pt| if sideways { pt(p.y, p.x) } else { p };
        let rings: Vec<Vec<Pt>> = content
            .polygons()
            .into_iter()
            .map(|r| r.into_iter().map(turn).collect())
            .collect();
        let Some(bounds) = Rect::of(rings.iter().flatten().copied()) else {
            continue;
        };
        let edges = || {
            rings
                .iter()
                .flat_map(|r| (0..r.len()).map(move |k| (r[k], r[(k + 1) % r.len()])))
        };
        let core = (bounds.w() - 2.0 * SLACK).max(0.0);
        let n = count(core, across, step);
        if n > 20_000.0 {
            continue;
        }
        // 1 枚目は、目盛りが入る長さにする
        let least = match (o.ruler, sideways) {
            (false, _) => *PAPER_SIDE.start(),
            (true, false) => o.overlap + 12.0 + 2.0 * o.margin,
            (true, true) => 110.0 + 2.0 * o.margin,
        };
        let free = across + (n - 1.0) * step - core;
        for f in SHIFTS {
            let start = bounds.center().x - core * 0.5 - free * f;
            let mut sheets: Vec<Sheet> = Vec::new();
            for i in 0..n as usize {
                let x = start + i as f64 * step;
                // 縁の外にある線の太りだけでは、紙を使わない
                let inner = Rect::new(pt(x + IN, -FAR), pt(x + across - IN, FAR));
                if !edges().any(|(a, b)| crosses(a, b, inner)) {
                    continue;
                }
                let band = Rect::new(pt(x, -FAR), pt(x + across, FAR));
                let (mut top, mut bottom) = (f64::MAX, f64::MIN);
                for (a, b) in edges() {
                    if let Some((t0, t1)) = clip(a, b, band) {
                        for t in [t0, t1] {
                            let y = a.y + (b.y - a.y) * t;
                            (top, bottom) = (top.min(y), bottom.max(y));
                        }
                    }
                }
                let m = count(bottom - top, longest, longest - o.overlap);
                if m > MAX_SHEETS as f64 {
                    return Err(too_many());
                }
                for j in 0..m as usize {
                    let y = top + j as f64 * (longest - o.overlap);
                    let end = (y + longest).min(bottom);
                    let part = Rect::new(pt(x + IN, y + IN), pt(x + across - IN, end - IN));
                    // 分けた区間に何もなければ、飛ばす。丸ごと中身の内なら、縁は掛からない
                    if m > 1.0
                        && !edges().any(|(a, b)| crosses(a, b, part))
                        && !content.contains(turn(part.center()))
                    {
                        continue;
                    }
                    let mut len = (end - y + 2.0 * o.margin - 1e-6).ceil();
                    if sheets.is_empty() {
                        len = len.max(least);
                    }
                    let len = len.clamp(*PAPER_SIDE.start(), *PAPER_SIDE.end());
                    let at = pt(x - o.margin, (y + end - len) / 2.0);
                    sheets.push(Sheet {
                        at: turn(at),
                        paper: if sideways { (len, width) } else { (width, len) },
                    });
                }
            }
            let total: f64 = sheets
                .iter()
                .map(|s| if sideways { s.paper.0 } else { s.paper.1 })
                .sum();
            let better = best
                .as_ref()
                .is_none_or(|b| sheets.len() < b.0 || (sheets.len() == b.0 && total < b.1 - 1e-6));
            if better {
                best = Some((sheets.len(), total, sheets));
            }
        }
    }
    match best {
        Some((n, _, sheets)) if n <= MAX_SHEETS => Ok(sheets),
        _ => Err(too_many()),
    }
}

/// 枚数が最も少ない並び。同じなら、紙の面積の合計が小さいもの。
/// ロール紙は [`roll`] の決まりで並べる。
pub fn arrange(content: &Region, o: &Print) -> Result<Vec<Sheet>, String> {
    o.check()?;
    let bounds = content.bounds().ok_or("刷るものがありません。")?;
    let both = |p: (f64, f64)| [p, (p.1, p.0)];
    // A4 と A3 は、同じなら横を選ぶ
    let wide = |p: (f64, f64)| both((p.1, p.0));
    let papers: Vec<(f64, f64)> = match o.kind {
        Paper::Auto => [wide(A4), wide(A3)].concat(),
        Paper::A4 => wide(A4).to_vec(),
        Paper::A3 => wide(A3).to_vec(),
        Paper::Custom(w, h) => both((w, h)).to_vec(),
        Paper::Roll(w) => return roll(content, o, w),
    };
    let rings = content.polygons();
    // 線の中心が収まればよい範囲
    let core = pt(
        (bounds.w() - 2.0 * SLACK).max(0.0),
        (bounds.h() - 2.0 * SLACK).max(0.0),
    );
    let from = bounds.center() - core * 0.5;
    let mut best: Option<(usize, f64, Vec<Sheet>)> = None;
    let mut no_room = true;
    for paper in papers {
        let size = pt(paper.0 - 2.0 * o.margin, paper.1 - 2.0 * o.margin);
        let step = pt(size.x - o.overlap, size.y - o.overlap);
        if step.x < 10.0 || step.y < 10.0 {
            continue;
        }
        no_room = false;
        let (nx, ny) = (count(core.x, size.x, step.x), count(core.y, size.y, step.y));
        if nx * ny > 20_000.0 {
            continue;
        }
        let free = pt(
            size.x + (nx - 1.0) * step.x - core.x,
            size.y + (ny - 1.0) * step.y - core.y,
        );
        for fy in SHIFTS {
            for fx in SHIFTS {
                let grid = Grid {
                    origin: from - pt(free.x * fx, free.y * fy),
                    step,
                    size,
                    nx: nx as usize,
                    ny: ny as usize,
                };
                let used = grid.used(content, &rings);
                let area = used.len() as f64 * paper.0 * paper.1;
                let better = best
                    .as_ref()
                    .is_none_or(|b| used.len() < b.0 || (used.len() == b.0 && area < b.1 - 1e-6));
                if better {
                    let sheets = used
                        .iter()
                        .map(|(i, j)| Sheet {
                            at: grid.origin + pt(*i as f64 * step.x, *j as f64 * step.y)
                                - pt(o.margin, o.margin),
                            paper,
                        })
                        .collect();
                    best = Some((used.len(), area, sheets));
                }
            }
        }
    }
    if no_room {
        return Err(
            "重ね幅か余白が大きすぎて、刷れる範囲が残りません。小さくするか、大きい紙にしてください。"
                .into(),
        );
    }
    match best {
        Some((n, _, sheets)) if n <= MAX_SHEETS => Ok(sheets),
        _ => Err(too_many()),
    }
}

/// どの紙の刷れる範囲にも入らない所 (刷り漏れ)。
pub fn missing(content: &Region, o: &Print) -> Region {
    let covered = o.sheets.iter().map(|s| o.covered(s).corners().to_vec());
    content.subtract(&Region::from_polygons(covered))
}

/// となり合うのに、重なりが狭い紙の組。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Narrow {
    /// 紙の番号 (0 から)
    pub a: usize,
    pub b: usize,
    /// 重なり (離れていればすき間) の場所
    pub area: Rect,
    /// 重なりの幅。0 より小さければ、離れている
    pub width: f64,
}

/// 2 枚の刷れる範囲の重なり。幅と高さは、離れていれば負。
fn shared(a: Rect, b: Rect) -> (Rect, f64, f64) {
    let lo = pt(a.min.x.max(b.min.x), a.min.y.max(b.min.y));
    let hi = pt(a.max.x.min(b.max.x), a.max.y.min(b.max.y));
    (Rect::new(lo, hi), hi.x - lo.x, hi.y - lo.y)
}

pub fn narrow(o: &Print) -> Vec<Narrow> {
    let r: Vec<Rect> = o.sheets.iter().map(|s| s.printable(o.margin)).collect();
    // ロールの帯は長さがそろわないので、重ね幅の角どうしが触れるだけの組も出る
    let least = match o.kind {
        Paper::Roll(_) => o.overlap.max(NARROW) + 1e-6,
        _ => NARROW,
    };
    let mut out = Vec::new();
    for a in 0..r.len() {
        for b in a + 1..r.len() {
            let (area, w, h) = shared(r[a], r[b]);
            let (thin, long) = (w.min(h), w.max(h));
            // 角だけが近い組は、となりとは数えない
            if thin > -NARROW && thin < NARROW - 1e-6 && long >= least {
                out.push(Narrow {
                    a,
                    b,
                    area,
                    width: thin,
                });
            }
        }
    }
    out
}

fn font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(Font::system).as_ref()
}

/// 紙の上の道すじ (mm)。
#[derive(Clone, Copy)]
enum Op {
    Move(Pt),
    Line(Pt),
    Curve(Pt, Pt, Pt),
    Close,
}

/// 円弧を 90 度以下のベジエ曲線に分ける。ずれは 0.01 mm より小さくする。
fn ops_of(p: &Path, map: &Affine) -> Vec<Op> {
    let mut out = Vec::new();
    for s in p.segs() {
        if out.is_empty() {
            out.push(Op::Move(map.apply(s.a)));
        }
        let Some(a) = s.arc() else {
            out.push(Op::Line(map.apply(s.b)));
            continue;
        };
        let mut n = (a.sweep.abs() / std::f64::consts::FRAC_PI_2 - 1e-9)
            .ceil()
            .max(1.0);
        let off = |n: f64| {
            let q = (a.sweep / n / 4.0).abs();
            a.r * 4.0 / 135.0 * q.sin().powi(6) / q.cos().powi(2) * 8.0
        };
        while off(n) > 0.005 && n < 1000.0 {
            n += 1.0;
        }
        let step = a.sweep / n;
        let k = 4.0 / 3.0 * (step / 4.0).tan() * a.r;
        for i in 0..n as usize {
            let (t0, t1) = (a.start + step * i as f64, a.start + step * (i + 1) as f64);
            let on = |t: f64| a.c + pt(t.cos(), t.sin()) * a.r;
            let along = |t: f64| pt(-t.sin(), t.cos()) * k;
            out.push(Op::Curve(
                map.apply(on(t0) + along(t0)),
                map.apply(on(t1) - along(t1)),
                map.apply(on(t1)),
            ));
        }
    }
    if p.closed {
        out.push(Op::Close);
    }
    out
}

/// 紙の左上からの mm を、PDF の座標にして書く。
struct Pen {
    body: String,
    at: Pt,
    height: f64,
}

impl Pen {
    fn point(&mut self, p: Pt) {
        let x = (p.x - self.at.x) * PT;
        let y = (self.height - (p.y - self.at.y)) * PT;
        self.body += &format!("{x:.4} {y:.4} ");
    }
    fn ops(&mut self, list: &[Op]) {
        for op in list {
            match *op {
                Op::Move(p) => {
                    self.point(p);
                    self.body += "m\n";
                }
                Op::Line(p) => {
                    self.point(p);
                    self.body += "l\n";
                }
                Op::Curve(a, b, c) => {
                    self.point(a);
                    self.point(b);
                    self.point(c);
                    self.body += "c\n";
                }
                Op::Close => self.body += "h\n",
            }
        }
    }
    fn poly(&mut self, points: &[Pt]) {
        for (i, p) in points.iter().enumerate() {
            self.point(*p);
            self.body += if i == 0 { "m\n" } else { "l\n" };
        }
        self.body += "h\n";
    }
    /// 印の線。濃い画像の上でも見えるように、白く縁取る。
    fn marks(&mut self, list: &[(Pt, Pt)]) {
        for (width, gray) in [(1.0, 1.0), (0.2, 0.0)] {
            self.style(width, gray, 0.0);
            for (a, b) in list {
                self.point(*a);
                self.body += "m\n";
                self.point(*b);
                self.body += "l S\n";
            }
        }
    }
    /// 線の太さ (mm) と濃さ (0 が黒)、破線の長さ (mm。0 は実線)。
    fn style(&mut self, width: f64, gray: f64, dash: f64) {
        self.body += &format!("{:.4} w {gray} G ", width * PT);
        if dash > 0.0 {
            self.body += &format!("[{:.4} {:.4}] 0 d\n", dash * PT, dash * PT / 2.0);
        } else {
            self.body += "[] 0 d\n";
        }
    }
    /// 文字を、塗りの形で書く。`left_bottom` は文字の左下。
    fn text(&mut self, font: &Font, text: &str, height: f64, left_bottom: Pt) {
        let up = Affine {
            d: -1.0,
            e: left_bottom.x,
            f: left_bottom.y,
            ..Affine::IDENTITY
        };
        let shapes: Vec<Op> = font
            .outline(text, height)
            .0
            .iter()
            .flat_map(|p| ops_of(p, &up))
            .collect();
        // 白く縁取ってから、黒く塗る
        self.style(1.0, 1.0, 0.0);
        self.ops(&shapes);
        self.body += "S\n0 g\n";
        self.ops(&shapes);
        self.body += "f*\n";
    }
}

/// 紙に刷る線のまとまり。
struct Stroke {
    bounds: Rect,
    ops: Vec<Op>,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Cut,
    Outline,
    Label,
}

/// 埋め込む画像 1 つ。同じ画像を使う部品は、まとめて 1 つにする。
struct Embed<'a> {
    /// 使う範囲 (元の画素)
    area: Rect,
    /// 縮める割合
    scale: (f64, f64),
    part: &'a Part,
}

/// 画像を置く場所。
struct Place {
    image: usize,
    /// 画像の 1 × 1 の四角 → 紙 (mm)
    map: Affine,
    clip: Vec<Pt>,
    bounds: Rect,
}

/// `area` の範囲を `w` × `h` 画素に、平均を取って縮める。
fn shrink<T: Copy>(
    area: (usize, usize, usize, usize),
    w: usize,
    h: usize,
    at: impl Fn(usize, usize) -> T,
    mut put: impl FnMut(&[T]),
) {
    let (x0, y0, cw, ch) = area;
    let mut block = Vec::new();
    for y in 0..h {
        let (a, b) = (y * ch / h, ((y + 1) * ch / h).max(y * ch / h + 1));
        for x in 0..w {
            let (c, d) = (x * cw / w, ((x + 1) * cw / w).max(x * cw / w + 1));
            block.clear();
            for v in a..b {
                block.extend((c..d).map(|u| at(x0 + u, y0 + v)));
            }
            put(&block);
        }
    }
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

fn image_object(e: &Embed<'_>, doc: &Doc, kind: Shown) -> Result<(Vec<u8>, Rect), String> {
    let fail = || "画像を PDF に入れられませんでした。".to_string();
    let (x0, y0) = (e.area.min.x as usize, e.area.min.y as usize);
    let (cw, ch) = (e.area.w() as usize, e.area.h() as usize);
    let size = |n: usize, k: f64| ((n as f64 * k - 1e-9).ceil() as usize).clamp(1, n.max(1));
    let (w, h) = (size(cw, e.scale.0), size(ch, e.scale.1));
    let head = |space: &str, bits: u8, filter: &str| {
        format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /{space} /BitsPerComponent {bits} /Filter /{filter}"
        )
    };
    let used = Rect::new(e.area.min, e.area.max);
    if kind == Shown::Original {
        // シルエットにした画像は、その白黒の絵を刷る
        let look = doc.look(e.part.source).ok_or_else(fail)?;
        let (px, pw): (&[Rgba], usize) = (look.px(), look.w() as usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        shrink(
            (x0, y0, cw, ch),
            w,
            h,
            |x, y| px[y * pw + x],
            |b| {
                for c in 0..3 {
                    let sum: u32 = b.iter().map(|p| p[c] as u32).sum();
                    rgb.push((sum / b.len() as u32) as u8);
                }
            },
        );
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8)
            .map_err(|_| fail())?;
        return Ok((stream(&head("DeviceRGB", 8, "DCTDecode"), &jpeg), used));
    }
    let field = doc.field(e.part).ok_or_else(fail)?;
    let shape = |x: usize, y: usize| {
        let (fx, fy) = (
            x.checked_sub(field.x0 as usize),
            y.checked_sub(field.y0 as usize),
        );
        matches!((fx, fy), (Some(x), Some(y)) if x < field.w && y < field.h && field.is_shape(x, y))
    };
    // 1 が白、0 が形 (黒)。行は 1 バイト単位でそろえる
    let row = w.div_ceil(8);
    let mut bits = vec![0u8; row * h];
    let mut i = 0;
    shrink((x0, y0, cw, ch), w, h, shape, |b| {
        if b.iter().filter(|s| **s).count() * 2 <= b.len() {
            bits[i / w * row + i % w / 8] |= 0x80 >> (i % w % 8);
        }
        i += 1;
    });
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&bits).map_err(|_| fail())?;
    let z = z.finish().map_err(|_| fail())?;
    Ok((stream(&head("DeviceGray", 1, "FlateDecode"), &z), used))
}

/// 画像を集めて、埋め込む中身と置き場所を作る。
fn pictures(
    doc: &Doc,
    parts: &[&Part],
    o: &Print,
    m: &Material,
) -> Result<(Vec<Vec<u8>>, Vec<Place>), String> {
    if o.picture == Shown::None {
        return Ok((vec![], vec![]));
    }
    // 2 値は切り抜き方でしきい値が変わるので、切り抜き方の同じものだけをまとめる
    let mut embeds: BTreeMap<(Id, Vec<(u64, u64)>), Embed<'_>> = BTreeMap::new();
    let mut uses = Vec::new();
    // 認識の設定が部品ごとに違えば、2 値の画像も分ける
    let mut settings: Vec<&Binarize> = Vec::new();
    for &p in parts {
        let Some(pic) = doc.picture(p) else { continue };
        let crop = frame_of(p, pic);
        let Some(r) = Rect::of(crop.iter().copied()) else {
            continue;
        };
        let all = pic.bounds();
        let area = Rect::new(
            pt(
                r.min.x.floor().clamp(0.0, all.max.x),
                r.min.y.floor().clamp(0.0, all.max.y),
            ),
            pt(
                r.max.x.ceil().clamp(0.0, all.max.x),
                r.max.y.ceil().clamp(0.0, all.max.y),
            ),
        );
        if area.w() < 1.0 || area.h() < 1.0 {
            continue;
        }
        let (sx, sy) = doc.scale_of(p);
        let scale = ((sx * m.x * DENSITY).min(1.0), (sy * m.y * DENSITY).min(1.0));
        let key: Vec<(u64, u64)> = match o.picture {
            Shown::Binary => {
                let bin = doc.binarize(p).ok_or("画像がありません。")?;
                let at = settings.iter().position(|x| *x == bin).unwrap_or_else(|| {
                    settings.push(bin);
                    settings.len() - 1
                });
                let crop = p.crop.iter().map(|q| (q.x.to_bits(), q.y.to_bits()));
                std::iter::once((at as u64, 0)).chain(crop).collect()
            }
            _ => vec![],
        };
        let key = (p.source, key);
        let e = embeds.entry(key.clone()).or_insert(Embed {
            area,
            scale,
            part: p,
        });
        e.area = e.area.union(area);
        e.scale = (e.scale.0.max(scale.0), e.scale.1.max(scale.1));
        uses.push((key, p, crop));
    }
    let mut objects = Vec::new();
    let mut index = BTreeMap::new();
    if o.picture == Shown::Binary {
        doc.trace_fits(embeds.values().map(|e| e.part))?;
    }
    for (key, e) in &embeds {
        let (object, area) = image_object(e, doc, o.picture)?;
        index.insert(key.clone(), (objects.len(), area));
        objects.push(object);
    }
    let places = uses
        .into_iter()
        .filter_map(|(key, p, crop)| {
            let (image, a) = *index.get(&key)?;
            let to = doc.to_sheet(p).then(&Affine::scale(m.x, m.y));
            let unit = Affine {
                a: a.w(),
                b: 0.0,
                c: 0.0,
                d: -a.h(),
                e: a.min.x,
                f: a.max.y,
            };
            let clip: Vec<Pt> = crop.iter().map(|q| to.apply(*q)).collect();
            let bounds = Rect::of(clip.iter().copied())?;
            Some(Place {
                image,
                map: unit.then(&to),
                clip,
                bounds,
            })
        })
        .collect();
    Ok((objects, places))
}

/// 貼り合わせの十字の場所 (紙の番号、中心)。2 枚の紙の同じ場所に付ける。
fn crosses_at(o: &Print) -> Vec<(usize, Pt)> {
    let r: Vec<Rect> = o.sheets.iter().map(|s| s.printable(o.margin)).collect();
    let mut out = Vec::new();
    for a in 0..r.len() {
        for b in a + 1..r.len() {
            let (area, w, h) = shared(r[a], r[b]);
            // 角だけの重なりには付けない
            if w.min(h) < 2.0 || w.max(h) < 30.0 {
                continue;
            }
            let c = area.center();
            for t in [0.25, 0.75] {
                let at = if w > h {
                    pt(area.min.x + w * t, c.y)
                } else {
                    pt(c.x, area.min.y + h * t)
                };
                out.extend([(a, at), (b, at)]);
            }
        }
    }
    out
}

/// 紙の並びの通りに、等倍の PDF を作る。1 枚が 1 ページ。
pub fn write(doc: &Doc, parts: &[Id], o: &Print, material: &Material) -> Result<Vec<u8>, String> {
    o.check()?;
    if o.sheets.is_empty() {
        return Err("紙がありません。紙を並べてから保存してください。".into());
    }
    let positive = |v: f64| v > 0.5 && v < 2.0;
    if !positive(material.x) || !positive(material.y) {
        return Err("材料の実測補正の値が大きく外れています。作り直してください。".into());
    }
    let parts = chosen(doc, parts, o);
    if parts.is_empty() {
        return Err("刷る部品がありません。部品を選んでください。".into());
    }
    let font = font();
    if o.number && font.is_none() {
        return Err("番号の文字を作る日本語フォントがありません。番号を消してください。".into());
    }
    let scale = Affine::scale(material.x, material.y);
    let mut strokes = Vec::new();
    for p in &parts {
        let lines = lines_of(doc, p, o)
            .into_iter()
            .map(|(l, outline)| (l, if outline { Kind::Outline } else { Kind::Cut }));
        let labels = labels_of(doc, p, o).into_iter().map(|l| (l, Kind::Label));
        for (l, kind) in lines.chain(labels) {
            if let Some(b) = l.bounds() {
                strokes.push(Stroke {
                    bounds: Rect::new(scale.apply(b.min), scale.apply(b.max)),
                    ops: ops_of(&l, &scale),
                    kind,
                });
            }
        }
    }
    let (images, places) = pictures(doc, &parts, o, material)?;
    let crosses = if o.cross { crosses_at(o) } else { vec![] };

    let count = o.sheets.len();
    let first_page = 3 + images.len();
    let kids: Vec<String> = (0..count)
        .map(|i| format!("{} 0 R", first_page + i * 2))
        .collect();
    let mut objects = vec![
        CATALOG.as_bytes().to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {count} >>",
            kids.join(" ")
        )
        .into_bytes(),
    ];
    objects.extend(images);
    for (n, s) in o.sheets.iter().enumerate() {
        let area = s.printable(o.margin);
        let mut pen = Pen {
            body: String::new(),
            at: s.at,
            height: s.paper.1,
        };
        let mut used = std::collections::BTreeSet::new();
        // 中身は刷れる範囲で切り抜く。縁の線が半分にならないよう、わずかに広げる
        pen.body += "q\n";
        pen.poly(&area.grow(0.2).corners());
        pen.body += "W n\n";
        for p in places.iter().filter(|p| p.bounds.touches(&area)) {
            used.insert(p.image);
            pen.body += "q\n";
            pen.poly(&p.clip);
            pen.body += "W n\n";
            let to_pdf = Affine {
                a: PT,
                b: 0.0,
                c: 0.0,
                d: -PT,
                e: -s.at.x * PT,
                f: (s.paper.1 + s.at.y) * PT,
            };
            let m = p.map.then(&to_pdf);
            pen.body += &format!(
                "{:.6} {:.6} {:.6} {:.6} {:.6} {:.6} cm /Im{} Do Q\n",
                m.a, m.b, m.c, m.d, m.e, m.f, p.image
            );
        }
        for (kind, width, dash) in [
            (Kind::Outline, 0.2, 2.0),
            (Kind::Cut, 0.3, 0.0),
            (Kind::Label, 0.0, 0.0),
        ] {
            let list = strokes
                .iter()
                .filter(|l| l.kind == kind && l.bounds.grow(SLACK).touches(&area));
            let mut any = false;
            for l in list {
                if !any {
                    if kind == Kind::Label {
                        pen.body += "0 g\n";
                    } else {
                        // 画像の上の線は、白く縁取らないと黒い所で見えなくなる
                        if o.picture != Shown::None {
                            pen.style(width + 0.6, 1.0, 0.0);
                            for l in strokes
                                .iter()
                                .filter(|l| l.kind == kind && l.bounds.grow(SLACK).touches(&area))
                            {
                                pen.ops(&l.ops);
                                pen.body += "S\n";
                            }
                        }
                        pen.style(width, 0.0, dash);
                    }
                    any = true;
                }
                pen.ops(&l.ops);
                if kind != Kind::Label {
                    pen.body += "S\n";
                }
            }
            if any && kind == Kind::Label {
                pen.body += "f*\n";
            }
        }
        pen.body += "Q\n";
        if o.frame {
            pen.style(0.2, 0.6, 0.0);
            pen.poly(&area.corners());
            pen.body += "S\n";
        }
        let plus: Vec<(Pt, Pt)> = crosses
            .iter()
            .filter(|c| c.0 == n)
            .flat_map(|(_, c)| {
                [
                    (*c - pt(3.0, 0.0), *c + pt(3.0, 0.0)),
                    (*c - pt(0.0, 3.0), *c + pt(0.0, 3.0)),
                ]
            })
            .collect();
        if !plus.is_empty() {
            pen.marks(&plus);
        }
        if o.number
            && let Some(f) = font
        {
            let at = area.min + pt(2.0, 7.0);
            pen.text(f, &format!("{} / {count}", n + 1), 5.0, at);
        }
        // 等倍で刷れたかを定規で確かめる目盛り。補正は掛けない
        // 下の重なり帯の十字に掛からないよう、帯より上に置く
        let up = o.overlap + 4.0;
        if o.ruler && n == 0 && area.w() >= 110.0 && area.h() >= up + 8.0 {
            let a = pt(area.min.x + 5.0, area.max.y - up);
            let b = a + pt(100.0, 0.0);
            let tick = pt(0.0, 2.0);
            pen.marks(&[(a, b), (a - tick, a + tick), (b - tick, b + tick)]);
            if let Some(f) = font {
                pen.text(f, "100 mm", 4.0, a + pt(40.0, -2.0));
            }
        }
        let xobjects: String = used
            .iter()
            .map(|i| format!("/Im{i} {} 0 R ", 3 + i))
            .collect();
        // 横に流した帯は回して、開いたときの幅をロールの幅にする
        let same = |v: f64, w: f64| (v - w).abs() < 1e-6;
        let turned = matches!(o.kind, Paper::Roll(w) if same(s.paper.1, w) && !same(s.paper.0, w));
        let rotate = if turned { " /Rotate 90" } else { "" };
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}]{rotate} /Contents {} 0 R /Resources << /XObject << {xobjects}>> >> >>",
                s.paper.0 * PT,
                s.paper.1 * PT,
                first_page + n * 2 + 1
            )
            .into_bytes(),
        );
        objects.push(stream("", pen.body.as_bytes()));
    }
    Ok(assemble(&objects))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Image;
    use crate::pdf::{lines, pages, render};
    use crate::raster::Binarize;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
        Path::rect(Rect::new(pt(x, y), pt(x + w, y + h)))
    }
    /// 線だけの部品を、書いた座標のまま置く。
    fn drawing(paths: Vec<Path>) -> (Doc, Vec<Id>) {
        let mut d = Doc::new((3000.0, 2000.0));
        let id = d
            .add_lines("型", paths.into_iter().map(|p| (p, true)).collect(), true)
            .unwrap();
        (d, vec![id])
    }
    fn laid(d: &Doc, ids: &[Id], mut o: Print) -> Print {
        o.sheets = arrange(&content(d, ids, &o), &o).unwrap();
        o
    }
    fn bare() -> Print {
        Print {
            number: false,
            frame: false,
            cross: false,
            ruler: false,
            ..Print::default()
        }
    }
    fn pdf(d: &Doc, ids: &[Id], o: &Print) -> Vec<u8> {
        write(d, ids, o, &Material::plain()).unwrap()
    }
    fn sizes(paths: &[(Path, bool)]) -> Vec<(f64, f64)> {
        paths
            .iter()
            .filter_map(|p| p.0.bounds())
            .map(|b| (b.w(), b.h()))
            .collect()
    }
    fn count(bytes: &[u8], o: &Print) -> usize {
        (0..o.sheets.len())
            .map(|i| lines(bytes, i).unwrap().paths.len())
            .sum()
    }

    #[test]
    fn 一枚に収まる形は_向きと大きさの合う紙_1_枚になる() {
        for (w, h, paper) in [
            (200.0, 280.0, (210.0, 297.0)),
            (280.0, 190.0, (297.0, 210.0)),
            (390.0, 270.0, (420.0, 297.0)),
        ] {
            let (d, ids) = drawing(vec![rect(50.0, 60.0, w, h)]);
            let o = laid(
                &d,
                &ids,
                Print {
                    kind: Paper::Auto,
                    ..Print::default()
                },
            );
            let got: Vec<_> = o.sheets.iter().map(|s| s.paper).collect();
            assert_eq!(got, [paper], "{w} × {h}");
            assert!(missing(&content(&d, &ids, &o), &o).is_empty());
        }
        let (d, ids) = drawing(vec![rect(0.0, 0.0, 390.0, 270.0)]);
        let o = laid(
            &d,
            &ids,
            Print {
                kind: Paper::A4,
                ..Print::default()
            },
        );
        assert!(o.sheets.len() > 1);
        assert!(o.sheets.iter().all(|s| s.paper.0.max(s.paper.1) == 297.0));
    }

    #[test]
    fn 大きい形を分けても_漏れがなく_重ね幅を保つ() {
        let (d, ids) = drawing(vec![rect(100.0, 100.0, 1800.0, 1200.0)]);
        let o = laid(
            &d,
            &ids,
            Print {
                kind: Paper::A4,
                ..Print::default()
            },
        );
        let c = content(&d, &ids, &o);
        assert!(o.sheets.len() > 1 && o.sheets.len() <= MAX_SHEETS);
        assert!(missing(&c, &o).area().abs() < 0.01);
        assert_eq!(narrow(&o), []);
        let r: Vec<Rect> = o.sheets.iter().map(|s| s.printable(o.margin)).collect();
        for a in &r {
            for b in &r {
                let (_, w, h) = shared(*a, *b);
                if a != b && w > 0.0 && h > 0.0 {
                    assert!(w >= o.overlap - 1e-6 && h >= o.overlap - 1e-6, "{w} {h}");
                }
            }
        }
        // 並び順は、左上から右へ、次の段へ
        assert!(
            o.sheets
                .windows(2)
                .all(|w| (w[0].at.y, w[0].at.x) < (w[1].at.y, w[1].at.x))
        );
        // 紙を 1 枚消すと、漏れが分かる
        let mut less = o.clone();
        less.sheets.remove(0);
        let gap = missing(&c, &less);
        assert!(gap.area() > 10.0 && !gap.polygons().is_empty());
    }

    #[test]
    fn 中身の掛からない紙は作らない() {
        let l = Path::poly(
            [
                (0.0, 0.0),
                (1000.0, 0.0),
                (1000.0, 200.0),
                (200.0, 200.0),
                (200.0, 1000.0),
                (0.0, 1000.0),
            ]
            .map(|p| pt(p.0, p.1)),
            true,
        );
        let (d, ids) = drawing(vec![l]);
        let o = laid(&d, &ids, Print::default());
        let c = content(&d, &ids, &o);
        assert!(missing(&c, &o).is_empty());
        for s in &o.sheets {
            let r = s.printable(o.margin);
            assert!(c.overlap(&Region::from_polygons([r.corners().to_vec()])) > 0.0);
            assert!(r.min.x < 201.0 || r.min.y < 201.0, "欠けた角の紙 {r:?}");
        }
    }

    #[test]
    fn 元の外形には_切らない穴も入る() {
        let (d, ids) = drawing(vec![
            rect(0.0, 0.0, 100.0, 100.0),
            Path::circle(pt(50.0, 50.0), 10.0),
        ]);
        let o = Print {
            cut: false,
            outline: true,
            ..bare()
        };
        let o = laid(&d, &ids, o);
        assert_eq!(sizes(&lines(&pdf(&d, &ids, &o), 0).unwrap().paths).len(), 2);
    }

    #[test]
    fn 重なりの狭い組を知らせる() {
        let sheet = |x: f64| Sheet {
            at: pt(x, 0.0),
            paper: (210.0, 297.0),
        };
        let mut o = Print {
            sheets: vec![sheet(0.0), sheet(197.0)],
            ..Print::default()
        };
        let n = narrow(&o);
        assert_eq!((n.len(), n[0].a, n[0].b), (1, 0, 1));
        assert!((n[0].width - 3.0).abs() < 1e-9 && (n[0].area.w() - 3.0).abs() < 1e-9);
        o.sheets[1] = sheet(190.0);
        assert_eq!(narrow(&o), []);
    }

    #[test]
    fn 使えない条件は_日本語の理由を返す() {
        let (d, ids) = drawing(vec![rect(0.0, 0.0, 100.0, 100.0)]);
        let auto = Print {
            kind: Paper::Auto,
            ..Print::default()
        };
        let c = content(&d, &ids, &auto);
        let fails = |c: &Region, o: Print, word: &str| {
            let e = arrange(c, &o).unwrap_err();
            assert!(e.contains(word), "{e}");
        };
        fails(&Region::default(), auto.clone(), "ありません");
        let o = Print {
            overlap: 500.0,
            ..auto.clone()
        };
        fails(&c, o, "刷れる範囲");
        let o = Print {
            margin: 100.0,
            kind: Paper::A4,
            ..Print::default()
        };
        fails(&c, o, "刷れる範囲");
        let huge = Region::from_polygons([rect(0.0, 0.0, 30_000.0, 30_000.0)
            .v
            .iter()
            .map(|v| v.p)
            .collect()]);
        fails(&huge, auto, "500 枚");
        assert!(write(&d, &ids, &Print::default(), &Material::plain()).is_err());
    }

    #[test]
    fn 古い作業は開け_壊れた紙の値は断る() {
        let (d, _) = drawing(vec![rect(0.0, 0.0, 10.0, 10.0)]);
        let mut v = serde_json::to_value(&d).unwrap();
        v.as_object_mut().unwrap().remove("print").unwrap();
        let old: Doc = serde_json::from_value(v).unwrap();
        assert_eq!(old.print, Print::default());
        assert!(old.check().is_ok());
        let mut bad = old.clone();
        let sheet = Sheet {
            at: pt(0.0, 0.0),
            paper: (210.0, 297.0),
        };
        bad.print.sheets = vec![sheet; MAX_SHEETS + 1];
        assert!(bad.check().is_err());
        bad.print.sheets = vec![Sheet {
            paper: (0.0, 297.0),
            ..sheet
        }];
        assert!(bad.check().is_err());
        bad.print.sheets = vec![sheet];
        bad.print.overlap = f64::NAN;
        assert!(bad.check().is_err());
    }

    #[test]
    fn 書いた_pdf_は等倍で_円は曲線のまま() {
        let (d, ids) = drawing(vec![
            rect(20.0, 30.0, 100.0, 100.0),
            Path::circle(pt(160.0, 80.0), 25.0),
        ]);
        let o = laid(&d, &ids, bare());
        let f = pdf(&d, &ids, &o);
        let info = pages(&f).unwrap();
        assert_eq!(info.len(), o.sheets.len());
        for (i, s) in info.iter().zip(&o.sheets) {
            assert!((i.w_mm - s.paper.0).abs() < 0.01 && (i.h_mm - s.paper.1).abs() < 0.01);
        }
        let got = lines(&f, 0).unwrap().paths;
        let mut s = sizes(&got);
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(s.len(), 2);
        for ((w, h), want) in s.iter().zip([50.0, 100.0]) {
            assert!(
                (w - want).abs() < 0.05 && (h - want).abs() < 0.05,
                "{w} {h}"
            );
        }
        assert!(got.iter().any(|p| p.0.v.iter().any(|v| v.bulge != 0.0)));
        let text = String::from_utf8_lossy(&f);
        assert!(text.contains(" c\n") && text.contains("/PrintScaling /None"));
    }

    #[test]
    fn 番号_枠_十字_目盛りは_消せる() {
        let (d, ids) = drawing(vec![rect(0.0, 0.0, 500.0, 180.0)]);
        let all = laid(
            &d,
            &ids,
            Print {
                kind: Paper::Auto,
                ..Print::default()
            },
        );
        assert!(all.sheets.len() > 1);
        let full = count(&pdf(&d, &ids, &all), &all);
        let mut none = all.clone();
        (none.number, none.frame, none.cross, none.ruler) = (false, false, false, false);
        let least = count(&pdf(&d, &ids, &none), &none);
        let off: [fn(&mut Print); 4] = [
            |o| o.number = false,
            |o| o.frame = false,
            |o| o.cross = false,
            |o| o.ruler = false,
        ];
        for f in off {
            let mut o = all.clone();
            f(&mut o);
            let n = count(&pdf(&d, &ids, &o), &o);
            assert!(least < n && n < full, "{least} {n} {full}");
        }
        // 十字は、2 枚の紙で同じシート座標になる
        let marks = crosses_at(&all);
        assert!(marks.len() >= 4);
        for pair in marks.chunks(2) {
            assert!(pair[0].0 != pair[1].0 && pair[0].1 == pair[1].1);
            for (n, c) in pair {
                assert!(all.sheets[*n].printable(all.margin).contains(*c));
            }
        }
    }

    #[test]
    fn 分けたページの線を元の場所に戻すと_元の形になる() {
        let (d, ids) = drawing(vec![
            rect(100.0, 100.0, 800.0, 600.0),
            Path::circle(pt(500.0, 400.0), 200.0),
        ]);
        let o = laid(
            &d,
            &ids,
            Print {
                kind: Paper::Auto,
                ..bare()
            },
        );
        assert!(o.sheets.len() > 1);
        let f = pdf(&d, &ids, &o);
        let mut back = Vec::new();
        for (i, s) in o.sheets.iter().enumerate() {
            let area = s.printable(o.margin).grow(0.1);
            for (p, _) in lines(&f, i).unwrap().paths {
                back.extend(
                    trace(&p, 0.01)
                        .into_iter()
                        .map(|q| q + s.at)
                        .filter(|q| area.contains(*q)),
                );
            }
        }
        let b = Rect::of(back).unwrap();
        assert!(b.min.dist(pt(100.0, 100.0)) < 0.05, "{b:?}");
        assert!(b.max.dist(pt(900.0, 700.0)) < 0.05, "{b:?}");
    }

    #[test]
    fn 回転_反転_縦横別の倍率_補正_重ね幅_0_でも_紙の上の寸法が合う() {
        let (mut d, ids) = drawing(vec![
            rect(0.0, 0.0, 300.0, 200.0),
            Path::circle(pt(80.0, 70.0), 40.0),
        ]);
        // 穴もカット線にする
        std::sync::Arc::make_mut(&mut d.part_mut(ids[0]).unwrap().lines)
            .iter_mut()
            .for_each(|l| l.on = true);
        let m = Material {
            name: "補正".into(),
            x: 1.005,
            y: 0.995,
        };
        for (rot, flip_x, flip_y) in [
            (20.0, false, false),
            (90.0, true, false),
            (20.0, false, true),
        ] {
            let p = d.part_mut(ids[0]).unwrap();
            (p.rot, p.flip_x, p.flip_y) = (rot, flip_x, flip_y);
            p.own = Some((2.0, 0.7));
            p.pos = pt(700.0, 600.0);
            let pivot = p.pivot;
            // ソフトの変換を使わずに、紙の上の場所を計算する
            let place = |u: Pt| {
                let sign = |f: bool| if f { -1.0 } else { 1.0 };
                let v = pt(
                    (u.x - pivot.x) * 2.0 * sign(flip_x),
                    (u.y - pivot.y) * 0.7 * sign(flip_y),
                );
                let (sin, cos) = f64::to_radians(rot).sin_cos();
                let w = pt(v.x * cos - v.y * sin, v.x * sin + v.y * cos) + pt(700.0, 600.0);
                pt(w.x * m.x, w.y * m.y)
            };
            let mut want = Vec::new();
            for k in 0..100 {
                let t = k as f64 / 100.0;
                want.push(place(pt(300.0 * t, 0.0)));
                want.push(place(pt(300.0, 200.0 * t)));
                want.push(place(pt(300.0 - 300.0 * t, 200.0)));
                want.push(place(pt(0.0, 200.0 - 200.0 * t)));
                let (sin, cos) = (t * std::f64::consts::TAU).sin_cos();
                want.push(place(pt(80.0 + 40.0 * cos, 70.0 + 40.0 * sin)));
            }
            let mut o = Print {
                overlap: 0.0,
                kind: Paper::A4,
                ..bare()
            };
            let c = corrected(&content(&d, &ids, &o), &m);
            o.sheets = arrange(&c, &o).unwrap();
            assert!(missing(&c, &o).is_empty());
            let f = write(&d, &ids, &o, &m).unwrap();
            let pages: Vec<Vec<Path>> = (0..o.sheets.len())
                .map(|i| {
                    let paths = lines(&f, i).unwrap().paths;
                    paths.into_iter().map(|p| p.0).collect()
                })
                .collect();
            for q in want {
                let near = o.sheets.iter().zip(&pages).any(|(s, list)| {
                    s.printable(o.margin).grow(SLACK).contains(q)
                        && list.iter().any(|p| p.dist(q - s.at) < 0.05)
                });
                assert!(near, "{rot} {flip_x} {flip_y}: {q:?} が刷られない");
            }
        }
    }

    #[test]
    fn 目盛りは_補正を掛けても_ちょうど_100_mm() {
        let (d, ids) = drawing(vec![rect(20.0, 20.0, 100.0, 100.0)]);
        let m = Material {
            name: "試し".into(),
            x: 1.02,
            y: 0.98,
        };
        let mut o = Print {
            number: false,
            frame: false,
            cross: false,
            ..Print::default()
        };
        let c = corrected(&content(&d, &ids, &o), &m);
        o.sheets = arrange(&c, &o).unwrap();
        assert!(missing(&c, &o).is_empty());
        let f = write(&d, &ids, &o, &m).unwrap();
        let s = sizes(&lines(&f, 0).unwrap().paths);
        let has = |w: f64, h: f64| {
            s.iter()
                .any(|v| (v.0 - w).abs() < 0.02 && (v.1 - h).abs() < 0.02)
        };
        assert!(has(102.0, 98.0), "{s:?}");
        assert!(has(100.0, 0.0), "{s:?}");
        // 目盛りは、下の重なり帯の十字より上にある
        let y = lines(&f, 0)
            .unwrap()
            .paths
            .iter()
            .filter_map(|p| p.0.bounds())
            .find(|b| (b.w() - 100.0).abs() < 0.02 && b.h() < 0.02)
            .unwrap()
            .max
            .y;
        let area = o.sheets[0].printable(o.margin);
        assert!(area.max.y - o.sheets[0].at.y - y >= o.overlap + 3.9);
    }

    /// 左上の 4 分の 1 だけが濃い、400 × 200 画素の画像。1 画素 0.5 mm。
    fn pictured() -> (Doc, Vec<Id>) {
        let px: Vec<u8> = (0..400 * 200)
            .flat_map(|i| {
                let g = if i % 400 < 200 && i / 400 < 100 {
                    100
                } else {
                    230
                };
                [g, g, g, 255]
            })
            .collect();
        let pic = Picture::from_bytes(400, 200, &px).unwrap();
        let mut d = Doc::new((3000.0, 2000.0));
        let image = Image::new(vec![], pic, Default::default(), Binarize::default());
        let (_, id) = d.add_image("写真", image, Some(0.5));
        d.part_mut(id).unwrap().pos = pt(150.0, 150.0);
        (d, vec![id])
    }

    #[test]
    fn 部品ごとに設定が違うと_2_値化後の画像は_分けて入れる() {
        let (mut d, mut ids) = pictured();
        let copy = d.duplicate(ids[0]).unwrap();
        d.part_mut(copy).unwrap().pos = pt(150.0, 150.0);
        ids.push(copy);
        let images = |d: &Doc| {
            let o = Print {
                picture: Shown::Binary,
                sheets: vec![Sheet {
                    at: pt(0.0, 0.0),
                    paper: (297.0, 420.0),
                }],
                ..bare()
            };
            let f = pdf(d, &ids, &o);
            f.windows(15).filter(|w| w == b"/Subtype /Image").count()
        };
        assert_eq!(images(&d), 1);
        d.part_mut(copy).unwrap().bin = Some(std::sync::Arc::new(Binarize {
            invert: true,
            ..Binarize::default()
        }));
        assert_eq!(images(&d), 2);
    }

    #[test]
    fn 画像は_向きと位置が合い_2_値と元の画像を選べる() {
        let (mut d, ids) = pictured();
        for (turn, flip) in [(0.0, false), (90.0, false), (0.0, true)] {
            let p = d.part_mut(ids[0]).unwrap();
            (p.rot, p.flip_x) = (turn, flip);
            for shown in [Shown::Original, Shown::Binary, Shown::None] {
                let mut o = Print {
                    picture: shown,
                    cut: false,
                    label: false,
                    ..bare()
                };
                // 画像なしでも、同じ紙に刷って比べる
                o.sheets = vec![Sheet {
                    at: pt(0.0, 0.0),
                    paper: (297.0, 420.0),
                }];
                let f = pdf(&d, &ids, &o);
                let (page, mm) = render(&f, 0, 50.0).unwrap();
                let to = d.to_sheet(d.part(ids[0]).unwrap());
                let gray = |x: f64, y: f64| {
                    let at = to.apply(pt(x, y));
                    page.px()[(at.y / mm) as usize * page.w() as usize + (at.x / mm) as usize][0]
                };
                let (dark, light) = (gray(100.0, 50.0), gray(300.0, 150.0));
                let ok = match shown {
                    Shown::Original => dark.abs_diff(100) < 8 && light.abs_diff(230) < 8,
                    Shown::Binary => dark < 20 && light > 235,
                    Shown::None => dark > 250 && light > 250,
                };
                assert!(ok, "{shown:?} {turn} {flip}: {dark} {light}");
                assert!(gray(-20.0, 100.0) > 250, "画像の外は白い");
            }
        }
    }

    #[test]
    fn 二枚に分けても_画像の埋め込みは_1_つ() {
        let (mut d, ids) = pictured();
        d.part_mut(ids[0]).unwrap().pos = pt(300.0, 150.0);
        let copy = d.duplicate(ids[0]).unwrap();
        let ids = [ids[0], copy];
        let o = laid(
            &d,
            &ids,
            Print {
                picture: Shown::Original,
                kind: Paper::A4,
                ..bare()
            },
        );
        assert!(o.sheets.len() > 1);
        let f = pdf(&d, &ids, &o);
        let n = f.windows(15).filter(|w| w == b"/Subtype /Image").count();
        assert_eq!(n, 1);
        assert!(pages(&f).unwrap().iter().all(|p| p.images.len() <= 2));
    }

    #[test]
    #[ignore = "速さを測り、ほかのソフトで読むための見本を書き出す"]
    fn 見本の_pdf_を書き出して速さを測る() {
        let px: Vec<u8> = (0..4000 * 3000u32)
            .flat_map(|i| {
                let g = (i % 4000 / 16 + i / 4000 / 16) as u8;
                [g, g, g, 255]
            })
            .collect();
        let pic = Picture::from_bytes(4000, 3000, &px).unwrap();
        let mut d = Doc::new((3000.0, 2000.0));
        let image = Image::new(vec![], pic, Default::default(), Binarize::default());
        // 1080 × 810 mm は A4 で 20 枚
        let (_, id) = d.add_image("写真", image, Some(0.27));
        d.part_mut(id).unwrap().pos = pt(700.0, 500.0);
        d.add_line(id, &rect(200.0, 150.0, 1000.0, 700.0));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        for (name, shown) in [("original", Shown::Original), ("binary", Shown::Binary)] {
            let o = Print {
                picture: shown,
                kind: Paper::A4,
                ..Print::default()
            };
            let t = std::time::Instant::now();
            let o = laid(&d, &[id], o);
            let arranged = t.elapsed();
            let f = pdf(&d, &[id], &o);
            println!(
                "{name}: {} 枚、並べる {arranged:?}、全体 {:?}、{} KB",
                o.sheets.len(),
                t.elapsed(),
                f.len() / 1024
            );
            std::fs::write(dir.join(format!("print-{name}.pdf")), f).unwrap();
        }
    }
    #[test]
    fn 初めは_元の画像を_幅_850_mm_のロール紙に刷る() {
        let o = Print::default();
        assert_eq!(o.kind, Paper::Roll(850.0));
        assert_eq!(o.picture, Shown::Original);
        assert!(o.cut && !o.outline);
    }

    #[test]
    fn a4_と_a3_は_枚数も余りも同じなら横にする() {
        for (kind, paper) in [
            (Paper::Auto, (297.0, 210.0)),
            (Paper::A4, (297.0, 210.0)),
            (Paper::A3, (420.0, 297.0)),
        ] {
            let (d, ids) = drawing(vec![rect(0.0, 0.0, 100.0, 100.0)]);
            let o = laid(
                &d,
                &ids,
                Print {
                    kind,
                    ..Print::default()
                },
            );
            let got: Vec<_> = o.sheets.iter().map(|s| s.paper).collect();
            assert_eq!(got, [paper], "{kind:?}");
        }
    }

    fn roll(w: f64) -> Print {
        Print {
            kind: Paper::Roll(w),
            label: false,
            ..Print::default()
        }
    }
    fn papers(o: &Print) -> Vec<(f64, f64)> {
        o.sheets.iter().map(|s| s.paper).collect()
    }
    fn covers(d: &Doc, ids: &[Id], o: &Print) {
        let gap = missing(&content(d, ids, o), o);
        assert!(gap.area() < 0.01, "漏れ {}", gap.area());
        assert_eq!(narrow(o), []);
    }

    #[test]
    fn ロールに収まる中身は_1_枚で_長さは中身と余白になる() {
        let (d, ids) = drawing(vec![rect(50.0, 60.0, 100.0, 100.0)]);
        let o = laid(&d, &ids, roll(850.0));
        // 線の太り 1 mm と、両端の余白 5 mm
        assert_eq!(papers(&o), [(850.0, 111.0)]);
        covers(&d, &ids, &o);
        let c = content(&d, &ids, &o).bounds().unwrap().center();
        assert!(o.sheets[0].rect().center().dist(c) < 1e-6);
    }

    #[test]
    fn 幅の広い中身は_横に流して_1_枚にする() {
        let (d, ids) = drawing(vec![rect(0.0, 0.0, 1000.0, 200.0)]);
        let o = laid(&d, &ids, roll(850.0));
        assert_eq!(papers(&o), [(1011.0, 850.0)]);
        covers(&d, &ids, &o);
    }

    #[test]
    fn ロールに入らなければ_枚数の少ない向きの帯に分ける() {
        for (w, h, paper) in [
            (2000.0, 1500.0, (2011.0, 850.0)),
            (1500.0, 2000.0, (850.0, 2011.0)),
        ] {
            let (d, ids) = drawing(vec![rect(100.0, 100.0, w, h)]);
            let o = laid(&d, &ids, roll(850.0));
            assert_eq!(papers(&o), [paper, paper], "{w} × {h}");
            covers(&d, &ids, &o);
        }
    }

    #[test]
    fn 帯は_それぞれ中身のある長さに詰める() {
        // 縦に長い腕と、横に短い腕
        let l = Path::poly(
            [
                (0.0, 0.0),
                (1500.0, 0.0),
                (1500.0, 200.0),
                (200.0, 200.0),
                (200.0, 3000.0),
                (0.0, 3000.0),
            ]
            .map(|p| pt(p.0, p.1)),
            true,
        );
        let (d, ids) = drawing(vec![l]);
        let o = laid(&d, &ids, roll(850.0));
        assert_eq!(papers(&o), [(850.0, 3011.0), (850.0, 211.0)]);
        covers(&d, &ids, &o);
    }

    #[test]
    fn 離れた部品の間は_重なりの注意を出さない() {
        let (d, ids) = drawing(vec![
            rect(0.0, 0.0, 700.0, 2000.0),
            rect(1000.0, 1999.0, 500.0, 900.0),
        ]);
        let o = laid(&d, &ids, roll(850.0));
        covers(&d, &ids, &o);
    }

    #[test]
    fn 紙の上限を超える長さは_重ねて分ける() {
        let (d, ids) = drawing(vec![rect(0.0, 0.0, 500.0, 12_000.0)]);
        let o = laid(&d, &ids, roll(850.0));
        assert_eq!(o.sheets.len(), 3);
        assert!(
            o.sheets
                .iter()
                .all(|s| s.paper.0 == 850.0 && s.paper.1 <= 5000.0)
        );
        covers(&d, &ids, &o);
        let f = pdf(&d, &ids, &o);
        for p in pages(&f).unwrap() {
            assert!((p.w_mm - 850.0).abs() < 0.01 && p.h_mm <= 5000.01, "{p:?}");
        }
    }

    #[test]
    fn 塗りつぶされた帯の中ほどの紙も_抜けない() {
        // 線のない画像だと、中ほどの紙には縁が掛からない
        let poly = vec![
            pt(0.0, 0.0),
            pt(700.0, 0.0),
            pt(700.0, 16_000.0),
            pt(0.0, 16_000.0),
        ];
        let c = Region::from_polygons([poly]);
        let mut o = roll(850.0);
        o.sheets = arrange(&c, &o).unwrap();
        assert_eq!(o.sheets.len(), 4);
        assert!(missing(&c, &o).area() < 0.01);
    }

    #[test]
    fn 横に流した帯の_pdf_は_開くと幅がロールの幅で_等倍() {
        let (d, ids) = drawing(vec![
            rect(0.0, 0.0, 1000.0, 200.0),
            rect(100.0, 250.0, 100.0, 100.0),
        ]);
        let o = laid(&d, &ids, roll(850.0));
        assert_eq!(papers(&o), [(1011.0, 850.0)]);
        let f = pdf(&d, &ids, &o);
        assert!(String::from_utf8_lossy(&f).contains("/Rotate 90"));
        let p = &pages(&f).unwrap()[0];
        assert!(
            (p.w_mm - 850.0).abs() < 0.01 && (p.h_mm - 1011.0).abs() < 0.01,
            "{p:?}"
        );
        let got = lines(&f, 0).unwrap().paths;
        assert!(
            sizes(&got)
                .iter()
                .any(|s| (s.0 - 100.0).abs() < 0.05 && (s.1 - 100.0).abs() < 0.05),
            "{:?}",
            sizes(&got)
        );
        // 縦に流すページは、回さない
        let (d, ids) = drawing(vec![rect(0.0, 0.0, 100.0, 100.0)]);
        let o = laid(&d, &ids, roll(850.0));
        let f = pdf(&d, &ids, &o);
        assert!(!String::from_utf8_lossy(&f).contains("/Rotate"));
        assert!((pages(&f).unwrap()[0].w_mm - 850.0).abs() < 0.01);
    }

    #[test]
    fn 短いロール紙でも_目盛りが入る長さにする() {
        let (d, ids) = drawing(vec![rect(0.0, 0.0, 60.0, 700.0)]);
        let o = laid(&d, &ids, roll(850.0));
        assert_eq!(papers(&o), [(120.0, 850.0)]);
        let off = laid(
            &d,
            &ids,
            Print {
                ruler: false,
                ..roll(850.0)
            },
        );
        assert_eq!(papers(&off), [(71.0, 850.0)]);
    }

    #[test]
    fn ロールの幅は_100_から_5000_mm() {
        for w in [99.0, 5001.0, f64::NAN] {
            let why = roll(w).check().unwrap_err();
            assert!(why.contains("ロールの幅"), "{why}");
        }
        for w in [100.0, 5000.0] {
            assert!(roll(w).check().is_ok());
        }
        let (d, _) = drawing(vec![rect(0.0, 0.0, 10.0, 10.0)]);
        let mut d = d;
        d.print.kind = Paper::Roll(600.0);
        let again: Doc = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(again.print, d.print);
        // ロール紙のない版で保存した作業
        let old: Print = serde_json::from_str(r#"{"kind":"Auto","picture":"None"}"#).unwrap();
        assert_eq!((old.kind, old.picture), (Paper::Auto, Shown::None));
    }

    #[test]
    fn 画像だけの設定では_線を入れない() {
        let (d, ids) = pictured();
        let o = laid(
            &d,
            &ids,
            Print {
                cut: false,
                ..bare()
            },
        );
        let o = Print { label: false, ..o };
        let f = pdf(&d, &ids, &o);
        assert_eq!(count(&f, &o), 0);
        assert!(!pages(&f).unwrap()[0].images.is_empty());
        covers(&d, &ids, &o);
    }

    #[test]
    fn 画像だけのロール紙は_画像の端を欠かさない() {
        let (d, ids) = pictured();
        let o = laid(
            &d,
            &ids,
            Print {
                cut: false,
                ..roll(850.0)
            },
        );
        assert_eq!(papers(&o), [(850.0, 110.0)]);
    }

    #[test]
    fn 切り抜いた後の元の写真は_二重に刷らない() {
        let (mut d, ids) = pictured();
        let origin = ids[0];
        let at = d.to_sheet(d.part(origin).unwrap());
        let area = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
            .map(|p| at.apply(pt(p.0, p.1)));
        let cut = d.crop(origin, &area).unwrap();
        assert!(d.part(origin).unwrap().origin);
        let names = |parts: &[Id], o: &Print| -> Vec<Id> {
            chosen(&d, parts, o).iter().map(|p| p.id).collect()
        };
        let all = Print {
            all: true,
            ..Print::default()
        };
        assert_eq!(names(&[], &all), [cut]);
        let some = Print::default();
        assert_eq!(names(&[origin, cut], &some), [cut]);
        assert_eq!(names(&[origin], &some), [origin]);
    }
}
