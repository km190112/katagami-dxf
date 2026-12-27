//! 作業シートと、補正中の画像を描く。

use crate::editor::Editor;
use crate::{Step, Tool};
use katagami_core::cut::Pieces;
use katagami_core::doc::{Id, LineKind};
use katagami_core::dxf::Layer;
use katagami_core::geom::{Affine, Path, Pt, Rect, pt};
use katagami_core::input::show;
use katagami_core::label::Font;
use katagami_core::output;
use katagami_core::raster::Rgba;
use katagami_core::view::{Canvas, Pen, pen};
use std::sync::OnceLock;

const BACK: Rgba = [226, 230, 236, 255];
const CUT: Rgba = [214, 40, 40, 255];
const HOLE: Rgba = [200, 60, 160, 255];
const BASE: Rgba = [70, 110, 190, 255];
const OFF: Rgba = [130, 140, 155, 255];
const PICK: Rgba = [255, 140, 0, 255];
const FRAME: Rgba = [30, 100, 220, 255];
const RANGE: Rgba = [30, 150, 80, 255];
const JOINT: Rgba = [0, 110, 230, 255];
const MARK: Rgba = [120, 60, 200, 255];
const INK: Rgba = [30, 35, 45, 255];
/// 画像の寸法線
const DIM: Rgba = [90, 100, 112, 255];

const fn dash(color: Rgba, width: f32, dash: f32) -> Pen {
    Pen { color, width, dash }
}

fn font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(Font::system).as_ref()
}

fn text(c: &mut Canvas<'_>, s: &str, at: Pt, color: Rgba, ui: f64) {
    if let Some(f) = font() {
        c.text(f, s, at, 13.0 * ui, color);
    }
}

/// `ui` は画面の拡大率 (150% 表示なら 1.5)。
pub fn draw(e: &mut Editor, out: &mut [u8], w: u32, h: u32, ui: f64) {
    let mut c = Canvas { out, w, h };
    c.fill(BACK);
    if e.in_image() {
        image(e, &mut c, ui)
    } else {
        sheet(e, &mut c, ui)
    }
}

fn image(e: &mut Editor, c: &mut Canvas<'_>, ui: f64) {
    let v = e.image_view.affine();
    if e.tool == Tool::Tilt {
        if let Some(p) = e.shown() {
            c.picture(p, &v, None, false);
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
            text(c, &format!("{}", i + 1), *p + pt(9.0, 9.0) * ui, INK, ui);
        }
        return;
    }
    if e.mask_on {
        if let Some((m, _)) = e.mask() {
            c.picture(&m, &v, None, false);
        }
    } else if let Some(p) = e.shown() {
        c.picture(p, &v, None, false);
    }
    if matches!(e.tool, Tool::Paint | Tool::Erase) {
        let r = katagami_core::input::number(&e.form(crate::Field::Brush)).unwrap_or(20.0) / 2.0;
        let color = if e.tool == Tool::Paint {
            [0, 0, 0, 120]
        } else {
            [255, 120, 60, 140]
        };
        let line: Vec<Pt> = e.draft.iter().map(|p| v.apply(*p)).collect();
        c.lines(
            &line,
            false,
            pen(color, (r * 2.0 * e.image_view.zoom) as f32),
        );
        c.path(&Path::circle(e.hover, r), &v, pen(PICK, 1.5 * ui as f32));
    }
}

fn sheet(e: &mut Editor, c: &mut Canvas<'_>, ui: f64) {
    let view = e.sheet_view.affine();
    let zoom = e.sheet_view.zoom;
    let line = |w: f64| (w * ui) as f32;
    let all = Rect::new(pt(0.0, 0.0), pt(e.doc.sheet.0, e.doc.sheet.1));
    let screen = |r: Rect| Rect::new(view.apply(r.min), view.apply(r.max));
    c.polygon(&screen(all).corners(), [255; 4]);
    grid(c, &view, all, zoom);
    c.rect(screen(all), pen([150, 158, 170, 255], line(1.0)));

    let ids: Vec<Id> = e.doc.parts.iter().map(|p| p.id).collect();
    let output = e.step == Step::Output;
    // 切り抜き済みの元の画像は、いちばん後ろ
    let mut order = ids.clone();
    order.sort_by_key(|id| !e.doc.part(*id).is_some_and(|p| p.origin));
    for id in order {
        part(e, c, &view, id, output, ui);
    }

    // 機械が切れる範囲。左下から始まる
    let r = e.set.range;
    let range = Rect::new(pt(0.0, e.doc.sheet.1 - r.1), pt(r.0, e.doc.sheet.1));
    c.rect(screen(range), dash(RANGE, line(1.6), line(7.0)));
    let at = view.apply(range.min) + pt(4.0, -19.0) * ui;
    text(
        c,
        &format!("カット範囲 {} × {} mm", show(r.0), show(r.1)),
        at,
        RANGE,
        ui,
    );

    if output {
        splits(e, c, &view, ui);
        for i in &e.job().issues {
            if let Some(at) = i.at {
                let p = view.apply(at);
                let color = if i.level == output::Level::Stop {
                    CUT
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

    if e.set.show_dims
        && e.part()
            .is_some_and(|p| e.step != Step::Output || p.split.is_none())
    {
        dims(e, c, &view, ui);
    }
    for id in e.parts.clone() {
        if let Some(b) = e.doc.part(id).and_then(|p| e.doc.bounds(p)) {
            c.rect(screen(b).grow(3.0 * ui), dash(FRAME, line(1.5), line(4.0)));
        }
    }
    if let Some(h) = e.handle()
        && let Some(b) = e.part().and_then(|p| e.doc.bounds(p))
    {
        let (p, top) = (view.apply(h), view.apply(pt(b.center().x, b.min.y)));
        c.lines(&[p, top], false, pen(FRAME, line(1.2)));
        c.fill_paths(&[Path::circle(p, 6.5 * ui)], &Affine::IDENTITY, [255; 4]);
        c.path(
            &Path::circle(p, 6.5 * ui),
            &Affine::IDENTITY,
            pen(FRAME, line(2.0)),
        );
    }
    points(e, c, &view, ui);
    drafts(e, c, &view, ui);
}

/// 拡大に合わせて間隔の変わる薄い目盛り。
fn grid(c: &mut Canvas<'_>, view: &Affine, all: Rect, zoom: f64) {
    let step = [1.0, 10.0, 100.0, 1000.0]
        .into_iter()
        .find(|s| s * zoom >= 24.0)
        .unwrap_or(1000.0);
    let (w, h) = (c.w as f64, c.h as f64);
    let (o, end) = (
        view.apply(pt(all.min.x, all.max.y)),
        view.apply(pt(all.max.x, all.min.y)),
    );
    let soft = pen([232, 236, 242, 255], 1.0);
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
    let line = |w: f64| (w * ui) as f32;
    let cuts = e.cuts(id);
    let Some(p) = e.doc.part(id) else { return };
    let to_screen = e.doc.to_sheet(p).then(view);
    let picking = matches!(e.tool, Tool::Lines | Tool::Points);
    if let Some(pic) = e.doc.picture(p) {
        let crop: Vec<Pt> = p.crop.iter().map(|q| to_screen.apply(*q)).collect();
        let dim = p.origin || output || (picking && !p.lines.is_empty());
        c.picture(
            pic,
            &to_screen,
            (!crop.is_empty()).then_some(&crop[..]),
            dim,
        );
        if !crop.is_empty() && p.lines.is_empty() {
            c.lines(&crop, true, pen(OFF, line(1.0)));
        }
    }
    // 元の線。広げた幅があるときや、カット線にしていない線が分かるように出す
    if !output {
        for l in p.lines.iter() {
            let widened = if l.kind == LineKind::Hole {
                p.finish.hole
            } else {
                p.finish.outer
            } != 0.0;
            if !l.on {
                c.path(&l.path, &to_screen, dash(OFF, line(1.3), line(4.0)));
            } else if widened || picking {
                c.path(&l.path, &to_screen, pen(BASE, line(1.0)));
            }
        }
    }
    let placed = p.placement().then(view);
    let divided = output && p.split.is_some();
    for l in cuts.iter() {
        let color = if l.kind == LineKind::Hole { HOLE } else { CUT };
        c.path(
            &l.path,
            &placed,
            pen(color, line(if divided { 1.0 } else { 2.0 })),
        );
    }
    if e.parts.first() == Some(&id) {
        for l in p.lines.iter().filter(|l| e.lines.contains(&l.id)) {
            c.path(&l.path, &to_screen, pen(PICK, line(3.0)));
        }
    }
    if p.label.is_some() {
        let up = Affine {
            d: -1.0,
            f: e.doc.sheet.1,
            ..Affine::IDENTITY
        }
        .then(view);
        for l in output::label_lines(&e.doc, p, None, None).0 {
            c.path(&l, &up, pen(MARK, line(1.0)));
        }
    }
    if let Some(b) = e.doc.bounds(p) {
        let mut name = p.name.clone();
        if p.origin {
            name += "（切り抜き済み）";
        } else if p.own.is_some() {
            name += "【個別の寸法】";
        } else if !e.doc.decided(p) {
            name += "（縮尺 未決定）";
        }
        let at = view.apply(pt(b.min.x, b.max.y)) + pt(0.0, 5.0) * ui;
        text(c, &name, at, if p.origin { OFF } else { INK }, ui);
    }
}

/// 選んだ部品の、画像 (下と左) と外形 (上と右) の寸法線。
fn dims(e: &Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let Some(p) = e.part().filter(|p| e.parts.len() == 1 && e.doc.decided(p)) else {
        return;
    };
    let to = e.doc.to_sheet(p);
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
            let off = out * (if flat { gap.0 } else { gap.1 } * ui);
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
            let t = if flat && !low { 0.25 } else { 0.5 };
            let at = m.lerp(n, t) - pt(half, 9.0 * ui);
            // 端で切れると違う数に読めるので、必ず全部が見える所に書く
            let most = c.w as f64 - half * 2.0 - 4.0 * ui;
            let at = pt(at.x.min(most).max(2.0 * ui), at.y);
            text(c, &label, at, color, ui);
        }
    };
    if let Some(b) = e.doc.picture_box(p) {
        one(b, DIM, true, (36.0, 26.0));
    }
    if let Some(b) = e.doc.outline_box(p) {
        one(b, CUT, false, (44.0, 26.0));
    }
}

fn splits(e: &mut Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let up = Affine {
        d: -1.0,
        f: e.doc.sheet.1,
        ..Affine::IDENTITY
    }
    .then(view);
    let line = |w: f64| (w * ui) as f32;
    if !e.dragging() {
        for (_, r) in e.pieces().iter() {
            if let Ok(r) = r {
                pieces(r, c, &up, ui);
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
        c.lines(&[p, q], false, dash(JOINT, line(2.5), line(8.0)));
        c.dot(p, 5.0 * ui, JOINT);
        let from_edge = if x { v - b.min.x } else { b.max.y - v };
        let at = if x {
            p + pt(9.0, -14.0) * ui
        } else {
            p + pt(4.0, -24.0) * ui
        };
        text(c, &format!("{} mm", show(from_edge)), at, JOINT, ui);
    }
}

fn pieces(r: &Pieces, c: &mut Canvas<'_>, up: &Affine, ui: f64) {
    let line = |w: f64| (w * ui) as f32;
    // 重ねる所は、2 枚分の塗りが重なって濃く見える
    for p in &r.list {
        let paths: Vec<Path> = p
            .lines
            .iter()
            .filter(|l| l.0 != Layer::Mark && l.1.closed)
            .map(|l| l.1.clone())
            .collect();
        c.fill_paths(&paths, up, [70, 130, 230, 40]);
    }
    for p in &r.list {
        for (layer, path) in &p.lines {
            let pen = match layer {
                Layer::Mark => pen(MARK, line(1.5)),
                Layer::Hole => pen(HOLE, line(1.5)),
                _ => pen(CUT, line(1.5)),
            };
            c.path(path, up, pen);
        }
        let at = up.apply(p.bounds.center());
        text(
            c,
            &format!("{} / {}", p.no, r.list.len()),
            at,
            INK,
            ui * 1.3,
        );
    }
}

fn points(e: &Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    if e.tool != Tool::Points {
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
                c.dot(q, 3.5 * ui, FRAME);
            }
        }
    }
    if let Some(v) = e.point.and_then(|i| l.path.v.get(i)) {
        c.dot(m.apply(v.p), 5.5 * ui, PICK);
    }
}

fn drafts(e: &Editor, c: &mut Canvas<'_>, view: &Affine, ui: f64) {
    let line = |w: f64| (w * ui) as f32;
    if let Some(r) = e.band_rect() {
        let r = Rect::new(view.apply(r.min), view.apply(r.max));
        c.polygon(&r.corners(), [30, 100, 220, 30]);
        c.rect(r, dash(FRAME, line(1.2), line(4.0)));
    }
    let several = matches!(e.tool, Tool::CropPoly | Tool::Poly | Tool::Polyline);
    if several && !e.draft.is_empty() {
        let mut d: Vec<Pt> = e.draft.iter().map(|p| view.apply(*p)).collect();
        d.push(view.apply(e.hover));
        c.lines(&d, false, pen(PICK, line(2.0)));
        d.pop();
        d.iter().for_each(|p| c.dot(*p, 4.0 * ui, PICK));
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
            text(c, &s, at, INK, ui);
        }
    }
    let m: Vec<Pt> = e.measure.iter().map(|p| view.apply(*p)).collect();
    c.lines(&m, false, pen(MARK, line(2.0)));
    m.iter().for_each(|p| c.dot(*p, 5.0 * ui, MARK));
    if let [a, b] = e.measure[..] {
        let at = view.apply(a.lerp(b, 0.5)) + pt(8.0, 8.0) * ui;
        let sure = e.part().is_none_or(|p| e.doc.decided(p));
        text(
            c,
            &format!(
                "{} {} mm",
                if sure { "2 点" } else { "仮に" },
                show(a.dist(b))
            ),
            at,
            MARK,
            ui,
        );
    }
}
