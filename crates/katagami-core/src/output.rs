//! 点検と DXF の出力。ここから先は、上が y の正の向き (DXF と同じ) で扱う。

use crate::cut::{Pieces, Region, split};
use crate::doc::{Doc, Id, LineKind, Part, depths_of};
use crate::dxf::{Layer, write};
use crate::fit::{deviation, drop_short};
use crate::geom::{Affine, Path, Pt, Rect, pt};
use crate::label::Font;
use crate::store::Material;
use crate::text::{self, TextKind};
use std::sync::OnceLock;

/// 短い線をまとめるときに許すずれ (mm)。図面や数値で書いた線は、寸法の目標 ±0.05 mm を守る
const JOIN_LIMIT: f64 = 0.05;
/// 写真から取った線の目標は ±0.3 mm なので、少し大きく動かしてでも短い線をなくす
const JOIN_LIMIT_PHOTO: f64 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// 直すまで出力できない
    Stop,
    /// 確かめたうえで出力できる
    Warn,
}

#[derive(Clone, Debug)]
pub struct Issue {
    pub level: Level,
    pub text: String,
    /// シートの上の場所 (mm、下が y の正)
    pub at: Option<Pt>,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// 空なら全部
    pub parts: Vec<Id>,
    /// 機械が切れる範囲 (幅、高さ)
    pub range: (f64, f64),
    /// これより短い線を作らない
    pub min_len: f64,
    pub material: Material,
}

/// 書き出す 1 ファイル分。
#[derive(Clone, Debug)]
pub struct Sheet {
    /// ファイル名の後ろに付ける文字 (例: _1of2)
    pub suffix: String,
    pub shapes: Vec<(Layer, Path)>,
}

#[derive(Clone, Debug, Default)]
pub struct Job {
    pub sheets: Vec<Sheet>,
    pub issues: Vec<Issue>,
    /// つないだ後に測る場所と、正しい寸法 (部品の名前, 場所, mm)
    pub checks: Vec<(String, String, f64)>,
}

impl Job {
    pub fn blocked(&self) -> bool {
        self.issues.iter().any(|i| i.level == Level::Stop)
    }
}

/// 下が y の正のシートから、上が y の正の DXF へ。
fn flip(sheet_h: f64) -> Affine {
    Affine {
        d: -1.0,
        f: sheet_h,
        ..Affine::IDENTITY
    }
}

fn font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(Font::system).as_ref()
}

/// 部品の線を、上が y の正の座標で返す。
pub fn final_lines(doc: &Doc, p: &Part) -> Vec<(Layer, Path)> {
    let m = p.placement().then(&flip(doc.sheet.1));
    doc.finished(p)
        .into_iter()
        .map(|c| {
            let layer = match c.kind {
                LineKind::Outer => Layer::Outer,
                LineKind::Hole => Layer::Hole,
                LineKind::Slit => Layer::Slit,
            };
            (layer, c.path.transform(&m, 0.01))
        })
        .collect()
}

fn region_of(lines: &[(Layer, Path)]) -> Region {
    Region::new(lines.iter().map(|(l, p)| (p, *l == Layer::Hole)))
}

/// `inner` の形が、丸ごと `outer` の中にあるか。
fn covered(inner: &Region, outer: &Region) -> bool {
    inner.overlap(outer) >= inner.area() - 0.1
}

fn is_cut_text(p: &Part) -> bool {
    p.text.as_ref().is_some_and(|t| t.kind == TextKind::Cut)
}

/// 載せた切る文字のうち、丸ごと部品の中にあるもの。分割するときは、部品の穴として一緒に分ける。
fn carried<'a>(doc: &'a Doc, p: &Part) -> Vec<(&'a Part, Vec<(Layer, Path)>)> {
    let own = region_of(&final_lines(doc, p));
    doc.parts
        .iter()
        .filter(|t| t.host() == Some(p.id) && is_cut_text(t))
        .map(|t| (t, final_lines(doc, t)))
        .filter(|(_, lines)| covered(&region_of(lines), &own))
        .collect()
}

/// 部品を分割した結果 (上が y の正)。分割していなければ None。
pub fn pieces(
    doc: &Doc,
    p: &Part,
    range: (f64, f64),
    scale: (f64, f64),
) -> Option<Result<Pieces, String>> {
    let s = p.split.as_ref()?;
    let mut lines = final_lines(doc, p);
    for (_, text) in carried(doc, p) {
        // 文字の外側は穴、内側は落ちる島になる
        lines.extend(text.into_iter().map(|(l, path)| match l {
            Layer::Hole => (Layer::Outer, path),
            _ => (Layer::Hole, path),
        }));
    }
    let cut = split(&region_of(&lines), s, range, scale);
    Some(cut.map(|mut r| {
        for piece in &mut r.list {
            // 切り込みは、片の材料の上にある所だけを入れる。重ねる所は、両方の片に入る
            let body = region_of(&piece.lines);
            let own = lines.iter().filter(|l| l.0 == Layer::Slit);
            // つなぎ目で残った、機械が読み飛ばすほど短い切れ端は入れない
            let own = own.flat_map(|l| {
                let least = l.1.length().min(CRUMB);
                let cut = body.clip_line(&l.1).into_iter();
                cut.filter(move |c| c.length() >= least - 1e-6)
            });
            piece.lines.extend(own.map(|p| (Layer::Slit, p)));
        }
        r
    }))
}

/// 切り込みを分けたときに、捨てる切れ端の長さ (mm)
const CRUMB: f64 = 0.5;

/// 切る順にする。外形を先に切ると材料が動くので、印、切り込み、内側の線、外側の線の順。
fn in_order(shapes: &mut [(Layer, Path)]) {
    let depth = depths_of(shapes.iter().map(|s| &s.1));
    let mut list: Vec<_> = shapes.iter().cloned().zip(depth).collect();
    list.sort_by_key(|((layer, _), depth)| match layer {
        Layer::Mark | Layer::Label => (0, 0),
        Layer::Slit => (1, 0),
        _ => (2, usize::MAX - depth),
    });
    for (to, (from, _)) in shapes.iter_mut().zip(list) {
        *to = from;
    }
}

/// 名札の線 (上が y の正)。戻り値の 2 つめは、フォントに無い文字。
pub fn label_lines(
    doc: &Doc,
    p: &Part,
    piece: Option<(usize, usize)>,
    center: Option<Pt>,
) -> (Vec<Path>, String) {
    let (Some(l), Some(f)) = (&p.label, font()) else {
        return (vec![], String::new());
    };
    // 空なら、部品の名前を書く
    let text = if l.text.trim().is_empty() {
        &p.name
    } else {
        &l.text
    };
    let mut rows = vec![text.clone()];
    if let Some((i, n)) = piece {
        rows.push(format!("{i}/{n}"));
    }
    if l.direction {
        rows.push("↑上 (表)".into());
    }
    rows.retain(|r| !r.trim().is_empty());
    // 部品を反転しても、文字は裏返さない
    let c = center.unwrap_or_else(|| {
        // 外形の中心。外形が無ければ、画像 (切り抜いた範囲) の中心
        let of = doc
            .outline_box(p)
            .or_else(|| doc.picture_box(p))
            .or_else(|| doc.extent(p));
        let middle = of.map_or(p.pos, |b| doc.to_sheet(p).apply(b.center()));
        flip(doc.sheet.1).apply(middle + l.at)
    });
    let step = l.height * 1.4;
    let top = c.y + step * (rows.len() as f64 - 1.0) / 2.0 - l.height * 0.4;
    let (mut out, mut missing) = (vec![], String::new());
    for (i, r) in rows.iter().enumerate() {
        let (paths, w, miss) = f.outline(r, l.height);
        missing += &miss;
        let m = Affine::translate(pt(c.x - w / 2.0, top - step * i as f64));
        out.extend(paths.iter().map(|p| p.transform(&m, 0.01)));
    }
    (out, missing)
}

/// 名札の下に敷く四角。写真の上でも読めるようにする。
pub fn label_back(lines: &[Path]) -> Option<Path> {
    let b = lines.iter().filter_map(Path::bounds).reduce(Rect::union)?;
    Some(Path::rect(b.grow(1.0)))
}

/// 点検して、書き出す中身を作る。
pub fn prepare(doc: &Doc, o: &Options) -> Job {
    let mut job = Job::default();
    let up = flip(doc.sheet.1);
    let down = |p: Pt| up.apply(p); // 同じ反転をもう一度掛けると元に戻る
    let mut add = |level, text: String, at: Option<Pt>| job.issues.push(Issue { level, text, at });
    // 選んだ部品に載せた文字も、一緒に出す
    let wanted = |p: &Part| {
        o.parts.is_empty()
            || o.parts.contains(&p.id)
            || p.host().is_some_and(|h| o.parts.contains(&h))
    };
    let mut parts: Vec<&Part> = doc
        .parts
        .iter()
        .filter(|p| wanted(p))
        .filter(|p| p.lines.iter().any(|l| l.on))
        .collect();
    if parts.is_empty() {
        add(
            Level::Stop,
            "カット線がありません。「カット線」で外形を認識するか、枠を書いてください。".into(),
            None,
        );
        return job;
    }
    // 認識し忘れた部品が、黙って抜けないようにする
    for p in doc.parts.iter().filter(|p| wanted(p)) {
        if !p.origin && !p.is_print_text() && !p.lines.iter().any(|l| l.on) {
            add(
                Level::Warn,
                format!("「{}」にはカット線がないので、DXF に入りません。", p.name),
                Some(p.pos),
            );
        }
    }
    let undecided: Vec<&&Part> = parts.iter().filter(|p| !doc.decided(p)).collect();
    if !undecided.is_empty() {
        for p in undecided {
            add(
                Level::Stop,
                format!(
                    "「{}」の実寸が決まっていません。「切り抜き・配置」で長さを mm で入れてください。",
                    p.name
                ),
                Some(p.pos),
            );
        }
        return job;
    }
    let hollow: Vec<(String, Pt)> = parts
        .iter()
        .filter(|p| is_cut_text(p))
        .filter_map(|p| Some((text::hollow(&p.text.as_ref()?.body), p.pos)))
        .filter(|h| !h.0.is_empty())
        .collect();
    let mut chars = String::new();
    for c in hollow.iter().flat_map(|h| h.0.chars()) {
        if !chars.contains(c) {
            chars.push(c);
        }
    }
    if let Some((_, at)) = hollow.first() {
        let list: Vec<String> = chars.chars().map(String::from).collect();
        let list = list.join("・");
        add(
            Level::Warn,
            format!("文字「{list}」の内側は、切ると落ちます。"),
            Some(*at),
        );
    }
    // 分割する部品の中の文字は、部品の片に含めるので、単独では出さない
    let fused: Vec<Id> = parts
        .iter()
        .filter(|p| p.split.is_some())
        .flat_map(|p| carried(doc, p))
        .map(|t| t.0.id)
        .collect();
    parts.retain(|p| !fused.contains(&p.id));
    let scale = (o.material.x, o.material.y);
    let adjust = Affine::scale(scale.0, scale.1);
    let range = Rect::new(pt(0.0, 0.0), pt(o.range.0, o.range.1));
    let splits = parts.iter().filter(|p| p.split.is_some()).count();
    let mut together: Vec<(Layer, Path)> = Vec::new();
    let mut sheets = Vec::new();
    let mut checks = Vec::new();
    let mut regions: Vec<(&Part, Region, Rect)> = Vec::new();
    let mut used = std::collections::HashSet::new();
    for p in &parts {
        let lines = final_lines(doc, p);
        let limit = if doc.picture(p).is_some() {
            JOIN_LIMIT_PHOTO
        } else {
            JOIN_LIMIT
        };
        inspect(p, doc, &lines, &down, &mut add);
        let region = region_of(&lines);
        if let Some(b) = region.bounds() {
            for (q, r, rb) in &regions {
                // 型紙の中に収まる切る文字は、重ねて置くのが正しい
                let inside =
                    is_cut_text(p) && covered(&region, r) || is_cut_text(q) && covered(r, &region);
                if b.touches(rb) && !inside {
                    let a = region.overlap(r);
                    if a > 0.01 {
                        add(
                            Level::Warn,
                            format!(
                                "「{}」と「{}」が重なっています（{a:.1} mm²）。離して置いてください。",
                                q.name, p.name
                            ),
                            Some(down(b.center())),
                        );
                    }
                }
            }
            regions.push((p, region, b));
        }
        let wants_label = p.label.as_ref().is_some_and(|l| l.output);
        let missing = std::cell::RefCell::new(String::new());
        let label = |piece, center| {
            if !wants_label {
                return vec![];
            }
            let (paths, miss) = label_lines(doc, p, piece, center);
            *missing.borrow_mut() = miss;
            paths
        };
        match pieces(doc, p, o.range, scale) {
            Some(Ok(r)) => {
                // 片は閉じた形から作るので、閉じていない線は入らない
                let open: Vec<&Path> = lines
                    .iter()
                    .filter(|l| l.0 != Layer::Slit && !l.1.closed)
                    .map(|l| &l.1)
                    .collect();
                if let Some(first) = open.first() {
                    add(
                        Level::Warn,
                        format!(
                            "「{}」の閉じていない線 {} 本は、分けた DXF には入りません。線を閉じるか、切り込みにしてください。",
                            p.name,
                            open.len()
                        ),
                        Some(down(first.v[0].p)),
                    );
                }
                let n = r.list.len();
                // 分けるファイルの名前は部品ごと。同じ名前の部品があると上書きし合うので、番号を足す
                let own = (splits > 1 || parts.len() > 1).then(|| {
                    let base = safe_name(&p.name);
                    let mut name = base.clone();
                    let mut k = 1;
                    while !used.insert(name.to_lowercase()) {
                        k += 1;
                        name = format!("{base}_{k}");
                    }
                    format!("_{name}")
                });
                let name = own.unwrap_or_default();
                for piece in &r.list {
                    let mut shapes = piece.lines.clone();
                    // 名札は片の中の、材料がある所に書く
                    let spot = inside_of(
                        &region_of(
                            &piece
                                .lines
                                .iter()
                                .filter(|l| l.0 != Layer::Mark)
                                .cloned()
                                .collect::<Vec<_>>(),
                        ),
                        piece.bounds,
                    );
                    shapes.extend(
                        label(Some((piece.no, n)), Some(spot))
                            .into_iter()
                            .map(|p| (Layer::Label, p)),
                    );
                    let to_origin = Affine::translate(piece.bounds.min * -1.0).then(&adjust);
                    let mut shapes: Vec<_> = shapes
                        .iter()
                        .map(|(l, p)| (*l, p.transform(&to_origin, 0.01)))
                        .collect();
                    // 片のファイルは原点へ動かしてあるので、元の場所へ戻して示す
                    let back = to_origin.inverse().unwrap_or(Affine::IDENTITY);
                    let who = format!("「{}」の {} 枚目", p.name, piece.no);
                    no_short(
                        &mut shapes,
                        o.min_len,
                        limit,
                        (&who, false),
                        &|q| down(back.apply(q)),
                        &mut add,
                    );
                    sheets.push(Sheet {
                        suffix: format!("{name}_{}of{n}", piece.no),
                        shapes,
                    });
                }
                for (text, at) in r.warnings {
                    add(
                        Level::Warn,
                        format!("「{}」 {text}", p.name),
                        Some(down(at)),
                    );
                }
                checks.extend(r.checks.into_iter().map(|(t, v)| (p.name.clone(), t, v)));
            }
            Some(Err(e)) => add(
                Level::Stop,
                format!("「{}」を分割できません。{e}", p.name),
                Some(p.pos),
            ),
            None => {
                let mut shapes: Vec<_> = lines
                    .iter()
                    .map(|(l, p)| (*l, p.transform(&adjust, 0.01)))
                    .collect();
                shapes.extend(
                    label(None, None)
                        .into_iter()
                        .map(|p| (Layer::Label, p.transform(&adjust, 0.01))),
                );
                no_short(
                    &mut shapes,
                    o.min_len,
                    limit,
                    (&format!("「{}」", p.name), p.text.is_some()),
                    &down,
                    &mut add,
                );
                together.extend(shapes);
                if let Some(b) = lines
                    .iter()
                    .filter_map(|l| l.1.transform(&adjust, 0.01).bounds())
                    .reduce(Rect::union)
                    && !range.grow(1e-6).contains_rect(&b)
                {
                    let over = if b.w() > range.w() + 1e-6 || b.h() > range.h() + 1e-6 {
                        "カット範囲より大きいので、分割するか、機械の設定を確かめてください。"
                    } else {
                        "「切り抜き・配置」で、緑の枠の中へ動かしてください。"
                    };
                    add(
                        Level::Warn,
                        format!(
                            "「{}」がカット範囲（{:.0} × {:.0} mm）からはみ出しています。{over}",
                            p.name, o.range.0, o.range.1
                        ),
                        Some(down(b.center())),
                    );
                }
            }
        }
        let missing = missing.into_inner();
        if !missing.is_empty() {
            add(
                Level::Warn,
                format!("名札の「{missing}」は、使えるフォントに無い文字なので書けません。"),
                Some(p.pos),
            );
        }
    }
    if !together.is_empty() {
        sheets.insert(
            0,
            Sheet {
                suffix: String::new(),
                shapes: together,
            },
        );
    }
    for s in &mut sheets {
        in_order(&mut s.shapes);
    }
    job.sheets = sheets;
    job.checks = checks;
    job
}

/// 短すぎる線を、形を大きく変えない範囲でなくす。残った分は知らせる。
fn no_short(
    shapes: &mut [(Layer, Path)],
    min: f64,
    limit: f64,
    (who, text): (&str, bool),
    down: &dyn Fn(Pt) -> Pt,
    add: &mut dyn FnMut(Level, String, Option<Pt>),
) {
    let (mut cut, mut name) = ((0, None), (0, None));
    for (layer, path) in shapes {
        // 続けてまとめると、ずれが積み重なることがある。最後に元の線と比べ、超えたら控えめにやり直す
        let run = |limit: f64| {
            let tries = [1.0, 0.5, 0.2]
                .into_iter()
                .map(|k| drop_short(path, min, limit * k));
            let safe = |t: &(Path, usize, f64)| deviation(path, &t.0) <= limit * 1.02;
            tries
                .into_iter()
                .find(safe)
                .unwrap_or_else(|| drop_short(path, min, 0.0))
        };
        // 角の寸法を守るため、まず小さいずれで試す。短い線が残ったときだけ緩める
        let mut best = run(limit.min(JOIN_LIMIT));
        if best.1 > 0 && limit > JOIN_LIMIT {
            best = run(limit);
        }
        let (p, n, _) = best;
        *path = p;
        if n > 0 {
            let first = path.segs().find(|s| s.len() < min).map(|s| s.a);
            let to = if *layer == Layer::Label {
                &mut name
            } else {
                &mut cut
            };
            *to = (to.0 + n, to.1.or(first));
        }
    }
    if cut.0 > 0 {
        let how = if text {
            "文字を大きくしてください。"
        } else {
            "「線を滑らかにする」か、点の手直しで減らせます。"
        };
        let text = format!(
            "{who}に、{min:.1} mm より短い線が {} 本残っています。制御ソフトが読み飛ばすことがあります。{how}",
            cut.0
        );
        add(Level::Warn, text, cut.1.map(down));
    }
    if name.0 > 0 {
        let text = format!(
            "{who}の名札に、{min:.1} mm より短い線が {} 本あります。文字を大きくしてください。",
            name.0
        );
        add(Level::Warn, text, name.1.map(down));
    }
}

/// 材料のある、できるだけ真ん中の場所。
fn inside_of(r: &Region, b: Rect) -> Pt {
    let c = b.center();
    let mut best = (f64::INFINITY, c);
    for i in 0..15 * 15 {
        let q = pt(
            b.min.x + b.w() * ((i % 15) as f64 + 0.5) / 15.0,
            b.min.y + b.h() * ((i / 15) as f64 + 0.5) / 15.0,
        );
        if q.dist(c) < best.0 && r.contains(q) {
            best = (q.dist(c), q);
        }
    }
    best.1
}

fn inspect(
    p: &Part,
    doc: &Doc,
    lines: &[(Layer, Path)],
    down: &dyn Fn(Pt) -> Pt,
    add: &mut dyn FnMut(Level, String, Option<Pt>),
) {
    for (_, path) in lines.iter().filter(|l| l.0 != Layer::Slit && !l.1.closed) {
        let (a, b) = (path.v[0].p, path.v[path.v.len() - 1].p);
        add(
            Level::Warn,
            format!(
                "「{}」に閉じていない線があります（端と端の間 {:.2} mm）。切り込みなら、線を選んで「切り込みにする」を押してください。",
                p.name,
                a.dist(b)
            ),
            Some(down(a)),
        );
    }
    inspect_slits(p, doc, lines, down, add);
    if let Some((at, same)) = crossing(lines) {
        let text = if same {
            "同じ場所を通る線が 2 本あります。2 度切りになるので、片方を外してください。"
        } else {
            "線が交差しています。"
        };
        add(
            Level::Warn,
            format!("「{}」の{text}", p.name),
            Some(down(at)),
        );
    }
    // 縮めた結果、なくなった・分かれた線
    let made = doc.finished(p);
    for l in p.lines.iter().filter(|l| l.on) {
        let n = made.iter().filter(|c| c.line == l.id).count();
        let at = l.path.v.first().map(|v| doc.to_sheet(p).apply(v.p));
        if n == 0 {
            add(
                Level::Warn,
                format!("「{}」の線が、縮めた幅より細くてなくなりました。", p.name),
                at,
            );
        } else if n > 1 {
            add(
                Level::Warn,
                format!(
                    "「{}」の線が、広げるか縮めた結果 {n} 本に分かれました。細い部分を確かめてください。",
                    p.name
                ),
                at,
            );
        }
    }
    // 穴が外形からはみ出していないか
    let outer: Vec<_> = lines.iter().filter(|l| l.0 == Layer::Outer).collect();
    for (_, h) in lines.iter().filter(|l| l.0 == Layer::Hole) {
        if let Some(v) =
            h.v.iter()
                .find(|v| !outer.iter().any(|o| o.1.contains(v.p)))
        {
            add(
                Level::Warn,
                format!("「{}」の穴が、外形の外に出ています。", p.name),
                Some(down(v.p)),
            );
        }
    }
}

/// 縁に付けたつもりの切り込みが、これより離れていれば知らせる (mm)
const REACHED: f64 = 0.05;
/// 縁の手前で止まっていても、わざとそうしたと考える距離 (mm)
const ON_PURPOSE: f64 = 1.0;

/// 切り込みが部品からはみ出していないか、縁に届いているか。
fn inspect_slits(
    p: &Part,
    doc: &Doc,
    lines: &[(Layer, Path)],
    down: &dyn Fn(Pt) -> Pt,
    add: &mut dyn FnMut(Level, String, Option<Pt>),
) {
    let slits: Vec<&Path> = lines
        .iter()
        .filter(|l| l.0 == Layer::Slit)
        .map(|l| &l.1)
        .collect();
    let Some(first) = slits.first() else { return };
    let region = region_of(lines);
    if region.is_empty() {
        let text = format!(
            "「{}」は切り込みだけで、外形がありません。型紙に切り込みを入れるときは、型紙の線の上から書いてください。",
            p.name
        );
        add(Level::Warn, text, Some(down(first.v[0].p)));
        return;
    }
    // 同じ種類の問題は、いちばん大きい 1 か所だけを知らせる
    let mut out: Option<(f64, Pt)> = None;
    for s in &slits {
        let inside: f64 = region.clip_line(s).iter().map(Path::length).sum();
        let over = s.length() - inside;
        if over > 0.1 && out.is_none_or(|o| over > o.0) {
            let ends = [s.v[0].p, s.v[s.v.len() - 1].p];
            let at = ends.into_iter().find(|e| !region.contains(*e));
            out = Some((over, at.unwrap_or(s.v[0].p)));
        }
    }
    if let Some((over, at)) = out {
        let text = format!(
            "「{}」の切り込みが、部品からはみ出しています（{over:.1} mm）。",
            p.name
        );
        add(Level::Warn, text, Some(down(at)));
    }
    // 広げる前の線では縁に付いていた端も、広げると届かなくなる
    let m = doc.to_local(p);
    let to = p.placement().then(&flip(doc.sheet.1));
    let used = |slit: bool| {
        let on = p.lines.iter().filter(|l| l.on);
        on.filter(move |l| {
            if slit {
                l.kind == LineKind::Slit
            } else {
                l.path.closed
            }
        })
        .map(|l| l.path.transform(&m, 0.01))
    };
    let was: Vec<Path> = used(false).collect();
    let edges = || lines.iter().filter(|l| l.1.closed).map(|l| &l.1);
    let mut short: Option<(f64, Pt)> = None;
    for s in used(true) {
        for e in [s.v[0].p, s.v[s.v.len() - 1].p] {
            let q = to.apply(e);
            let gap = edges().map(|l| l.dist(q)).fold(f64::INFINITY, f64::min);
            let meant = gap < ON_PURPOSE || was.iter().any(|l| l.dist(e) <= REACHED);
            if gap > REACHED && meant && region.contains(q) && short.is_none_or(|o| gap > o.0) {
                short = Some((gap, q));
            }
        }
    }
    if let Some((gap, at)) = short {
        let text = format!(
            "「{}」の切り込みの端が、部品の縁まで {gap:.2} mm 届いていません。",
            p.name
        );
        add(Level::Warn, text, Some(down(at)));
    }
}

/// 線が交わる場所を 1 つ探す。2 つめは、同じ場所を重なって通るとき true。
/// 切り込みは、ほかの線と交わってもよい。
fn crossing(lines: &[(Layer, Path)]) -> Option<(Pt, bool)> {
    struct S {
        a: Pt,
        b: Pt,
        line: usize,
        no: usize,
        count: usize,
        closed: bool,
        slit: bool,
    }
    let mut all: Vec<S> = Vec::new();
    for (line, (layer, p)) in lines.iter().enumerate() {
        let f = p.flatten(0.02);
        let n = f.len();
        let count = if p.closed { n } else { n - 1 };
        all.extend((0..count).map(|i| S {
            a: f[i],
            b: f[(i + 1) % n],
            line,
            no: i,
            count,
            closed: p.closed,
            slit: *layer == Layer::Slit,
        }));
    }
    all.sort_by(|p, q| p.a.x.min(p.b.x).total_cmp(&q.a.x.min(q.b.x)));
    let mut active: Vec<usize> = Vec::new();
    let mut twin = None;
    for i in 0..all.len() {
        let s = &all[i];
        let x = s.a.x.min(s.b.x);
        active.retain(|k| all[*k].a.x.max(all[*k].b.x) >= x - 1e-6);
        for k in &active {
            let t = &all[*k];
            if s.a.y.max(s.b.y) < t.a.y.min(t.b.y) - 1e-6
                || t.a.y.max(t.b.y) < s.a.y.min(s.b.y) - 1e-6
            {
                continue;
            }
            let (u, v) = (s.b - s.a, t.b - t.a);
            if s.line == t.line {
                let gap = s.no.abs_diff(t.no);
                if gap <= 1 || (s.closed && gap == s.count - 1) {
                    continue;
                }
            }
            let d = u.cross(v);
            if d.abs() < 1e-9 * u.len() * v.len() {
                // 平行。重なって通る長さがあるか
                let n = u.unit();
                if (t.a - s.a).cross(n).abs() < 0.01 && u.len() > 0.0 {
                    let (p, q) = ((t.a - s.a).dot(n), (t.b - s.a).dot(n));
                    let shared = p.max(q).min(u.len()) - p.min(q).max(0.0);
                    if shared > 0.1 {
                        twin = twin.or(Some(s.a));
                    }
                }
                continue;
            }
            if s.slit || t.slit {
                continue;
            }
            let (e, f) = ((t.a - s.a).cross(v) / d, (t.a - s.a).cross(u) / d);
            let (m, n) = (1e-4 / u.len(), 1e-4 / v.len());
            if e > m && e < 1.0 - m && f > n && f < 1.0 - n {
                return Some((s.a.lerp(s.b, e), false));
            }
        }
        active.push(i);
    }
    twin.map(|p| (p, true))
}

/// ファイル名に使えない文字を除く。
pub fn safe_name(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if r#"\/:*?"<>|"#.contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let t = t.trim().trim_end_matches('.').to_string();
    if t.is_empty() { "型紙".into() } else { t }
}

const CHECKS: &str = "_つないだ後の寸法.csv";

/// 保存するときのファイル名。
pub fn file_names(job: &Job, base: &str) -> Vec<String> {
    let base = safe_name(base);
    let mut names: Vec<String> = job
        .sheets
        .iter()
        .map(|s| format!("{base}{}.dxf", s.suffix))
        .collect();
    if !job.checks.is_empty() {
        names.push(format!("{base}{CHECKS}"));
    }
    names
}

/// つないだ後に測る場所の一覧。Excel で開いても化けないように、先頭に印を付ける。
pub fn checks_csv(job: &Job) -> String {
    let mut csv = String::from("\u{feff}部品,測る場所,正しい寸法 (mm)\r\n");
    for (p, t, v) in &job.checks {
        // 表計算ソフトは、= などで始まる文字を式として動かしてしまう
        let formula =
            p.trim_start().starts_with(['=', '+', '-', '@']) || p.starts_with(['\t', '\r']);
        let mark = if formula { "'" } else { "" };
        csv += &format!("\"{mark}{}\",\"{t}\",{v:.2}\r\n", p.replace('"', "\"\""));
    }
    csv
}

/// DXF を保存する。`base` は拡張子を除いたファイル名。途中で失敗しても、書きかけのファイルを残さない。
pub fn save(
    job: &Job,
    dir: &std::path::Path,
    base: &str,
) -> Result<Vec<std::path::PathBuf>, String> {
    if job.blocked() || job.sheets.is_empty() {
        return Err("直していない問題があるので、DXF を作りませんでした。".into());
    }
    let paths: Vec<_> = file_names(job, base)
        .into_iter()
        .map(|n| dir.join(n))
        .collect();
    for (s, path) in job.sheets.iter().zip(&paths) {
        crate::store::write_file(path, write(&s.shapes).as_bytes())?;
    }
    if !job.checks.is_empty() {
        crate::store::write_file(&paths[paths.len() - 1], checks_csv(job).as_bytes())?;
    }
    Ok(paths)
}

/// 寸法を確かめる四角。ファイル名で、大きさと補正の有無を示す。
pub fn test_square(size: f64, m: Option<&Material>) -> (String, String) {
    let (kx, ky) = m.map_or((1.0, 1.0), |m| (m.x, m.y));
    let p = Path::rect(Rect::new(pt(0.0, 0.0), pt(size * kx, size * ky)));
    let name = match m {
        Some(m) if (kx, ky) != (1.0, 1.0) => format!(
            "確認用の四角_{size:.0}mm_補正あり_{}.dxf",
            safe_name(&m.name)
        ),
        _ => format!("確認用の四角_{size:.0}mm_補正なし.dxf"),
    };
    (name, write(&[(Layer::Outer, p)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cut::Joint;
    use crate::cut::Split;
    use crate::doc::Label;
    use crate::doc::tests::photo;
    use crate::text::{Text, TextKind};
    use std::sync::Arc;

    fn opt() -> Options {
        Options {
            parts: vec![],
            range: (1500.0, 1200.0),
            min_len: 0.5,
            material: Material::plain(),
        }
    }
    fn rect(x: f64, y: f64, w: f64, h: f64) -> (Path, bool) {
        (Path::rect(Rect::new(pt(x, y), pt(x + w, y + h))), true)
    }
    fn texts(j: &Job) -> String {
        j.issues
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 300 × 200 mm の型紙の上に、高さ 80 mm の文字を置く。
    fn lettered(body: &str, kind: TextKind, host: bool, x: f64) -> (Doc, u32, u32) {
        let mut d = Doc::default();
        let p = d
            .add_lines("板", vec![rect(0.0, 0.0, 300.0, 200.0)], true)
            .unwrap();
        let text = Text {
            body: body.into(),
            height: 80.0,
            kind,
            host: host.then_some(p),
        };
        let t = d.add_text(text, pt(x, 100.0)).unwrap();
        (d, p, t)
    }

    #[test]
    fn 切る文字は_dxf_に出て_内側のある文字は_1_件で知らせる() {
        for host in [true, false] {
            let (d, ..) = lettered("口回一口", TextKind::Cut, host, 150.0);
            let j = prepare(&d, &opt());
            assert!(!j.blocked());
            assert_eq!(texts(&j), "文字「口・回」の内側は、切ると落ちます。");
            // 外形 1 本と、口 2、回 4、一 1、口 2
            assert_eq!(j.sheets[0].shapes.len(), 10);
        }
        let (d, ..) = lettered("一十", TextKind::Cut, true, 150.0);
        assert_eq!(texts(&prepare(&d, &opt())), "");
        // 型紙からはみ出して重なる文字は、知らせる
        let (d, ..) = lettered("一", TextKind::Cut, true, 300.0);
        assert!(texts(&prepare(&d, &opt())).contains("重なっています"));
    }

    #[test]
    fn 印字の文字は_dxf_に出ず_点検の問題にもしない() {
        let (d, ..) = lettered("口", TextKind::Print, true, 150.0);
        let j = prepare(&d, &opt());
        assert_eq!(texts(&j), "");
        assert_eq!(j.sheets[0].shapes.len(), 1);
        // 型紙の外にはみ出していても同じ
        let (d, ..) = lettered("口", TextKind::Print, false, 300.0);
        assert_eq!(texts(&prepare(&d, &opt())), "");
    }

    #[test]
    fn 選んだ部品だけの出力にも_載せた文字が入る() {
        let (d, p, t) = lettered("口", TextKind::Cut, true, 150.0);
        let only = |id| {
            let o = Options {
                parts: vec![id],
                ..opt()
            };
            prepare(&d, &o).sheets[0].shapes.len()
        };
        assert_eq!((only(p), only(t)), (3, 2));
    }

    #[test]
    fn 分割する型紙の文字は_片に穴として入る() {
        let (mut d, p, _) = lettered("口", TextKind::Cut, true, 70.0);
        d.part_mut(p).unwrap().split = Some(Split {
            x: vec![Joint {
                at: 150.0,
                overlap: 0.0,
                marks: vec![],
            }],
            y: vec![],
            paper: (1000.0, 1000.0),
            mark_len: 5.0,
            mark_count: 2,
            mark_inset: 10.0,
        });
        let j = prepare(&d, &opt());
        // 文字だけのファイルはできない。左の片が文字の形に抜け、内側は落ちる片になる
        assert!(j.sheets.iter().all(|s| !s.suffix.is_empty()));
        assert_eq!(j.sheets.len(), 3);
        let holes = |s: &Sheet| s.shapes.iter().filter(|x| x.0 == Layer::Hole).count();
        assert_eq!(j.sheets.iter().map(holes).sum::<usize>(), 1);
        assert!(!texts(&j).contains("重なって"), "{}", texts(&j));
        // つなぎ目が文字を通っても、片の形になる
        let s = d.part_mut(p).unwrap().split.as_mut().unwrap();
        s.x[0].at = 70.0;
        let j = prepare(&d, &opt());
        assert!(!j.blocked() && j.sheets.len() >= 2, "{}", texts(&j));
    }

    #[test]
    fn 縮尺を決めずに出力すると止まり_ファイルを作らない() {
        // T8 の前半
        let mut d = Doc::default();
        let (s, p) = d.add_image("写真", photo(200.0), None);
        d.trace(p).unwrap();
        let j = prepare(&d, &opt());
        assert!(j.blocked() && texts(&j).contains("実寸が決まっていません"));
        let dir = std::env::temp_dir().join("katagami_t8");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(save(&j, &dir, "型紙").is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        d.scale_source(s, pt(200.0, 250.0), pt(400.0, 250.0), 50.0)
            .unwrap();
        let j = prepare(&d, &opt());
        assert!(!j.blocked() && j.issues.is_empty(), "{}", texts(&j));
        // T1: 画像の円が、実寸の円になる
        let b = j.sheets[0].shapes[0].1.bounds().unwrap();
        assert!((b.w() - 50.0).abs() < 0.1 && (b.h() - 50.0).abs() < 0.1);
    }

    #[test]
    fn カット範囲を超えると知らせるが_出力はできる() {
        // T8 の後半
        let mut d = Doc::default();
        d.add_lines("大きい型紙", vec![rect(0.0, 0.0, 1800.0, 1200.0)], true)
            .unwrap();
        let j = prepare(&d, &opt());
        assert!(
            !j.blocked() && texts(&j).contains("カット範囲（1500 × 1200 mm）からはみ出し"),
            "{}",
            texts(&j)
        );
        // 範囲は左下から始まる。右下に置いた小さい型紙も、はみ出しになる
        let mut d = Doc::default();
        d.add_lines("右", vec![rect(1600.0, 1000.0, 100.0, 100.0)], true)
            .unwrap();
        assert!(texts(&prepare(&d, &opt())).contains("緑の枠の中へ"));
    }

    #[test]
    fn 上下が逆にならずに_dxf_になる() {
        let mut d = Doc::default();
        // 画面で左上に角がある三角形
        let t = Path::poly([pt(10.0, 1100.0), pt(60.0, 1100.0), pt(10.0, 1180.0)], true);
        d.add_lines("三角", vec![(t, true)], true).unwrap();
        let j = prepare(&d, &opt());
        let r = crate::dxf::read(write(&j.sheets[0].shapes).as_bytes(), None).unwrap();
        // シートの下端が y = 0。画面で上の辺が、DXF でも上に来る
        assert!(r.paths[0].contains(pt(40.0, 90.0)) && !r.paths[0].contains(pt(40.0, 30.0)));
    }

    #[test]
    fn 分割した型紙は_番号の付いたファイルになる() {
        let mut d = Doc::default();
        let id = d
            .add_lines("型紙", vec![rect(0.0, 0.0, 1800.0, 1200.0)], true)
            .unwrap();
        d.part_mut(id).unwrap().split = Some(Split {
            x: vec![Joint {
                at: 900.0,
                overlap: 30.0,
                marks: vec![],
            }],
            y: vec![],
            paper: (1500.0, 1200.0),
            mark_len: 5.0,
            mark_count: 2,
            mark_inset: 10.0,
        });
        let j = prepare(&d, &opt());
        assert!(j.issues.is_empty(), "{}", texts(&j));
        let dir = std::env::temp_dir().join("katagami_split_日本語");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = save(&j, &dir, "型紙").unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            [
                "型紙_1of2.dxf",
                "型紙_2of2.dxf",
                "型紙_つないだ後の寸法.csv"
            ]
        );
        let r = crate::dxf::read(&std::fs::read(&files[0]).unwrap(), None).unwrap();
        let b = r
            .paths
            .iter()
            .filter_map(|p| p.bounds())
            .reduce(Rect::union)
            .unwrap();
        assert!((b.w() - 915.0).abs() < 1e-6 && b.min.dist(pt(0.0, 0.0)) < 1e-6);
        // 元の形を直すと、片にも反映する。解除すると 1 枚に戻る
        d.resize(id, Some(1700.0), None, false).unwrap();
        let j = prepare(&d, &opt());
        assert_eq!(j.checks[0].2, 1700.0);
        d.part_mut(id).unwrap().split = None;
        assert_eq!(prepare(&d, &opt()).sheets.len(), 1);
    }

    #[test]
    fn 同じ名前の部品を分割しても_ファイルは上書きし合わない() {
        let mut d = Doc::default();
        // 大文字と小文字の違い・ファイル名にできない文字の置き換えでも、同じ名前になる
        for name in ["型紙a", "型紙a", "型紙A", "型/紙", "型_紙", "型紙a_2"] {
            let id = d
                .add_lines(name, vec![rect(0.0, 0.0, 1800.0, 1200.0)], true)
                .unwrap();
            d.part_mut(id).unwrap().split = Some(Split {
                x: crate::cut::equal(1800.0, 2, 30.0),
                y: vec![],
                paper: (1500.0, 1200.0),
                mark_len: 5.0,
                mark_count: 2,
                mark_inset: 10.0,
            });
        }
        let j = prepare(&d, &opt());
        assert_eq!(j.sheets.len(), 12, "{}", texts(&j));
        let names: std::collections::HashSet<String> = file_names(&j, "型紙")
            .into_iter()
            .map(|n| n.to_lowercase())
            .collect();
        assert_eq!(names.len(), file_names(&j, "型紙").len(), "{names:?}");
    }

    #[test]
    fn 分割すると落ちる_閉じていない線は知らせる() {
        let mut d = Doc::default();
        let slit = Path::poly([pt(100.0, 100.0), pt(300.0, 100.0)], false);
        let id = d
            .add_lines(
                "型紙",
                vec![rect(0.0, 0.0, 1800.0, 1200.0), (slit, true)],
                true,
            )
            .unwrap();
        // 閉じていない線もカット線にする
        Arc::make_mut(&mut d.part_mut(id).unwrap().lines)
            .iter_mut()
            .for_each(|l| l.on = true);
        d.part_mut(id).unwrap().split = Some(Split {
            x: crate::cut::equal(1800.0, 2, 30.0),
            y: vec![],
            paper: (1500.0, 1200.0),
            mark_len: 5.0,
            mark_count: 2,
            mark_inset: 10.0,
        });
        assert!(texts(&prepare(&d, &opt())).contains("分けた DXF には入りません"));
    }

    #[test]
    fn 実測補正を掛けて出力する() {
        let mut d = Doc::default();
        d.add_lines(
            "四角",
            vec![
                rect(0.0, 1000.0, 200.0, 100.0),
                (Path::circle(pt(100.0, 1050.0), 20.0), true),
            ],
            true,
        )
        .unwrap();
        let mut o = opt();
        // 100 mm の四角が、横 99.8・縦 100.1 に切れたとき
        o.material = Material::plain()
            .measured("紙", (100.0, 100.0), (99.8, 100.1))
            .unwrap();
        let j = prepare(&d, &o);
        let b = j.sheets[0].shapes[0].1.bounds().unwrap();
        assert!(
            (b.w() - 200.0 * 100.0 / 99.8).abs() < 1e-6
                && (b.h() - 100.0 * 100.0 / 100.1).abs() < 1e-6
        );
        assert!(
            Material::plain()
                .measured("紙", (100.0, 100.0), (60.0, 100.0))
                .is_err()
        );
    }

    #[test]
    fn 名札は専用のレイヤーに入り_出さない設定では含まれない() {
        // T19・T16 の後半
        let mut d = Doc::default();
        let id = d
            .add_lines("箱", vec![rect(100.0, 900.0, 200.0, 150.0)], true)
            .unwrap();
        d.part_mut(id).unwrap().label = Some(Label {
            text: "仕切り A".into(),
            height: 15.0,
            at: pt(0.0, 0.0),
            direction: true,
            output: true,
        });
        let labels = |d: &Doc| -> Vec<Path> {
            prepare(d, &opt()).sheets[0]
                .shapes
                .iter()
                .filter(|s| s.0 == Layer::Label)
                .map(|s| s.1.clone())
                .collect()
        };
        let before = labels(&d);
        assert!(before.len() > 8);
        let b = before
            .iter()
            .filter_map(|p| p.bounds())
            .reduce(Rect::union)
            .unwrap();
        assert!(
            Rect::new(pt(100.0, 150.0), pt(300.0, 300.0)).contains_rect(&b),
            "{b:?}"
        );
        // 部品を左右反転しても、文字は同じ形のまま
        d.part_mut(id).unwrap().flip_x = true;
        assert_eq!(labels(&d), before);
        d.part_mut(id).unwrap().label.as_mut().unwrap().output = false;
        assert!(labels(&d).is_empty());
        assert!(!write(&prepare(&d, &opt()).sheets[0].shapes).contains("  8\r\nLABEL"));
    }

    #[test]
    fn 線の問題を見つける() {
        let find = |paths: Vec<Path>, word: &str| {
            let mut d = Doc::default();
            let id = d
                .add_lines("形", paths.into_iter().map(|p| (p, true)).collect(), true)
                .unwrap();
            Arc::make_mut(&mut d.part_mut(id).unwrap().lines)
                .iter_mut()
                .for_each(|l| l.on = true);
            let j = prepare(&d, &opt());
            assert!(texts(&j).contains(word), "{word} が無い: {}", texts(&j));
            assert!(j.issues.iter().all(|i| i.at.is_some()));
        };
        let sq = |x: f64, y: f64| rect(x, y, 100.0, 100.0).0;
        find(
            vec![Path::poly(
                [pt(0.0, 1000.0), pt(100.0, 1000.0), pt(100.0, 1100.0)],
                false,
            )],
            "閉じていない線",
        );
        find(
            vec![Path::poly(
                [
                    pt(0.0, 1000.0),
                    pt(100.0, 1100.0),
                    pt(100.0, 1000.0),
                    pt(0.0, 1100.0),
                ],
                true,
            )],
            "線が交差",
        );
        find(vec![sq(0.0, 1000.0), sq(50.0, 1050.0)], "線が交差");
        find(vec![sq(0.0, 1000.0), sq(0.0, 1000.0)], "同じ場所を通る線");
        find(
            vec![Path::poly(
                [
                    pt(0.0, 1000.0),
                    pt(50.0, 1000.0),
                    pt(50.0, 1010.0),
                    pt(50.3, 1010.0),
                    pt(50.3, 1050.0),
                    pt(0.0, 1050.0),
                ],
                true,
            )],
            "短い線が 1 本",
        );
        // 問題のない形では、何も言わない
        let mut d = Doc::default();
        d.add_lines(
            "形",
            vec![
                (sq(0.0, 1000.0), true),
                (Path::circle(pt(50.0, 1050.0), 20.0), true),
            ],
            true,
        )
        .unwrap();
        assert!(prepare(&d, &opt()).issues.is_empty());
    }

    #[test]
    fn 部品どうしの重なりと_縮めて消えた線を知らせる() {
        let mut d = Doc::default();
        d.add_lines("左", vec![rect(0.0, 1000.0, 100.0, 100.0)], true)
            .unwrap();
        let b = d
            .add_lines("右", vec![rect(105.0, 1000.0, 100.0, 100.0)], true)
            .unwrap();
        assert!(prepare(&d, &opt()).issues.is_empty());
        d.part_mut(b).unwrap().finish.outer = 10.0;
        assert!(texts(&prepare(&d, &opt())).contains("重なっています"));
        d.part_mut(b).unwrap().finish.outer = -60.0;
        assert!(texts(&prepare(&d, &opt())).contains("なくなりました"));
    }

    #[test]
    fn 細かい曲線を出しても_短い線がなく閉じている() {
        // T10
        let mut d = Doc::default();
        let p: Vec<Pt> = (0..20_000)
            .map(|i| {
                let a = i as f64 / 20_000.0 * std::f64::consts::TAU;
                let r = 100.0 + 4.0 * (a * 24.0).sin();
                pt(200.0 + r * a.cos(), 1000.0 + r * a.sin())
            })
            .collect();
        d.add_lines(
            "歯車",
            vec![(Path::poly(p.iter().copied(), true), true)],
            true,
        )
        .unwrap();
        let j = prepare(&d, &opt());
        assert!(j.issues.is_empty(), "{}", texts(&j));
        let out = &j.sheets[0].shapes[0].1;
        assert!(out.closed && out.segs().all(|s| s.len() >= 0.5));
        assert!(p.iter().all(|q| out.dist(pt(q.x, 1200.0 - q.y)) <= 0.06));
    }

    #[test]
    fn 一覧の部品名は_表計算ソフトで式にならない() {
        let row = |name: &str| {
            let job = Job {
                checks: vec![(name.into(), "幅".into(), 10.0)],
                ..Job::default()
            };
            checks_csv(&job).lines().nth(1).unwrap().to_string()
        };
        assert_eq!(row("=1+\"a\""), "\"'=1+\"\"a\"\"\",\"幅\",10.00");
        assert_eq!(row(" @x"), "\"' @x\",\"幅\",10.00");
        assert_eq!(row("型紙-1"), "\"型紙-1\",\"幅\",10.00");
    }

    #[test]
    fn 確認用の四角は_大きさと補正の有無が名前で分かる() {
        assert_eq!(
            test_square(500.0, None).0,
            "確認用の四角_500mm_補正なし.dxf"
        );
        let m = Material {
            name: "紙:0.3".into(),
            x: 1.001,
            y: 0.999,
        };
        let (name, text) = test_square(1000.0, Some(&m));
        assert_eq!(name, "確認用の四角_1000mm_補正あり_紙_0.3.dxf");
        let b = crate::dxf::read(text.as_bytes(), None).unwrap().paths[0]
            .bounds()
            .unwrap();
        assert!((b.w() - 1001.0).abs() < 1e-6 && (b.h() - 999.0).abs() < 1e-6);
    }

    #[test]
    fn 名札は外形の中心に置き_外形が無ければ画像の中心に置く() {
        let pic = crate::raster::Picture::from_bytes(400, 200, &[230; 400 * 200 * 4]).unwrap();
        let mut d = Doc::new((3000.0, 2000.0));
        let image = crate::doc::Image::new(vec![], pic, Default::default(), Default::default());
        let (_, id) = d.add_image("写真", image, Some(0.5));
        d.part_mut(id).unwrap().pos = pt(150.0, 150.0);
        d.part_mut(id).unwrap().label = Some(Label {
            text: String::new(),
            height: 8.0,
            at: pt(0.0, 0.0),
            direction: false,
            output: false,
        });
        let middle = |d: &Doc| {
            let paths = label_lines(d, d.part(id).unwrap(), None, None).0;
            let b = paths.iter().filter_map(Path::bounds).reduce(Rect::union);
            // 作業シートの座標に戻す
            flip(d.sheet.1).apply(b.expect("空の名札は名前を使う").center())
        };
        assert!(middle(&d).dist(pt(150.0, 150.0)) < 2.0, "{:?}", middle(&d));
        // 画像の左上に外形を取る。中心は、写真の中心から (-75, -30) mm
        let line = Path::rect(Rect::new(pt(20.0, 20.0), pt(80.0, 60.0)));
        let p = d.part_mut(id).unwrap();
        std::sync::Arc::make_mut(&mut p.lines).push(crate::doc::Line {
            id: 999,
            path: line,
            kind: crate::doc::LineKind::Outer,
            on: true,
            traced: false,
            edited: false,
        });
        assert!(middle(&d).dist(pt(75.0, 120.0)) < 2.0, "{:?}", middle(&d));
    }

    /// 300 × 200 mm の板と、その上に書いた切り込み (下が y の正)。
    fn slitted(slits: &[Path]) -> (Doc, u32) {
        let mut d = Doc::default();
        let p = d
            .add_lines("板", vec![rect(0.0, 0.0, 300.0, 200.0)], true)
            .unwrap();
        for s in slits {
            d.add_line(p, s).unwrap();
        }
        (d, p)
    }
    fn open(a: (f64, f64), b: (f64, f64)) -> Path {
        Path::poly([pt(a.0, a.1), pt(b.0, b.1)], false)
    }
    fn slits(s: &Sheet) -> Vec<&Path> {
        let on = s.shapes.iter().filter(|x| x.0 == Layer::Slit);
        on.map(|x| &x.1).collect()
    }

    #[test]
    fn 切り込みは専用のレイヤーに出て_縁から始まっても_交わっても知らせない() {
        // 縁から始まる物、縁から縁まで通る物、互いに交わる物
        let (d, _) = slitted(&[
            open((0.0, 50.0), (60.0, 50.0)),
            open((100.0, 0.0), (100.0, 200.0)),
            open((80.0, 100.0), (120.0, 100.0)),
        ]);
        let j = prepare(&d, &opt());
        assert_eq!(texts(&j), "");
        assert_eq!(slits(&j.sheets[0]).len(), 3);
        let text = write(&j.sheets[0].shapes);
        assert!(text.contains("CUT_SLIT"));
        let r = crate::dxf::read(text.as_bytes(), None).unwrap();
        assert_eq!(r.layers.iter().filter(|l| *l == "CUT_SLIT").count(), 3);
    }

    #[test]
    fn 部品からはみ出す切り込みと_縁に届かない切り込みは知らせる() {
        let says = |a, b| texts(&prepare(&slitted(&[open(a, b)]).0, &opt()));
        assert!(says((-5.0, 50.0), (60.0, 50.0)).contains("はみ出しています（5.0 mm）"));
        assert!(says((0.4, 50.0), (60.0, 50.0)).contains("0.40 mm 届いていません"));
        // 真ん中だけの切り込みは、縁に届かないのが正しい
        assert_eq!(says((50.0, 50.0), (60.0, 50.0)), "");
        // 穴の上を通る所は、切る物がない
        let (mut d, p) = slitted(&[]);
        d.add_line(p, &Path::circle(pt(150.0, 100.0), 20.0))
            .unwrap();
        d.add_line(p, &open((100.0, 100.0), (200.0, 100.0)))
            .unwrap();
        assert!(texts(&prepare(&d, &opt())).contains("はみ出しています（40.0 mm）"));
    }

    #[test]
    fn 外形を広げて届かなくなった切り込みと_外形に重なる切り込みは知らせる() {
        let (mut d, p) = slitted(&[open((0.0, 50.0), (60.0, 50.0))]);
        d.part_mut(p).unwrap().finish.outer = 5.0;
        assert!(texts(&prepare(&d, &opt())).contains("5.00 mm 届いていません"));
        let (d, _) = slitted(&[open((0.0, 50.0), (0.0, 90.0))]);
        assert!(texts(&prepare(&d, &opt())).contains("2 度切り"));
    }

    #[test]
    fn 切り込みだけの部品は_外形がないと知らせて出す() {
        let mut d = Doc::default();
        let p = d
            .add_lines("板", vec![rect(0.0, 0.0, 300.0, 200.0)], true)
            .unwrap();
        d.add_line(p, &open((10.0, 10.0), (50.0, 10.0))).unwrap();
        let lines = Arc::make_mut(&mut d.part_mut(p).unwrap().lines);
        lines.retain(|l| l.kind == LineKind::Slit);
        let j = prepare(&d, &opt());
        assert!(!j.blocked());
        assert!(texts(&j).contains("外形がありません"), "{}", texts(&j));
        assert_eq!(slits(&j.sheets[0]).len(), 1);
    }

    #[test]
    fn 分割すると_切り込みはつなぎ目で切れて_各片に入る() {
        // 弧の切り込みも、弧のまま分かれる
        let arc = Path {
            v: vec![
                crate::geom::Vertex {
                    p: pt(100.0, 150.0),
                    bulge: 0.3,
                },
                crate::geom::Vertex {
                    p: pt(200.0, 150.0),
                    bulge: 0.0,
                },
            ],
            closed: false,
        };
        let whole = arc.length();
        let (mut d, p) = slitted(&[open((50.0, 50.0), (250.0, 50.0)), arc]);
        d.part_mut(p).unwrap().split = Some(Split {
            x: vec![Joint {
                at: 150.0,
                overlap: 10.0,
                marks: vec![],
            }],
            y: vec![],
            paper: (1000.0, 1000.0),
            mark_len: 5.0,
            mark_count: 2,
            mark_inset: 20.0,
        });
        let j = prepare(&d, &opt());
        assert_eq!(texts(&j), "");
        assert_eq!(j.sheets.len(), 2);
        let mut curved = 0.0;
        for s in &j.sheets {
            let list = slits(s);
            assert_eq!(list.len(), 2);
            let straight = list.iter().find(|p| p.v[0].bulge == 0.0).unwrap();
            // 重ねる 10 mm は、両方の片に入る
            assert!((straight.length() - 105.0).abs() < 1e-3);
            curved += list.iter().find(|p| p.v[0].bulge != 0.0).unwrap().length();
        }
        assert!(
            curved > whole + 10.0 - 0.01 && curved < whole + 10.2,
            "{curved} {whole}"
        );
    }

    #[test]
    fn 内側から順に出す() {
        // 書いた順は、外形、穴、穴の中の島、切り込み
        let (mut d, p) = slitted(&[]);
        d.add_line(p, &Path::circle(pt(150.0, 100.0), 50.0))
            .unwrap();
        d.add_line(p, &Path::circle(pt(150.0, 100.0), 20.0))
            .unwrap();
        d.add_line(p, &open((10.0, 10.0), (50.0, 10.0))).unwrap();
        let j = prepare(&d, &opt());
        let sizes: Vec<(Layer, f64)> = j.sheets[0]
            .shapes
            .iter()
            .map(|(l, p)| (*l, p.bounds().unwrap().w().round()))
            .collect();
        assert_eq!(
            sizes,
            [
                (Layer::Slit, 40.0),
                (Layer::Outer, 40.0),
                (Layer::Hole, 100.0),
                (Layer::Outer, 300.0)
            ]
        );
    }

    #[test]
    fn ミシン目を分割しても_短い切れ端は残らない() {
        let (mut d, p) = slitted(&[open((0.0, 50.0), (300.0, 50.0))]);
        let id = d.part(p).unwrap().lines[1].id;
        d.perforate(p, &[id], 5.0, 2.0).unwrap();
        for at in 0..14 {
            d.part_mut(p).unwrap().split = Some(Split {
                x: vec![Joint {
                    at: 150.0 + at as f64 * 0.5,
                    overlap: 10.0,
                    marks: vec![],
                }],
                y: vec![],
                paper: (1000.0, 1000.0),
                mark_len: 5.0,
                mark_count: 2,
                mark_inset: 20.0,
            });
            assert_eq!(texts(&prepare(&d, &opt())), "", "{at}");
        }
    }
}
