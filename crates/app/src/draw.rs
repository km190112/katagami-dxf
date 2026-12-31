//! 作業シートと、補正中の画像を描く。

use crate::editor::{Dir, Editor};
use crate::{Out, Step, Tool};
use katagami_core::cut::Pieces;
use katagami_core::doc::{Id, LineKind};
use katagami_core::dxf::Layer;
use katagami_core::geom::{Affine, Path, Pt, Rect, pt};
use katagami_core::input::show;
use katagami_core::label::Font;
use katagami_core::output;
use katagami_core::raster::Rgba;
use katagami_core::rule::Work;
use katagami_core::view::{Canvas, Pen, pen};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// 明るい画面と暗い画面で変える色。
struct Tone {
    back: Rgba,
    /// 出力の画面の、シートの外と中の色。編集の画面と見分ける
    out_back: Rgba,
    out_sheet: Rgba,
    sheet: Rgba,
    grid: Rgba,
    /// シートの縁
    edge: Rgba,
    cut: Rgba,
    hole: Rgba,
    /// 切り込み
    slit: Rgba,
    half: Rgba,
    pen: Rgba,
    /// 広げる前の線
    base: Rgba,
    off: Rgba,
    /// 「囲んで消す」で消える線
    gone: Rgba,
    frame: Rgba,
    range: Rgba,
    /// 分けるときの紙の枠
    paper_edge: Rgba,
    joint: Rgba,
    mark: Rgba,
    ink: Rgba,
    /// 画像の寸法線
    dim: Rgba,
    /// 薄く見せる画像を近づける明るさ
    fade: u8,
}
const LIGHT: Tone = Tone {
    back: [226, 230, 236, 255],
    out_back: [188, 192, 184, 255],
    out_sheet: [241, 238, 228, 255],
    sheet: [255; 4],
    grid: [232, 236, 242, 255],
    edge: [150, 158, 170, 255],
    cut: [214, 40, 40, 255],
    hole: [200, 60, 160, 255],
    slit: [0, 130, 140, 255],
    half: [205, 105, 0, 255],
    pen: [20, 70, 215, 255],
    base: [70, 110, 190, 255],
    off: [130, 140, 155, 255],
    gone: [140, 0, 220, 255],
    frame: [30, 100, 220, 255],
    range: [30, 150, 80, 255],
    paper_edge: [110, 120, 140, 150],
    joint: [0, 110, 230, 255],
    mark: [120, 60, 200, 255],
    ink: [30, 35, 45, 255],
    dim: [90, 100, 112, 255],
    fade: 235,
};
const DARK: Tone = Tone {
    back: [20, 23, 28, 255],
    out_back: [44, 46, 40, 255],
    out_sheet: [30, 31, 27, 255],
    sheet: [34, 39, 47, 255],
    grid: [46, 53, 63, 255],
    edge: [96, 106, 122, 255],
    cut: [255, 82, 82, 255],
    hole: [240, 120, 205, 255],
    slit: [40, 205, 215, 255],
    half: [255, 190, 60, 255],
    pen: [115, 165, 255, 255],
    base: [120, 160, 245, 255],
    off: [140, 150, 166, 255],
    gone: [200, 110, 255, 255],
    frame: [100, 155, 255, 255],
    range: [70, 200, 125, 255],
    paper_edge: [160, 170, 190, 150],
    joint: [90, 170, 255, 255],
    mark: [185, 145, 255, 255],
    ink: [230, 234, 240, 255],
    dim: [167, 177, 191, 255],
    fade: 34,
};
/// 紙に印刷する画面。シートは刷り上がりと同じ白で、外側だけを暗くする
const DARK_PRINT: Tone = Tone {
    out_back: DARK.out_back,
    ..LIGHT
};

impl Tone {
    /// 文字の下地。シートの色を、下が少し透けるように敷く
    fn back_of_text(&self) -> Rgba {
        let [r, g, b, _] = self.sheet;
        [r, g, b, 225]
    }
}

fn tone(e: &Editor) -> &'static Tone {
    match (e.set.light, e.printing()) {
        (true, _) => &LIGHT,
        (false, true) => &DARK_PRINT,
        (false, false) => &DARK,
    }
}

const PICK: Rgba = [255, 140, 0, 255];
/// PDF の画面で、部品を薄める白と、紙の重なり、刷り漏れ
const PALE: Rgba = [255, 255, 255, 110];
const SHARED: Rgba = [60, 130, 220, 45];
const MISSING: Rgba = [230, 40, 40, 140];

const fn dash(color: Rgba, width: f32, dash: f32) -> Pen {
    Pen { color, width, dash }
}

fn font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(Font::system).as_ref()
}

fn text(t: &Tone, c: &mut Canvas<'_>, s: &str, at: Pt, color: Rgba, ui: f64) {
    if let Some(f) = font() {
        c.text(f, s, at, 13.0 * ui, (color, t.back_of_text()));
    }
}

/// `ui` は画面の拡大率 (150% 表示なら 1.5)。
pub fn draw(e: &mut Editor, out: &mut [u8], w: u32, h: u32, ui: f64) {
    let t = tone(e);
    let mut c = Canvas { out, w, h };
    c.fill(if e.step == Step::Output {
        t.out_back
    } else {
        t.back
    });
    if e.recog.is_some() {
        recognizing(e, &mut c, ui)
    } else if e.in_image() {
        image(e, &mut c, ui)
    } else {
        sheet(e, &mut c, ui)
    }
}

fn image(e: &mut Editor, c: &mut Canvas<'_>, ui: f64) {
    let t = tone(e);
    let v = e.image_view.affine();
    if e.tool == Tool::Tilt {
        if let Some(p) = e.shown() {
            c.picture(&p, &v, None, None);
        }
        let pts: Vec<Pt> = if e.corners.len() == 4 {
            let mut c4 = [pt(0.0, 0.0); 4];
            c4.copy_from_slice(&e.corners);
            katagami_core::photo::order_corners(c4).to_vec()
        } else {
            e.corners.clone()
        };
        let line: Vec<Pt> = pts.iter().map(|p| v.apply(*p)).collect();
        c.lines(&line, line.len() == 4, pen(PICK, 2.0 * ui as f32));
        for (i, p) in line.iter().enumerate() {
            c.dot(*p, 5.0 * ui, PICK);
            text(
                t,
                c,
                &format!("{}", i + 1),
                *p + pt(9.0, 9.0) * ui,
                t.ink,
                ui,
            );
        }
        return;
    }
    if let Some(p) = e.shown() {
        c.picture(&p, &v, None, None);
    }
}

/// 外形の認識の画面。今の部品の画像だけを大きく出し、切り抜きの外は薄くする。
fn recognizing(e: &mut Editor, c: &mut Canvas<'_>, ui: f64) {
    let t = tone(e);
    let line = |w: f64| (w * ui) as f32;
    let Some(r) = &e.recog else { return };
    let (view, zoom, mask, id) = (r.view.affine(), r.view.zoom, r.mask, r.item().part);
    let found = e.found().map(|f| (f.lines.clone(), f.mask.clone(), f.at));
    let Some(holes) = e.recog.as_ref().map(|r| r.item().holes) else {
        return;
    };
    let Some(p) = e.doc.part(id) else { return };
    let Some(pic) = e.doc.picture(p) else { return };
    let crop: Vec<Pt> = p.crop.iter().map(|q| view.apply(*q)).collect();
    let inside = (!crop.is_empty()).then_some(&crop[..]);
    if inside.is_some() {
        c.picture(pic, &view, None, Some(t.fade));
    }
    match &found {
        Some((_, black, at)) if mask => {
            let to = Affine::translate(*at).then(&view);
            c.picture(black, &to, inside, None);
        }
        _ => c.picture(pic, &view, inside, None),
    }
    if !crop.is_empty() {
        c.lines(&crop, true, pen(t.off, line(1.0)));
    }
    // 手で書いた線は、決めた後も残るので薄く出す
    for l in p.lines.iter().filter(|l| !l.traced) {
        c.path(&l.path, &view, pen(t.base, line(1.0)));
    }
    for l in found.iter().flat_map(|f| f.0.iter()) {
        if !l.inner || holes {
            let color = if l.hole { t.hole } else { t.cut };
            c.path(&l.path, &view, pen(color, line(2.0)));
        } else {
            c.path(&l.path, &view, dash(t.hole, line(1.3), line(4.0)));
        }
    }
    if matches!(e.tool, Tool::Paint | Tool::Erase) {
        let r = katagami_core::input::number(&e.form(crate::Field::Brush)).unwrap_or(20.0) / 2.0;
        let color = if e.tool == Tool::Paint {
            [0, 0, 0, 120]
        } else {
            [255, 120, 60, 140]
        };
        let trail: Vec<Pt> = e.draft.iter().map(|p| view.apply(*p)).collect();
        c.lines(&trail, false, pen(color, (r * 2.0 * zoom) as f32));
        c.path(&Path::circle(e.hover, r), &view, pen(PICK, line(1.5)));
    }
}

fn sheet(e: &mut Editor, c: &mut Canvas<'_>, ui: f64) {
    let t = tone(e);
    let view = e.sheet_view.affine();
    let zoom = e.sheet_view.zoom;
    let line = |w: f64| (w * ui) as f32;
    let all = Rect::new(pt(0.0, 0.0), pt(e.doc.sheet.0, e.doc.sheet.1));
    let screen = |r: Rect| Rect::new(view.apply(r.min), view.apply(r.max));
    let output = e.step == Step::Output;
    // 分ける線と点検は DXF のもの
    let dxf = output && e.out == Out::Dxf;
    let back = if output { t.out_sheet } else { t.sheet };
    c.polygon(&screen(all).corners(), back);
    grid(t.grid, c, &view, all, zoom);
    c.rect(screen(all), pen(t.edge, line(1.0)));

    let ids: Vec<Id> = e.doc.parts.iter().map(|p| p.id).collect();
    // 切り抜き済みの元の画像は、いちばん後ろ
    let mut order = ids.clone();
    order.sort_by_key(|id| !e.doc.part(*id).is_some_and(|p| p.origin));
    for id in order {
        part(e, c, &view, id, output, ui);
    }

    // PDF の画面では、部品を薄めて紙を見やすくする。部品の寸法や枠は出さない
    if e.printing() {
        papers(e, c, &view, all, ui);
        return;
    }

    // 機械が切れる範囲。左下から始まる
    let r = e.set.range;
    let range = Rect::new(pt(0.0, e.doc.sheet.1 - r.1), pt(r.0, e.doc.sheet.1));
    c.rect(screen(range), dash(t.range, line(1.6), line(7.0)));
    let at = view.apply(range.min) + pt(4.0, -19.0) * ui;
    text(
        t,
        c,
        &format!("カット範囲 {} × {} mm", show(r.0), show(r.1)),
        at,
        t.range,
        ui,
    );

    if dxf {
        splits(e, c, &view, ui);
        for i in &e.job().issues {
            if let Some(at) = i.at {
                let p = view.apply(at);
                let color = if i.level == output::Level::Stop {
                    t.cut
                } else {
                    PICK
                };
                c.path(
                    &Path::circle(p, 11.0 * ui),
                    &Affine::IDENTITY,
                    pen(color, line(3.0)),
                );
            }
        }
    }

    // 文字の寸法線は字に重なる。大きさは下の欄に出る
    if e.set.show_dims
        && e.part()
            .is_some_and(|p| p.text.is_none() && (!dxf || p.split.is_none()))
    {
        dims(e, c, &view, ui);
    }
    for id in e.parts.clone() {
        if let Some(b) = e.doc.part(id).and_then(|p| e.doc.bounds(p)) {
            c.rect(
                screen(b).grow(3.0 * ui),
                dash(t.frame, line(1.5), line(4.0)),
            );
        }
    }
    if let Some(h) = e.handle()
        && let Some(b) = e.part().and_then(|p| e.doc.bounds(p))
    {
        let (p, top) = (view.apply(h), view.apply(pt(b.center().x, b.min.y)));
        c.lines(&[p, top], false, pen(t.frame, line(1.2)));
        c.fill_paths(&[Path::circle(p, 6.5 * ui)], &Affine::IDENTITY, [255; 4]);
        c.path(
            &Path::circle(p, 6.5 * ui),
            &Affine::IDENTITY,
            pen(t.frame, line(2.0)),
        );
    }
    points(e, c, &view, ui);
    sweeping(e, c, &view, ui);
    line_box(e, c, &view, ui);
    drafts(e, c, &view, ui);
}

/// 「囲んで消す」で離すと消える線。
fn sweeping(e: &mut Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let t = tone(e);
    let mut by: HashMap<Id, HashSet<Id>> = HashMap::new();
    for (part, line) in e.swept() {
        by.entry(*part).or_default().insert(*line);
    }
    let thick = pen(t.gone, (3.5 * ui) as f32);
    for (id, lines) in by {
        let cuts = e.cuts(id);
        let Some(p) = e.doc.part(id) else { continue };
        let (own, placed) = (e.doc.to_sheet(p).then(view), p.placement().then(view));
        for l in p.lines.iter().filter(|l| lines.contains(&l.id)) {
            c.path(&l.path, &own, thick);
        }
        for l in cuts.iter().filter(|l| lines.contains(&l.line)) {
            c.path(&l.path, &placed, thick);
        }
    }
}

/// 選んでいる線の枠と、大きさを変えるつまみ。
fn line_box(e: &Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let t = tone(e);
    let Some(b) = e.line_box() else { return };
    let line = |w: f64| (w * ui) as f32;
    let edge: Vec<Pt> = b.corners().iter().map(|q| view.apply(*q)).collect();
    c.lines(&edge, true, dash(PICK, line(1.2), line(4.0)));
    for (_, _, at) in b.handles() {
        let at = view.apply(at);
        let half = pt(4.0, 4.0) * ui;
        let knob = Rect::new(at - half, at + half);
        c.polygon(&knob.corners(), [255; 4]);
        c.rect(knob, pen(PICK, line(1.8)));
    }
    let Some((w, h)) = e.sizing() else { return };
    // 指している所のそばに出す。端で切れないように、窓の中に寄せる
    let label = format!("{} × {} mm", show(w), show(h));
    let wide = font().map_or(0.0, |f| f.outline(&label, 13.0 * ui).1);
    let at = view.apply(e.hover) + pt(16.0, 16.0) * ui;
    let at = pt(
        at.x.min(c.w as f64 - wide - 6.0 * ui).max(6.0 * ui),
        at.y.min(c.h as f64 - 24.0 * ui).max(4.0 * ui),
    );
    let back = Rect::new(at - pt(4.0, 2.0) * ui, at + pt(wide + 4.0 * ui, 19.0 * ui));
    c.polygon(&back.corners(), t.sheet);
    text(t, c, &label, at, t.ink, ui);
}

/// 紙の外形、印刷枠、番号、重なり、刷り漏れ。
fn papers(e: &mut Editor, c: &mut Canvas<'_>, view: &Affine, all: Rect, ui: f64) {
    let t = tone(e);
    let checked = e.print_view();
    let line = |w: f64| (w * ui) as f32;
    let screen = |r: Rect| Rect::new(view.apply(r.min), view.apply(r.max));
    c.polygon(&screen(all).corners(), PALE);
    let margin = e.doc.print.margin;
    let list: Vec<(Rect, Rect)> = e
        .doc
        .print
        .sheets
        .iter()
        .map(|s| {
            (
                screen(e.paper_rect(s.rect())),
                screen(e.paper_rect(s.printable(margin))),
            )
        })
        .collect();
    for (i, a) in list.iter().enumerate() {
        for b in &list[i + 1..] {
            let (a, b) = (a.1, b.1);
            let lo = pt(a.min.x.max(b.min.x), a.min.y.max(b.min.y));
            let hi = pt(a.max.x.min(b.max.x), a.max.y.min(b.max.y));
            if lo.x < hi.x && lo.y < hi.y {
                c.polygon(&Rect::new(lo, hi).corners(), SHARED);
            }
        }
    }
    let gaps: Vec<Path> = checked
        .missing
        .iter()
        .map(|r| Path::poly(r.iter().copied(), true))
        .collect();
    c.fill_paths(&gaps, view, MISSING);
    // 線だけの漏れは細くて見えないので、赤い太線でも囲む
    for g in &gaps {
        c.path(g, view, pen(t.cut, line(3.5)));
    }
    for (paper, area) in &list {
        c.rect(*paper, pen([120, 128, 140, 255], line(1.0)));
        c.rect(*area, dash(t.frame, line(1.2), line(5.0)));
    }
    if let Some((paper, _)) = e.sheet.and_then(|i| list.get(i)) {
        c.rect(*paper, pen(PICK, line(3.5)));
    }
    let Some(f) = font() else { return };
    for (i, (paper, _)) in list.iter().enumerate() {
        // 紙が小さく見えるときは、番号も小さくする
        let size = (paper.w().min(paper.h()) / 4.0).clamp(8.0 * ui, 24.0 * ui);
        let label = format!("{}", i + 1);
        let w = f.outline(&label, size).1 + 8.0;
        let at = paper.center() - pt(w, size * 1.35) * 0.5;
        let color = if e.sheet == Some(i) { PICK } else { t.ink };
        c.text(f, &label, at, size, (color, t.back_of_text()));
    }
}

/// 拡大に合わせて間隔の変わる薄い目盛り。
fn grid(color: Rgba, c: &mut Canvas<'_>, view: &Affine, all: Rect, zoom: f64) {
    let step = [1.0, 10.0, 100.0, 1000.0]
        .into_iter()
        .find(|s| s * zoom >= 24.0)
        .unwrap_or(1000.0);
    let (w, h) = (c.w as f64, c.h as f64);
    let (o, end) = (
        view.apply(pt(all.min.x, all.max.y)),
        view.apply(pt(all.max.x, all.min.y)),
    );
    let soft = pen(color, 1.0);
    let first = |from: f64| ((-from) / (step * zoom)).floor().max(0.0) as usize;
    for i in first(o.x)..4000 {
        let x = (o.x + i as f64 * step * zoom).round() + 0.5;
        if x > end.x.min(w) {
            break;
        }
        c.lines(&[pt(x, o.y.min(h)), pt(x, end.y.max(0.0))], false, soft);
    }
    for i in 0..4000 {
        let y = (o.y - i as f64 * step * zoom).round() + 0.5;
        if y < end.y.max(0.0) {
            break;
        }
        if y <= h {
            c.lines(&[pt(o.x.max(0.0), y), pt(end.x.min(w), y)], false, soft);
        }
    }
}

fn part(e: &mut Editor, c: &mut Canvas<'_>, view: &Affine, id: Id, output: bool, ui: f64) {
    let t = tone(e);
    let line = |w: f64| (w * ui) as f32;
    let cuts = e.cuts(id);
    let source = e.doc.part(id).map(|p| p.source);
    let look = source.and_then(|s| e.look(s)).map(|l| l.0);
    let Some(p) = e.doc.part(id) else { return };
    let to_screen = e.doc.to_sheet(p).then(view);
    let picking = matches!(
        e.tool,
        Tool::Lines | Tool::Sweep | Tool::Points | Tool::AddPoint
    );
    if let Some(pic) = &look {
        let crop: Vec<Pt> = p.crop.iter().map(|q| to_screen.apply(*q)).collect();
        let dim = p.origin || output || (picking && !p.lines.is_empty());
        c.picture(
            pic,
            &to_screen,
            (!crop.is_empty()).then_some(&crop[..]),
            dim.then_some(t.fade),
        );
        if !crop.is_empty() && p.lines.is_empty() {
            c.lines(&crop, true, pen(t.off, line(1.0)));
        }
    }
    let name_lines = if p.label.is_some() {
        output::label_lines(&e.doc, p, None, None).0
    } else {
        vec![]
    };
    let up = Affine {
        d: -1.0,
        f: e.doc.sheet.1,
        ..Affine::IDENTITY
    }
    .then(view);
    // 名札の白い地は線より先に塗り、下の線を隠さない
    if look.is_some()
        && let Some(b) = output::label_back(&name_lines)
    {
        c.fill_paths(&[b], &up, t.sheet);
    }
    // 印字の文字は黒く塗る。DXF の画面では、出ないことが分かるように薄くする
    if p.is_print_text() {
        let paths: Vec<Path> = p.lines.iter().map(|l| l.path.clone()).collect();
        let dxf = output && e.out == Out::Dxf;
        // 暗い画面の明るい字は、白い写真の上で読めなくなるので、縁を付ける
        if !e.set.light && !e.printing() {
            for l in &paths {
                c.path(l, &to_screen, pen(t.sheet, line(4.0)));
            }
        }
        c.fill_paths(&paths, &to_screen, if dxf { t.off } else { t.ink });
    }
    // 元の線。広げた幅があるときや、カット線にしていない線が分かるように出す
    if !output && !p.is_print_text() {
        for l in p.lines.iter().filter(|l| e.touches(l.kind)) {
            let widened = match l.kind {
                LineKind::Outer => p.finish.outer != 0.0,
                LineKind::Hole => p.finish.hole != 0.0,
                LineKind::Slit | LineKind::Half | LineKind::Pen => false,
            };
            if !l.on {
                c.path(&l.path, &to_screen, dash(t.off, line(1.3), line(4.0)));
            } else if widened || picking {
                c.path(&l.path, &to_screen, pen(t.base, line(1.0)));
            }
        }
    }
    let placed = p.placement().then(view);
    let divided = output && e.out == Out::Dxf && p.split.is_some();
    for l in cuts.iter() {
        let color = match l.kind {
            LineKind::Outer => t.cut,
            LineKind::Hole => t.hole,
            LineKind::Slit => t.slit,
            LineKind::Half => t.half,
            LineKind::Pen => t.pen,
        };
        // 今の画面で直せない線と、DXF に出さない線は、薄く見せるだけにする
        let work = Work::ALL.iter().position(|w| *w == l.kind.work());
        let left_out = output && e.out == Out::Dxf && !e.set.works[work.unwrap_or(0)];
        let look = if left_out || !e.touches(l.kind) {
            pen([color[0], color[1], color[2], 80], line(1.5))
        } else {
            pen(color, line(if divided { 1.0 } else { 2.0 }))
        };
        c.path(&l.path, &placed, look);
    }
    if e.parts.first() == Some(&id) {
        for l in p.lines.iter().filter(|l| e.lines.contains(&l.id)) {
            c.path(&l.path, &to_screen, pen(PICK, line(3.0)));
        }
    }
    for l in &name_lines {
        c.path(l, &up, pen(t.mark, line(1.0)));
    }
    // 文字の部品は、書いてある文字が名前の代わり
    if let Some(b) = e.doc.bounds(p).filter(|_| p.text.is_none()) {
        let mut name = p.name.clone();
        if p.origin {
            name += "（切り抜き済み）";
        } else if p.own.is_some() {
            name += "【個別の寸法】";
        } else if !e.doc.decided(p) {
            name += "（縮尺 未決定）";
        }
        let at = view.apply(pt(b.min.x, b.max.y)) + pt(0.0, 5.0) * ui;
        text(t, c, &name, at, if p.origin { t.off } else { t.ink }, ui);
    }
}

/// 選んだ部品の、画像 (下と左) と外形 (上と右) の寸法線。
fn dims(e: &Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let t = tone(e);
    let Some(p) = e.part().filter(|p| e.parts.len() == 1 && e.doc.decided(p)) else {
        return;
    };
    let to = e.doc.to_sheet(p);
    // 線のつまみが出ている間は、左右の寸法の数字がつまみに重ならないように離す
    let knobs = e.line_box().is_some();
    let mut one = |b: Rect, color: Rgba, low: bool, gap: (f64, f64)| {
        let q = b.corners().map(|q| to.apply(q));
        let edges: Vec<(Pt, Pt)> = (0..4).map(|i| (q[i], q[(i + 1) % 4])).collect();
        let middle = view.apply(q[0].lerp(q[2], 0.5));
        let mid = |s: &(Pt, Pt)| view.apply(s.0.lerp(s.1, 0.5));
        // 向かい合う 2 辺のうち、画面で外側に来るほうに引く。回した部品でも、辺に沿って測る
        for [a, b] in [[edges[0], edges[2]], [edges[1], edges[3]]] {
            let flat = (a.1 - a.0).unit().x.abs() > 0.7;
            let key = |s: &(Pt, Pt)| if flat { mid(s).y } else { -mid(s).x };
            let s = if (key(&a) > key(&b)) == low { a } else { b };
            let out = (mid(&s) - middle).unit();
            let side = if knobs { gap.1.max(46.0) } else { gap.1 };
            let off = out * (if flat { gap.0 } else { side } * ui);
            let (from, to) = (view.apply(s.0), view.apply(s.1));
            // 小さすぎると、文字だけが重なって読めない
            if from.dist(to) < 24.0 * ui {
                continue;
            }
            // 画面の外の部品の寸法が、端に寄って残らないようにする
            let all = Rect::new(pt(0.0, 0.0), pt(c.w as f64, c.h as f64));
            if !Rect::new(from + off, to + off).touches(&all) {
                continue;
            }
            let thin = pen(color, (1.2 * ui) as f32);
            let (m, n) = (from + off, to + off);
            c.lines(&[m, n], false, thin);
            for (q, r) in [(from, m), (to, n)] {
                c.lines(&[q + out * (3.0 * ui), r + out * (4.0 * ui)], false, thin);
            }
            let label = format!("{} mm", show(s.0.dist(s.1)));
            let half = label.chars().count() as f64 * 3.6 * ui + 4.0 * ui;
            // 上の辺の真ん中には、回すつまみがある
            let along = if flat && !low { 0.25 } else { 0.5 };
            let at = m.lerp(n, along) - pt(half, 9.0 * ui);
            // 端で切れると違う数に読めるので、必ず全部が見える所に書く
            let most = c.w as f64 - half * 2.0 - 4.0 * ui;
            let at = pt(at.x.min(most).max(2.0 * ui), at.y);
            text(t, c, &label, at, color, ui);
        }
    };
    if let Some(b) = e.doc.picture_box(p) {
        one(b, t.dim, true, (36.0, 26.0));
    }
    if let Some(b) = e.doc.outline_box(p) {
        one(b, t.cut, false, (44.0, 26.0));
    }
}

fn splits(e: &mut Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let t = tone(e);
    let up = Affine {
        d: -1.0,
        f: e.doc.sheet.1,
        ..Affine::IDENTITY
    }
    .then(view);
    let line = |w: f64| (w * ui) as f32;
    if !e.dragging() {
        let m = e.set.material();
        for (id, r) in e.pieces().iter() {
            if let Ok(r) = r {
                // 紙の上の大きさは、実測の補正の分だけ小さく見える
                let paper = e.doc.part(*id).and_then(|p| p.split.as_ref());
                let paper = paper.map(|s| pt(s.paper.0 / m.x, s.paper.1 / m.y));
                pieces(t, r, paper, c, &up, ui);
            }
        }
    }
    let Some(b) = e.parts.first().copied().and_then(|id| e.cut_bounds(id)) else {
        return;
    };
    let far = 18.0 / e.sheet_view.zoom;
    for (x, _, v) in e.joint_lines() {
        let (p, q) = if x {
            (pt(v, b.min.y - far), pt(v, b.max.y + far))
        } else {
            (pt(b.min.x - far, v), pt(b.max.x + far, v))
        };
        let (p, q) = (view.apply(p), view.apply(q));
        c.lines(&[p, q], false, dash(t.joint, line(2.5), line(8.0)));
        c.dot(p, 5.0 * ui, t.joint);
        let from_edge = if x { v - b.min.x } else { b.max.y - v };
        let at = if x {
            p + pt(9.0, -14.0) * ui
        } else {
            p + pt(4.0, -24.0) * ui
        };
        text(t, c, &format!("{} mm", show(from_edge)), at, t.joint, ui);
    }
}

fn pieces(t: &Tone, r: &Pieces, paper: Option<Pt>, c: &mut Canvas<'_>, up: &Affine, ui: f64) {
    let line = |w: f64| (w * ui) as f32;
    // 使う紙の枠。片の真ん中に置いて、余りが分かるようにする
    if let Some(size) = paper {
        for p in &r.list {
            let at = p.bounds.center() - size * 0.5;
            let frame = Path::rect(Rect::new(at, at + size));
            c.path(&frame, up, pen(t.paper_edge, line(1.0)));
        }
    }
    // 重ねる所は、2 枚分の塗りが重なって濃く見える
    for p in &r.list {
        let paths: Vec<Path> = p
            .lines
            .iter()
            .filter(|l| l.0 != Layer::Mark && !output::on_surface(l.0) && l.1.closed)
            .map(|l| l.1.clone())
            .collect();
        c.fill_paths(&paths, up, [70, 130, 230, 40]);
    }
    for p in &r.list {
        for (layer, path, _) in &p.lines {
            let pen = match layer {
                Layer::Mark => pen(t.mark, line(1.5)),
                Layer::Hole => pen(t.hole, line(1.5)),
                Layer::Slit => pen(t.slit, line(1.5)),
                Layer::Half => pen(t.half, line(1.5)),
                Layer::Pen => pen(t.pen, line(1.5)),
                _ => pen(t.cut, line(1.5)),
            };
            c.path(path, up, pen);
        }
        let at = up.apply(p.bounds.center());
        text(
            t,
            c,
            &format!("{} / {}", p.no, r.list.len()),
            at,
            t.ink,
            ui * 1.3,
        );
    }
}

fn points(e: &Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let t = tone(e);
    if !matches!(e.tool, Tool::Points | Tool::AddPoint) {
        return;
    }
    let Some(p) = e.part() else { return };
    let Some(l) = e.lines.first().and_then(|l| p.line(*l)) else {
        return;
    };
    let m = e.doc.to_sheet(p).then(view);
    let screen = Rect::new(pt(-10.0, -10.0), pt(c.w as f64 + 10.0, c.h as f64 + 10.0));
    if e.dots_shown() {
        for v in &l.path.v {
            let q = m.apply(v.p);
            if screen.contains(q) {
                c.dot(q, 3.5 * ui, t.frame);
            }
        }
    }
    // 選んだ点は、点の印を出さないときも大きく描く
    for v in e.points.iter().filter_map(|i| l.path.v.get(*i)) {
        let q = m.apply(v.p);
        if screen.contains(q) {
            c.dot(q, 5.5 * ui, PICK);
        }
    }
}

fn drafts(e: &Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let t = tone(e);
    let line = |w: f64| (w * ui) as f32;
    if let Some(r) = e.band_rect() {
        let r = Rect::new(view.apply(r.min), view.apply(r.max));
        let (fill, edge) = if e.tool == Tool::Sweep {
            ([t.gone[0], t.gone[1], t.gone[2], 30], t.gone)
        } else {
            ([30, 100, 220, 30], t.frame)
        };
        c.polygon(&r.corners(), fill);
        c.rect(r, dash(edge, line(1.2), line(4.0)));
    }
    let several = matches!(e.tool, Tool::CropPoly | Tool::Poly | Tool::Polyline);
    if several && !e.draft.is_empty() {
        let mut d: Vec<Pt> = e.draft.iter().map(|p| view.apply(*p)).collect();
        let next = if e.tool == Tool::Polyline {
            e.aim
        } else {
            e.hover
        };
        d.push(view.apply(next));
        c.lines(&d, false, pen(PICK, line(2.0)));
        d.pop();
        d.iter().for_each(|p| c.dot(*p, 4.0 * ui, PICK));
    } else if matches!(e.tool, Tool::Line | Tool::Arc) {
        // 始点を置く前から、吸い付く所を見せる
        c.dot(view.apply(e.aim), 4.0 * ui, PICK);
        if e.draft.is_empty() {
            return;
        }
        for q in &e.draft {
            c.dot(view.apply(*q), 4.0 * ui, PICK);
        }
        if let Some(p) = e.preview() {
            c.path(&p, view, pen(PICK, line(2.0)));
            let at = view.apply(e.aim) + pt(12.0, 12.0) * ui;
            text(t, c, &format!("{} mm", show(p.length())), at, t.ink, ui);
        }
    } else if let Some(p) = e.draft_path() {
        c.path(&p, view, pen(PICK, line(2.0)));
        if let Some(b) = p
            .bounds()
            .filter(|_| matches!(e.tool, Tool::Rect | Tool::Circle))
        {
            let at = view.apply(pt(b.min.x, b.max.y)) + pt(0.0, 6.0) * ui;
            let s = if e.tool == Tool::Circle {
                format!("直径 {} mm", show(b.w()))
            } else {
                format!("{} × {} mm", show(b.w()), show(b.h()))
            };
            text(t, c, &s, at, t.ink, ui);
        }
    }
    let m: Vec<Pt> = e.measure.iter().map(|p| view.apply(*p)).collect();
    // 向きを決めて測るときは、1 点目を通る薄い案内線を出す
    if let Some(&o) = m.first() {
        let far = 10_000.0 * ui;
        // 45 度は、2 点目の側の斜め。2 点目がまだなければ、両方の斜め
        let slant = m.get(1).map(|b| (b.x - o.x) * (b.y - o.y));
        let along: &[(f64, f64)] = match e.measure_dir {
            Dir::Free => &[],
            Dir::Flat => &[(1.0, 0.0)],
            Dir::Upright => &[(0.0, 1.0)],
            Dir::Slant => match slant {
                Some(s) if s > 0.0 => &[(1.0, 1.0)],
                Some(s) if s < 0.0 => &[(1.0, -1.0)],
                _ => &[(1.0, 1.0), (1.0, -1.0)],
            },
        };
        for &(x, y) in along {
            let d = pt(x, y) * far;
            c.lines(
                &[o - d, o + d],
                false,
                pen([t.mark[0], t.mark[1], t.mark[2], 90], line(1.0)),
            );
        }
    }
    c.lines(&m, false, pen(t.mark, line(2.0)));
    m.iter().for_each(|p| c.dot(*p, 5.0 * ui, t.mark));
    if let [a, b] = e.measure[..] {
        let at = view.apply(a.lerp(b, 0.5)) + pt(8.0, 8.0) * ui;
        let sure = e.part().is_none_or(|p| e.doc.decided(p));
        text(
            t,
            c,
            &format!(
                "{} {} mm",
                if sure { "2 点" } else { "仮に" },
                show(a.dist(b))
            ),
            at,
            t.mark,
            ui,
        );
    }
}
