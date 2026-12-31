//! 画面で行う操作を、画面なしで通す。

use super::*;
use katagami_core::dxf::Imported;
use katagami_core::text::TextKind;

fn png(w: u32, h: u32, dark: impl Fn(Pt) -> bool) -> Vec<u8> {
    let px: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            // 縁をなめらかにする
            let n = (0..16).filter(|k| {
                dark(pt(
                    (i % w) as f64 + ((k % 4) as f64 + 0.5) / 4.0,
                    (i / w) as f64 + ((k / 4) as f64 + 0.5) / 4.0,
                ))
            });
            let g = (230 - n.count() * 200 / 16) as u8;
            [g, g, g, 255]
        })
        .collect();
    store::to_png(w, h, &px).unwrap()
}

/// 4 画素 = 1 mm。100 mm の四角と、直径 50 mm の円。
fn card() -> Vec<u8> {
    png(900, 600, |p| {
        Rect::new(pt(80.0, 90.0), pt(480.0, 490.0)).contains(p) || p.dist(pt(700.0, 300.0)) < 100.0
    })
}

fn editor() -> Editor {
    let mut e = Editor::new(Settings::default());
    e.resize(1200, 800);
    e
}
fn open(e: &mut Editor, name: &str, bytes: Vec<u8>) -> Id {
    e.import_bytes(name, bytes).unwrap();
    e.parts[0]
}
/// 画像の画素を、シートの場所に直す。
fn at(e: &Editor, part: Id, x: f64, y: f64) -> Pt {
    e.doc.to_sheet(e.doc.part(part).unwrap()).apply(pt(x, y))
}
fn drag(e: &mut Editor, a: Pt, b: Pt) {
    let v = e.view();
    e.down(v.to_screen(a), Button::Left, Mods::default());
    e.moved(v.to_screen(a.lerp(b, 0.5)), false);
    e.moved(v.to_screen(b), false);
    e.up(v.to_screen(b));
    e.last_down = None;
}
fn click(e: &mut Editor, a: Pt) {
    drag(e, a, a);
}
fn double(e: &mut Editor, a: Pt) {
    let p = e.view().to_screen(a);
    for _ in 0..2 {
        e.down(p, Button::Left, Mods::default());
        e.up(p);
    }
}
fn json(e: &Editor) -> String {
    serde_json::to_string(&e.doc).unwrap()
}
fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("型紙の試験 髙_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn read(f: &FilePath) -> Imported {
    dxf::read(&std::fs::read(f).unwrap(), None).unwrap()
}
/// 縮尺を決めて外形を取った、100 mm の四角と円。
fn ready() -> (Editor, Id) {
    let mut e = editor();
    let p = open(&mut e, "型紙.png", card());
    e.go(Step::Arrange);
    e.measure = vec![at(&e, p, 80.0, 90.0), at(&e, p, 480.0, 90.0)];
    e.set(Field::Measure, 0, "10cm");
    e.run(Cmd::MeasureAll, 0);
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    (e, p)
}

#[test]
fn 写真を開いて実寸の_dxf_にするまで() {
    // T1・T11 (日本語の名前)
    let dir = folder("一本通す");
    let src = dir.join("写真 髙橋①.png");
    std::fs::write(&src, card()).unwrap();
    let mut e = editor();
    e.import(&src).unwrap();
    let p = e.parts[0];
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    // 縮尺を決めないと、出力は止まる
    e.go(Step::Output);
    assert!(e.export_to(&dir.join("だめ.dxf")).is_err());
    e.go(Step::Arrange);
    e.pick(Tool::Measure);
    e.wheel(pt(600.0, 400.0), 300.0);
    let (a, b) = (at(&e, p, 80.0, 90.0), at(&e, p, 480.0, 90.0));
    click(&mut e, a);
    click(&mut e, b);
    assert_eq!(e.measure.len(), 2);
    e.set(Field::Measure, 0, "100");
    e.run(Cmd::MeasureAll, 0);
    assert!(!e.alert, "{}", e.message);
    // 大きさを変えたので、線は取り直す
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    e.go(Step::Output);
    assert!(!e.job().blocked());
    let files = e.export_to(&dir.join("型紙 ①.dxf")).unwrap();
    assert_eq!(files, [dir.join("型紙 ①.dxf")]);
    let r = read(&files[0]);
    let mut w: Vec<(f64, f64)> = r
        .paths
        .iter()
        .map(|p| p.bounds().map(|b| (b.w(), b.h())).unwrap())
        .collect();
    w.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(w.len(), 2);
    for (got, want) in w.iter().zip([50.0, 100.0]) {
        assert!(
            (got.0 - want).abs() < 0.1 && (got.1 - want).abs() < 0.1,
            "{w:?}"
        );
    }
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        2,
        "書きかけのファイルが残った"
    );
}

#[test]
fn 画面の拡大は_寸法を変えない() {
    // T23
    let (mut e, _) = ready();
    let before = dxf::write_with(&e.job().sheets[0].shapes, &Default::default());
    for d in [9000.0, -30000.0, 500.0] {
        e.wheel(pt(300.0, 200.0), d);
    }
    e.stale();
    assert_eq!(
        dxf::write_with(&e.job().sheets[0].shapes, &Default::default()),
        before
    );
}

#[test]
fn 画像も部品も線も点も_消して元に戻せる() {
    // T26
    let (mut e, p) = ready();
    let before = json(&e);
    let check = |e: &mut Editor, what: &str| {
        assert_ne!(json(e), before, "{what} が消えていない: {}", e.message);
        e.run(Cmd::Undo, 0);
        assert_eq!(json(e), before, "{what} が元に戻らない");
    };
    e.go(Step::Arrange);
    e.select(p, false);
    e.run(Cmd::Delete, 0);
    check(&mut e, "部品");
    let s = e.doc.sources[0].id;
    e.run(Cmd::DeleteSource, s as i32);
    assert!(e.doc.sources.is_empty());
    check(&mut e, "画像");
    e.go(Step::Shape);
    e.pick(Tool::Lines);
    e.run(Cmd::Fit, 0);
    let edge = at(&e, p, 80.0, 300.0);
    click(&mut e, edge);
    assert_eq!(e.lines.len(), 1, "線を選べない");
    e.run(Cmd::Delete, 0);
    check(&mut e, "線");
    // 角の点
    e.pick(Tool::Points);
    click(&mut e, edge);
    e.run(Cmd::FitSelected, 0);
    let corner = at(&e, p, 80.0, 90.0);
    click(&mut e, corner);
    assert!(!e.points.is_empty(), "点を選べない");
    e.run(Cmd::Delete, 0);
    check(&mut e, "点");
    assert!(e.can_redo());
}

#[test]
fn 点を動かし_足せる() {
    let (mut e, p) = ready();
    e.pick(Tool::Points);
    let edge = at(&e, p, 80.0, 300.0);
    click(&mut e, edge);
    e.run(Cmd::FitSelected, 0);
    let n = e.line().unwrap().v.len();
    double(&mut e, edge);
    assert_eq!(e.line().unwrap().v.len(), n + 1);
    let to = edge - pt(12.0, 0.0);
    drag(&mut e, edge, to);
    let w = e.line().unwrap().bounds().unwrap().w() / 4.0;
    assert!((w - 112.0).abs() < 0.3, "{w}");
}

#[test]
fn 囲んで切り抜き_並べて_まとめて認識する() {
    let mut e = editor();
    let whole = open(&mut e, "2 つ.png", card());
    e.go(Step::Arrange);
    e.pick(Tool::CropRect);
    let (a, b) = (at(&e, whole, 40.0, 50.0), at(&e, whole, 540.0, 550.0));
    drag(&mut e, a, b);
    let first = e.parts[0];
    assert_ne!(first, whole, "{}", e.message);
    // 多角形で囲む。最後はダブルクリック
    e.pick(Tool::CropPoly);
    e.select(whole, false);
    for (x, y) in [(570.0, 150.0), (840.0, 150.0), (840.0, 450.0)] {
        let q = at(&e, whole, x, y);
        click(&mut e, q);
    }
    let q = at(&e, whole, 570.0, 450.0);
    double(&mut e, q);
    let second = e.parts[0];
    assert!(
        second != whole && second != first && e.draft.is_empty(),
        "{}",
        e.message
    );
    e.go(Step::Shape);
    e.run(Cmd::TraceAll, 0);
    let lines = |e: &Editor, id| e.doc.part(id).unwrap().lines.len();
    assert_eq!(
        (lines(&e, whole), lines(&e, first), lines(&e, second)),
        (0, 1, 1)
    );
    // 枠をカット線に変えられる (OL-13)
    e.select(first, false);
    e.run(Cmd::FrameToLine, 0);
    assert_eq!(e.cuts(first).len(), 1);
    let b = e.cut_bounds(first).unwrap();
    assert!((b.w() - 500.0 * e.doc.global_mm).abs() < 0.01 * b.w());
}

#[test]
fn 部品を動かし_回し_そろえ_反転する() {
    let (mut e, p) = ready();
    e.go(Step::Arrange);
    e.run(Cmd::Fit, 0);
    let c = at(&e, p, 300.0, 300.0);
    let before = e.doc.part(p).unwrap().pos;
    drag(&mut e, c, c + pt(200.0, -100.0));
    let moved = e.doc.part(p).unwrap().pos - before;
    assert!(moved.dist(pt(200.0, -100.0)) < 1e-6, "{moved:?}");
    // つまみで 90 度回す
    let (h, pos) = (e.handle().unwrap(), e.doc.part(p).unwrap().pos);
    let r = h.dist(pos);
    drag(&mut e, h, pos + pt(r, 0.0));
    let rot = e.doc.part(p).unwrap().rot;
    assert!((rot - 90.0).abs() <= 1.0, "{rot}");
    e.set(Field::Rot, 0, "90");
    // 1 つだけなら、カット範囲の左下にそろう
    e.run(Cmd::AlignLeft, 0);
    e.run(Cmd::AlignBottom, 0);
    let at = e.place_of(p).unwrap();
    assert!(at.0.abs() < 1e-6 && at.1.abs() < 1e-6, "{at:?}");
    e.set(Field::PosX, 0, "12.5");
    assert!((e.place_of(p).unwrap().0 - 12.5).abs() < 1e-6);
    e.run(Cmd::FlipCopy, 0);
    assert_eq!(e.doc.parts.len(), 2);
    let copy = e.parts[0];
    let (a, b) = (e.cut_bounds(p).unwrap(), e.cut_bounds(copy).unwrap());
    assert!(!a.touches(&b) && (a.w() - b.w()).abs() < 1e-6);
}

#[test]
fn 回した部品を反転しても_見たままの左右が入れ替わる() {
    let mut e = editor();
    let l = Path::poly(
        [
            (0., 0.),
            (100., 0.),
            (100., 20.),
            (30., 20.),
            (30., 60.),
            (0., 60.),
        ]
        .map(|(x, y)| pt(x, y)),
        true,
    );
    let id = e
        .edit(|d| Ok(d.add_lines("L", vec![(l, true)], false)))
        .flatten()
        .unwrap();
    e.select(id, false);
    e.set(Field::Rot, 0, "30");
    let shape = |e: &mut Editor| {
        let m = e.doc.part(id).unwrap().placement();
        e.cuts(id)[0].path.transform(&m, 1e-6)
    };
    let (before, x) = (shape(&mut e), e.doc.part(id).unwrap().pos.x);
    e.run(Cmd::FlipX, 0);
    let after = shape(&mut e);
    for v in &before.v {
        let m = pt(2.0 * x - v.p.x, v.p.y);
        assert!(after.v.iter().any(|w| w.p.dist(m) < 1e-6));
    }
}

#[test]
fn 分割して_線を動かし_重ね幅を_cm_で入れる() {
    // T14・T15
    let mut e = editor();
    e.set(Field::ShapeW, 0, "400");
    e.set(Field::ShapeH, 0, "30cm");
    e.run(Cmd::PutRect, 0);
    e.go(Step::Output);
    e.run(Cmd::Paper, 1);
    e.set(Field::Overlap, 0, "1cm");
    assert_eq!(e.set.overlap, 10.0);
    e.run(Cmd::SplitOn, 0);
    assert!(!e.alert, "{}", e.message);
    let id = e.parts[0];
    let all = e.pieces();
    let list = &all[0].1.as_ref().unwrap().list;
    assert!(
        list.len() >= 4
            && list
                .iter()
                .all(|p| p.bounds.w() <= 297.0 + 1e-6 && p.bounds.h() <= 210.0 + 1e-6)
    );
    assert!(e.job().issues.is_empty(), "{:?}", e.job().issues);
    // 画面の線をつかんで動かす
    let (_, _, v) = e.joint_lines().into_iter().find(|j| j.0).unwrap();
    let y = e.cut_bounds(id).unwrap().center().y + 17.0;
    let old = e.doc.part(id).unwrap().split.as_ref().unwrap().x[0].at;
    drag(&mut e, pt(v, y), pt(v - 9.0, y));
    let now = e.doc.part(id).unwrap().split.as_ref().unwrap().x[0].at;
    assert!((old - now - 9.0).abs() <= 1.0, "{old} {now}");
    // 使えない値は、理由を示して受け付けない
    for (f, t) in [
        (Field::JointAt, "500"),
        (Field::JointAt, "0"),
        (Field::JointOverlap, "-1"),
        (Field::Overlap, "-5"),
    ] {
        let before = json(&e);
        e.set(f, 0, t);
        assert!(e.alert && !e.message.is_empty(), "{f:?} {t}");
        assert_eq!(json(&e), before);
        e.say("");
    }
    e.set(Field::JointMarks, 0, "50、150、250");
    assert_eq!(
        e.doc.part(id).unwrap().split.as_ref().unwrap().x[0].marks,
        [50.0, 150.0, 250.0]
    );
    e.set(Field::Cols, 0, "3");
    e.run(Cmd::Equal, 0);
    assert_eq!(e.doc.part(id).unwrap().split.as_ref().unwrap().x.len(), 2);
    e.run(Cmd::JointY, 0);
    e.run(Cmd::SplitOff, 0);
    assert_eq!(e.job().sheets.len(), 1);
}

#[test]
fn 画像だけの縮尺は_全体を変えても残り_数を知らせる() {
    // T22・T25。点は後から動かせる (SC-8)
    let mut e = editor();
    let a = open(&mut e, "1.png", card());
    let b = open(&mut e, "2.png", card());
    e.go(Step::Shape);
    e.run(Cmd::TraceAll, 0);
    let other = e.doc.size(e.doc.part(b).unwrap()).unwrap().0;
    e.select(a, false);
    e.pick(Tool::Measure);
    e.measure = vec![at(&e, a, 80.0, 90.0), at(&e, a, 480.0, 90.0)];
    e.set(Field::Measure, 0, "100");
    e.run(Cmd::MeasureSource, 0);
    e.run(Cmd::TraceAll, 0);
    let w = |e: &Editor, id| e.doc.size(e.doc.part(id).unwrap()).unwrap().0;
    let wide = 720.0 / 4.0; // 四角の左端から円の右端まで
    assert!((w(&e, a) - wide).abs() < 0.2, "{}", w(&e, a));
    assert_eq!(w(&e, b), other);
    // もう一度開くと、選んだ 2 点と長さが戻る
    e.pick(Tool::Select);
    e.pick(Tool::Measure);
    assert_eq!(
        (e.measure.len(), e.form(Field::Measure).as_str()),
        (2, "100")
    );
    e.set(Field::Measure, 0, "50");
    e.run(Cmd::MeasureSource, 0);
    e.run(Cmd::TraceAll, 0);
    assert!((w(&e, a) - wide / 2.0).abs() < 0.1);
    e.measure = vec![at(&e, b, 80.0, 90.0), at(&e, b, 480.0, 90.0)];
    e.set(Field::Measure, 0, "200");
    e.run(Cmd::MeasureAll, 0);
    assert!(e.message.contains("1 個は変えていません"), "{}", e.message);
    e.run(Cmd::TraceAll, 0);
    assert!((w(&e, a) - wide / 2.0).abs() < 0.1 && (w(&e, b) - wide * 2.0).abs() < 0.4);
}

#[test]
fn 部品の上に書いた円は穴になる() {
    let mut e = editor();
    e.set(Field::ShapeW, 0, "300");
    e.run(Cmd::PutRect, 0);
    let id = e.parts[0];
    e.go(Step::Shape);
    e.run(Cmd::FitSelected, 0);
    e.pick(Tool::Circle);
    let c = e.doc.part(id).unwrap().pos;
    drag(&mut e, c - pt(20.0, 20.0), c + pt(20.0, 20.0));
    assert_eq!(e.doc.parts.len(), 1);
    e.set(Field::LineW, 0, "50");
    let cuts = e.cuts(id);
    assert_eq!(cuts.iter().filter(|c| c.kind == LineKind::Hole).count(), 1);
    assert!((cuts[1].path.bounds().unwrap().w() - 50.0).abs() < 1e-6);
    // 何もない所に書くと、新しい部品になる
    let far = c + pt(0.0, -150.0);
    e.pick(Tool::Rect);
    e.run(Cmd::Fit, 0);
    drag(&mut e, far, far + pt(60.0, -40.0));
    assert_eq!(e.doc.parts.len(), 2);
}

#[test]
fn スライダーは_1_回で元に戻り_値は次の画像でも使う() {
    let mut e = editor();
    open(&mut e, "1.png", card());
    // シルエットのしきい値も、続けて動かした分は 1 回で戻る
    e.go(Step::Correct);
    e.run(Cmd::Silhouette, 0);
    let undo = e.undo.len();
    for v in [100, 110, 120, 130] {
        e.set(Field::Threshold, 0, &v.to_string());
    }
    assert_eq!(e.undo.len(), undo + 1);
    e.run(Cmd::Undo, 0);
    assert!(e.image().unwrap().silhouette.as_ref().unwrap().auto);
    // 外形の認識の画面。決めた値は、次の画像でも使う
    e.go(Step::Arrange);
    e.run(Cmd::Recognize, 0);
    for v in [100, 110, 120, 130] {
        e.set(Field::Threshold, 0, &v.to_string());
    }
    e.run(Cmd::Undo, 0);
    assert!(e.recog.as_ref().unwrap().item().bin.auto);
    assert!(!e.recog.as_ref().unwrap().can_undo());
    e.run(Cmd::Redo, 0);
    e.run(Cmd::RecogApply, 0);
    assert_eq!((e.set.bin.threshold, e.set.bin.auto), (130, false));
}

#[test]
fn 傾きを直すと_縮尺も決まる() {
    let mut e = editor();
    open(&mut e, "1.png", card());
    e.go(Step::Correct);
    e.pick(Tool::Tilt);
    for (x, y) in [(480.0, 490.0), (80.0, 90.0), (480.0, 90.0), (80.0, 490.0)] {
        click(&mut e, pt(x, y));
    }
    assert_eq!(e.corners.len(), 4);
    e.corners = vec![
        pt(480.0, 490.0),
        pt(80.0, 90.0),
        pt(480.0, 90.0),
        pt(80.0, 490.0),
    ];
    e.set(Field::TiltW, 0, "100");
    e.set(Field::TiltH, 0, "100");
    e.run(Cmd::TiltApply, 0);
    assert!(!e.alert, "{}", e.message);
    e.go(Step::Shape);
    e.run(Cmd::TraceAll, 0);
    let p = e.part().unwrap();
    assert!(e.doc.decided(p));
    let w = e.doc.size(p).unwrap().0;
    assert!((w - 180.0).abs() < 0.2, "{w}");
}

fn drag_screen(e: &mut Editor, from: Pt, to: Pt) {
    e.down(from, Button::Left, Mods::default());
    e.moved(to, false);
    e.up(to);
}

#[test]
fn ブラシで塗った所は_形になる() {
    let mut e = editor();
    open(&mut e, "1.png", card());
    e.go(Step::Arrange);
    e.run(Cmd::Recognize, 0);
    e.pick(Tool::Paint);
    e.set(Field::Brush, 0, "60");
    // 四角と円をつなぐ
    let v = e.view();
    drag_screen(
        &mut e,
        v.to_screen(pt(470.0, 300.0)),
        v.to_screen(pt(620.0, 300.0)),
    );
    e.run(Cmd::RecogApply, 0);
    assert_eq!(e.part().unwrap().lines.len(), 1);
    e.go(Step::Shape);
    e.run(Cmd::TraceAll, 0);
    assert_eq!(e.part().unwrap().lines.len(), 1);
    e.run(Cmd::Undo, 0);
    e.run(Cmd::Undo, 0);
    e.run(Cmd::TraceAll, 0);
    assert_eq!(e.part().unwrap().lines.len(), 2);
}

#[test]
fn pdf_の線と画像を取り込む() {
    let bytes = pdf::write_page(
        400.0,
        300.0,
        &[Rect::new(pt(50.0, 60.0), pt(250.0, 160.0))],
        &[(pt(10.0, 10.0), pt(90.0, 10.0))],
    );
    let mut e = editor();
    e.import_bytes("図面.pdf", bytes.clone()).unwrap();
    assert_eq!(e.dialog, Dialog::Pdf);
    e.set(Field::PdfRatio, 0, "1:2");
    e.run(Cmd::PdfLines, 0);
    assert_eq!(e.dialog, Dialog::None, "{}", e.message);
    let p = e.part().unwrap();
    let (w, h) = e.doc.size(p).unwrap();
    assert!(
        (w - 400.0).abs() < 0.05 && (h - 200.0).abs() < 0.05,
        "{w} {h}"
    );
    assert!(e.job().issues.is_empty(), "{:?}", e.job().issues);
    // ページ全体を画像にしても実寸になる
    e.import_bytes("図面.pdf", bytes).unwrap();
    e.set(Field::PdfRatio, 0, "1:2");
    e.run(Cmd::PdfImages, 0);
    assert!(e.alert && e.dialog == Dialog::Pdf);
    e.run(Cmd::PdfWhole, 0);
    e.run(Cmd::Trace, 0);
    let p = e.part().unwrap();
    assert!(e.doc.decided(p));
    let widest = p
        .lines
        .iter()
        .filter_map(|l| e.doc.line_size(p.id, l.id))
        .map(|s| s.1)
        .fold(0.0, f64::max);
    assert!((widest - 200.0).abs() < 0.3, "{widest}");
}

#[test]
fn 単位のない_dxf_は訊いてから開き_出した_dxf_はそのまま開ける() {
    // T20
    let text = "0\nSECTION\n2\nENTITIES\n0\nCIRCLE\n8\n0\n10\n0\n20\n0\n40\n1\n0\nENDSEC\n0\nEOF\n";
    let mut e = editor();
    e.import_bytes("古い.dxf", text.into()).unwrap();
    assert_eq!(e.dialog, Dialog::DxfUnit);
    e.run(Cmd::DxfUnit, 3);
    assert!((e.doc.size(e.part().unwrap()).unwrap().0 - 50.8).abs() < 1e-6);
    let dir = folder("読み直し");
    let f = e.export_to(&dir.join("円.dxf")).unwrap();
    let mut again = editor();
    again.import(&f[0]).unwrap();
    assert_eq!(again.dialog, Dialog::None);
    assert!((again.doc.size(again.part().unwrap()).unwrap().0 - 50.8).abs() < 1e-6);
}

#[test]
fn 貼り付けと保存と再開() {
    // T9・CM-3
    let (pic, _) = photo::open(&card()).unwrap();
    let mut e = editor();
    e.paste(pic.w(), pic.h(), pic.px().as_flattened()).unwrap();
    assert!(e.image().unwrap().lens.is_none() && !e.image().unwrap().shot.is_known());
    e.go(Step::Arrange);
    e.set(Field::Width, 0, "180");
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    assert!(e.dirty());
    let f = folder("作業").join("作業 髙.katagami");
    e.save_to(&f).unwrap();
    assert!(!e.dirty());
    let mut r = editor();
    r.open_work(&f, false).unwrap();
    assert_eq!(json(&r), json(&e));
    assert!(!r.dirty() && r.step == Step::Shape);
    assert_eq!(r.part().map(|p| p.id), None);
    // 開けないファイルでは、今の作業を失わない
    let bad = f.with_file_name("壊れた.katagami");
    std::fs::write(&bad, b"xx").unwrap();
    assert!(r.open_work(&bad, false).is_err());
    assert_eq!(json(&r), json(&e));
    assert!(
        r.import(&f.with_file_name("ない.png"))
            .unwrap_err()
            .contains("見つかりません")
    );
}

#[test]
fn 初期値に戻しても_測った補正は残る() {
    let mut e = editor();
    e.set(Field::RangeW, 0, "900");
    e.set(Field::MaterialName, 0, "薄紙");
    e.set(Field::GotW, 0, "99.8");
    e.set(Field::GotH, 0, "100.1");
    e.run(Cmd::MaterialSave, 0);
    assert!(!e.alert, "{}", e.message);
    assert_eq!(
        (e.set.range.0, e.set.material().name.as_str()),
        (900.0, "薄紙")
    );
    e.run(Cmd::ResetSettings, 0);
    assert_eq!(
        (
            e.set.range.0,
            e.set.materials.len(),
            e.set.material().name.as_str()
        ),
        (1500.0, 1, "薄紙")
    );
}

#[test]
fn 線を囲んで選び_使わない線にする() {
    let (mut e, p) = ready();
    e.pick(Tool::Lines);
    e.run(Cmd::Fit, 0);
    let (a, b) = (at(&e, p, 560.0, 150.0), at(&e, p, 850.0, 450.0));
    drag(&mut e, a, b);
    assert_eq!(e.lines.len(), 1);
    e.run(Cmd::LineOff, 0);
    assert_eq!(e.cuts(p).len(), 1);
    e.run(Cmd::SelectAll, 0);
    e.run(Cmd::LineOn, 0);
    assert_eq!(e.cuts(p).len(), 2);
    // 縮尺が決まっているので、形を整えられる
    e.run(Cmd::Tidy, 0);
    assert!(e.message.contains("動いた最大の幅"), "{}", e.message);
    let circle = e
        .part()
        .unwrap()
        .lines
        .iter()
        .filter(|l| l.path.as_circle(1e-6).is_some())
        .count();
    assert_eq!(circle, 1);
}

/// 部品のカット線の幅と高さ。
fn size(e: &mut Editor, id: Id) -> (f64, f64) {
    let b = e.cut_bounds(id).unwrap();
    (b.w(), b.h())
}
fn near(a: (f64, f64), b: (f64, f64), tol: f64) {
    assert!(
        (a.0 - b.0).abs() < tol && (a.1 - b.1).abs() < tol,
        "{a:?} / {b:?}"
    );
}

#[test]
fn 複製しても寸法は同じで_反転の複製は左右だけが逆になる() {
    let (mut e, p) = ready();
    let whole = size(&mut e, p);
    e.run(Cmd::Duplicate, 0);
    let copy = e.parts[0];
    near(size(&mut e, copy), whole, 1e-6);
    let (a, b) = (e.cut_bounds(p).unwrap(), e.cut_bounds(copy).unwrap());
    assert!(!a.touches(&b), "複製が元の部品に重なっている");
    e.select(p, false);
    e.run(Cmd::FlipCopy, 0);
    let back = e.parts[0];
    near(size(&mut e, back), whole, 1e-6);
    // 小さい円は右にあったので、反転すると左へ来る
    let left = |e: &mut Editor, id: Id| {
        let all = e.cut_bounds(id).unwrap();
        let m = e.doc.part(id).unwrap().placement();
        let cuts = e.cuts(id);
        let round = cuts
            .iter()
            .map(|c| c.path.transform(&m, 0.01).bounds().unwrap())
            .min_by(|a, b| a.w().total_cmp(&b.w()))
            .unwrap();
        round.center().x < all.center().x
    };
    assert!(!left(&mut e, p) && left(&mut e, back));
    // 取り消しとやり直し
    let after = json(&e);
    e.run(Cmd::Undo, 0);
    assert_ne!(json(&e), after);
    e.run(Cmd::Redo, 0);
    assert_eq!(json(&e), after);
}

#[test]
fn 広げた角はとがらせられ_縦横比を外すと片方だけ変わり_全体の縮尺へ戻せる() {
    let mut e = editor();
    e.run(Cmd::PutRect, 0);
    let p = e.parts[0];
    e.go(Step::Shape);
    e.set(Field::Outer, 0, "5");
    near(size(&mut e, p), (110.0, 110.0), 1e-6);
    let area = |e: &mut Editor| e.cuts(p)[0].path.area().abs();
    let round = area(&mut e);
    e.run(Cmd::Round, 0);
    assert!((area(&mut e) - 110.0 * 110.0).abs() < 0.01 && round < 110.0 * 110.0 - 1.0);

    let (mut e, p) = ready();
    let (w, h) = size(&mut e, p);
    e.run(Cmd::Lock, 0);
    // 画像の部品の幅は、線ではなく画像の範囲で決める
    let frame = e.doc.frame_size(e.doc.part(p).unwrap()).unwrap().0;
    e.set(Field::Width, 0, &(frame * 2.0).to_string());
    e.run(Cmd::Trace, 0);
    near(size(&mut e, p), (w * 2.0, h), 0.02);
    e.run(Cmd::FollowGlobal, 0);
    e.run(Cmd::Trace, 0);
    near(size(&mut e, p), (w, h), 0.02);
}

#[test]
fn 滑らかにしても_決めた幅より動かない() {
    let mut e = editor();
    // 縁が細かく波打つ円
    let bytes = png(600, 600, |p| {
        let q = p - pt(300.0, 300.0);
        q.len() < 200.0 + 1.5 * (q.angle() * 60.0).sin()
    });
    open(&mut e, "波.png", bytes);
    e.set(Field::Width, 0, "100");
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    let before = e.doc.part(e.parts[0]).unwrap().lines[0].path.clone();
    e.set(Field::Smooth, 0, "1");
    e.run(Cmd::Smooth, 0);
    let after = e.doc.part(e.parts[0]).unwrap().lines[0].path.clone();
    assert!(after.v.len() < before.v.len() / 2, "{}", e.message);
    // 線は画像の画素で持っている。1 mm は約 4 画素
    let moved = katagami_core::fit::deviation(&before, &after) / 4.0;
    assert!(moved <= 1.02, "{moved}");
}

#[test]
fn 手でなぞって切り抜き_多角形と折れ線と円を書ける() {
    let mut e = editor();
    let whole = open(&mut e, "手.png", card());
    e.go(Step::Arrange);
    e.pick(Tool::CropFree);
    let v = e.view();
    let on = |e: &Editor, k: i32| {
        let a = k as f64 / 24.0 * std::f64::consts::TAU;
        v.to_screen(at(
            e,
            whole,
            700.0 + 140.0 * a.cos(),
            300.0 + 140.0 * a.sin(),
        ))
    };
    let first = on(&e, 0);
    e.down(first, Button::Left, Mods::default());
    for k in 1..24 {
        let q = on(&e, k);
        e.moved(q, false);
    }
    e.up(on(&e, 23));
    e.last_down = None;
    assert_eq!(e.doc.parts.len(), 2, "{}", e.message);
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    assert_eq!(e.doc.part(e.parts[0]).unwrap().lines.len(), 1);

    let mut e = editor();
    e.go(Step::Shape);
    for (tool, closed) in [(Tool::Poly, true), (Tool::Polyline, false)] {
        e.pick(tool);
        for q in [pt(100.0, 100.0), pt(400.0, 100.0)] {
            click(&mut e, q);
        }
        double(&mut e, pt(400.0, 500.0));
        let l = &e.doc.part(e.parts[0]).unwrap().lines.last().unwrap().path;
        assert_eq!((l.v.len(), l.closed), (3, closed), "{}", e.message);
    }
    e.set(Field::ShapeD, 0, "80");
    e.run(Cmd::PutCircle, 0);
    let id = e.parts[0];
    near(size(&mut e, id), (80.0, 80.0), 1e-6);
}

#[test]
fn 分割をやめると_1_枚に戻り_元の形を直すと片も変わる() {
    let mut e = editor();
    e.set(Field::ShapeW, 0, "400");
    e.run(Cmd::PutRect, 0);
    e.go(Step::Output);
    let one = json(&e);
    e.set(Field::Cols, 0, "2");
    e.run(Cmd::Equal, 0);
    let widths = |e: &mut Editor| -> Vec<f64> {
        let r = e.pieces();
        let r = r[0].1.as_ref().unwrap();
        r.list.iter().map(|p| p.bounds.w()).collect()
    };
    assert_eq!((e.job().sheets.len(), widths(&mut e).len()), (2, 2));
    let sum = |w: Vec<f64>| w.iter().sum::<f64>();
    let before = sum(widths(&mut e));
    e.go(Step::Shape);
    e.set(Field::Outer, 0, "10");
    assert!((sum(widths(&mut e)) - before - 20.0).abs() < 0.01);
    e.set(Field::Outer, 0, "0");
    e.run(Cmd::SplitOff, 0);
    assert_eq!(e.job().sheets.len(), 1);
    assert_eq!(json(&e), one);
}

#[test]
fn 材料の補正と_選んだ部品だけの出力と_問題の場所への移動() {
    let dir = folder("材料");
    let mut e = editor();
    e.run(Cmd::PutRect, 0);
    e.run(Cmd::PutCircle, 0);
    e.go(Step::Output);
    // 100 mm の四角が 99.5 mm に切れた材料
    e.run(Cmd::MaterialDialog, 0);
    e.set(Field::MaterialName, 0, "薄紙");
    for f in [Field::WantW, Field::WantH] {
        e.set(f, 0, "100");
    }
    for f in [Field::GotW, Field::GotH] {
        e.set(f, 0, "99.5");
    }
    e.run(Cmd::MaterialSave, 0);
    assert_eq!(e.set.material, "薄紙", "{}", e.message);
    e.run(Cmd::OnlySelected, 0);
    let files = e.export_to(&dir.join("円.dxf")).unwrap();
    let r = read(&files[0]);
    assert_eq!(r.paths.len(), 1);
    let w = r.paths[0].bounds().unwrap().w();
    assert!((w - 50.0 / 0.995).abs() < 0.001, "{w}");
    e.run(Cmd::MaterialChoose, 0);
    assert_eq!(e.set.material().x, 1.0);

    // はみ出した部品の場所が、画面の中に来る
    e.run(Cmd::OnlySelected, 0);
    e.set(Field::PosX, 0, "1700");
    e.run(Cmd::GoIssue, 0);
    let at = e.job().issues[0].at.expect("場所");
    let q = e.view().to_screen(at);
    assert!(Rect::new(pt(0.0, 0.0), pt(1200.0, 800.0)).contains(q));
}

#[test]
fn レンズの設定を選ぶと写真が直り_条件が違えば知らせる() {
    let mut e = editor();
    open(&mut e, "写真.png", card());
    let shot = photo::Shot::default();
    e.set.put_lens(photo::Lens {
        name: "1 倍".into(),
        shot,
        w: 900,
        h: 600,
        fx: 1.0,
        fy: 1.0,
        cx: 0.5,
        cy: 0.333,
        k: [-0.2, 0.0, 0.0, 0.0, 0.0],
        rest: 0.2,
        worst: 0.8,
        photos: 10,
    });
    e.go(Step::Correct);
    let before = e.image().unwrap().pic.clone().unwrap();
    e.run(Cmd::LensChoose, 1);
    assert!(e.image().unwrap().lens.is_some());
    assert!(e.alert && e.message.contains("撮影の情報"), "{}", e.message);
    let after = e.image().unwrap().pic.clone().unwrap();
    assert!(!Arc::ptr_eq(&before, &after));
    assert_eq!((after.w(), after.h()), (900, 600));
    e.run(Cmd::LensChoose, 0);
    assert!(e.image().unwrap().lens.is_none());
    assert_eq!((e.doc.parts.len(), e.parts.len()), (1, 1));
}

#[test]
fn 切り抜いた部品をコピーして貼ると_画像と線と寸法ごと増える() {
    let (mut e, whole) = ready();
    e.go(Step::Arrange);
    e.pick(Tool::CropRect);
    let (a, b) = (at(&e, whole, 40.0, 50.0), at(&e, whole, 540.0, 550.0));
    drag(&mut e, a, b);
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    let p = e.parts[0];
    let before = size(&mut e, p);
    // 画像は、100 mm の四角 (400 画素) の形になる
    let (w, h, px) = e.copy().unwrap().unwrap();
    assert!(w.abs_diff(400) < 3 && h.abs_diff(400) < 3, "{w} {h}");
    assert_eq!(px[((h / 2 * w + w / 2) * 4 + 3) as usize], 255);
    let n = e.doc.parts.len();
    e.paste_parts().unwrap();
    e.paste_parts().unwrap();
    assert_eq!((e.doc.parts.len(), e.doc.sources.len()), (n + 2, 1));
    let new = e.parts[0];
    assert_ne!(new, p);
    near(size(&mut e, new), before, 1e-6);
    // 貼った部品の線を消しても、元の部品の線は残る
    e.pick(Tool::Lines);
    e.lines = vec![e.doc.part(new).unwrap().lines[0].id];
    e.run(Cmd::Delete, 0);
    assert_eq!(e.doc.part(new).unwrap().lines.len(), 0);
    assert_eq!(e.doc.part(p).unwrap().lines.len(), 1);
    // 保存して開き直せる
    let dir = folder("写し");
    e.save_to(&dir.join("写し.katagami")).unwrap();
    let bytes = std::fs::read(dir.join("写し.katagami")).unwrap();
    assert_eq!(store::unpack(&bytes).unwrap().parts.len(), n + 2);
    // 何も選んでいなければ、理由を返す
    e.parts.clear();
    assert!(e.copy().is_err());
}

#[test]
fn 画像と外形と広げた線の大きさを_別々に出す() {
    let mut e = editor();
    let p = open(&mut e, "型紙.png", card());
    e.go(Step::Shape);
    // 縮尺が決まるまでは、仮の大きさを寸法として見せない
    assert_eq!(crate::state::state(&mut e).size_picture, "未決定");
    assert_eq!(e.parts, [p]);
    let (mut e, p) = ready();
    let numbers = |s: &str| -> Vec<f64> {
        let s = s.trim_end_matches(" mm");
        s.split(" × ").map(|v| v.parse().unwrap()).collect()
    };
    let s = crate::state::state(&mut e);
    // 画像は 900 × 600 画素 = 225 × 150 mm。外形は四角の左端から円の右端まで
    let v = numbers(&s.size_picture);
    near((v[0], v[1]), (225.0, 150.0), 0.2);
    let v = numbers(&s.size_outline);
    near((v[0], v[1]), (180.0, 100.0), 0.2);
    assert_eq!(s.size_cut, "");
    e.set(Field::Outer, 0, "5");
    let s = crate::state::state(&mut e);
    let v = numbers(&s.size_cut);
    near((v[0], v[1]), (190.0, 110.0), 0.2);
    let v = numbers(&s.size_outline);
    near((v[0], v[1]), (180.0, 100.0), 0.2);
    // 横倒しにすると、幅と高さが入れ替わる
    e.run(Cmd::TurnRight, 0);
    let v = numbers(&crate::state::state(&mut e).size_picture);
    near((v[0], v[1]), (150.0, 225.0), 0.2);
    // 2 点の間は、横と縦の内訳も出す
    e.run(Cmd::TurnLeft, 0);
    e.pick(Tool::Measure);
    e.measure = vec![at(&e, p, 80.0, 90.0), at(&e, p, 480.0, 390.0)];
    let s = crate::state::state(&mut e);
    let near_text = |t: &str| s.measure_now.contains(t);
    assert!(
        near_text("2 点の間 125") && near_text("横 100") && near_text("縦 75"),
        "{}",
        s.measure_now
    );
}

#[test]
fn とほうもなく大きい図面は_取り込むときに断り_作業は保存できるまま() {
    let dxf = |x: &str| {
        format!(
            "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n4\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nLINE\n10\n0\n20\n0\n11\n{x}\n21\n5\n0\nENDSEC\n0\nEOF\n"
        )
    };
    let mut e = editor();
    e.run(Cmd::PutRect, 0);
    let before = json(&e);
    let _ = e.import_bytes("大きい.dxf", dxf("1e11").into_bytes());
    assert!(e.alert, "{}", e.message);
    assert_eq!(json(&e), before);
    assert!(store::pack(&e.doc).is_ok());
    e.import_bytes("普通.dxf", dxf("100").into_bytes()).unwrap();
    assert_eq!(e.doc.parts.len(), 2);
}

/// 400 × 300 mm の四角を分けた、出力の画面。
fn divided() -> (Editor, Id) {
    let mut e = editor();
    e.set(Field::ShapeW, 0, "400");
    e.set(Field::ShapeH, 0, "300");
    e.run(Cmd::PutRect, 0);
    e.go(Step::Output);
    e.run(Cmd::Paper, 1);
    e.run(Cmd::SplitOn, 0);
    assert!(!e.alert, "{}", e.message);
    let id = e.parts[0];
    (e, id)
}

#[test]
fn 出力の画面では_ドラッグしても部品は動かない() {
    let (mut e, p) = ready();
    e.go(Step::Output);
    let before = json(&e);
    let a = at(&e, p, 250.0, 250.0);
    let pan = e.sheet_view.to_screen(pt(0.0, 0.0));
    drag(&mut e, a, a + pt(40.0, 30.0));
    assert_eq!(json(&e), before);
    assert_eq!(e.parts.len(), 1, "クリックでの選択は残る");
    assert!(e.handle().is_none(), "回転つまみは出さない");
    assert!(
        e.sheet_view.to_screen(pt(0.0, 0.0)).dist(pan) > 1.0,
        "ドラッグは画面の移動になる"
    );
    // 何もない場所のドラッグは選択を残し、クリックは選択を外す
    let chosen = e.parts.clone();
    let empty = pt(-500.0, -500.0);
    drag(&mut e, empty, empty + pt(60.0, 0.0));
    assert_eq!(e.parts, chosen);
    click(&mut e, empty);
    assert!(e.parts.is_empty());
    click(&mut e, a);
    assert_eq!(e.parts.len(), 1);
    // 手順 3 に戻れば、今までどおり動く
    e.go(Step::Arrange);
    let a = at(&e, p, 250.0, 250.0);
    drag(&mut e, a, a + pt(40.0, 30.0));
    assert_ne!(json(&e), before);
}

#[test]
fn 出力の画面では_キーと命令で部品は変わらない() {
    let (mut e, p) = ready();
    e.select(p, false);
    e.copy().unwrap();
    e.go(Step::Output);
    let before = json(&e);
    let refused = |e: &mut Editor, what: &str| {
        assert!(e.alert && e.message.starts_with("出力の画面では"), "{what}");
        assert_eq!(json(e), before, "{what}");
        e.say("");
    };
    e.nudge(pt(10.0, 0.0));
    refused(&mut e, "矢印");
    for cmd in [
        Cmd::Delete,
        Cmd::Duplicate,
        Cmd::FlipX,
        Cmd::TurnRight,
        Cmd::PutRect,
        Cmd::Trace,
        Cmd::DeleteSource,
    ] {
        e.run(cmd, 0);
        refused(&mut e, "命令");
    }
    assert!(e.paste_parts().unwrap_err().starts_with("出力の画面では"));
    assert!(
        e.paste(2, 2, &[0; 16])
            .unwrap_err()
            .starts_with("出力の画面では")
    );
    assert_eq!(json(&e), before);
    // 選択は使える
    e.run(Cmd::SelectAll, 0);
    assert!(!e.alert && !e.parts.is_empty());
    // 手順 3 に戻れば、今までどおり変えられる
    e.go(Step::Arrange);
    e.nudge(pt(10.0, 0.0));
    assert!(!e.alert, "{}", e.message);
    assert_ne!(json(&e), before);
    let n = e.doc.parts.len();
    e.paste_parts().unwrap();
    assert!(e.doc.parts.len() > n);
}

#[test]
fn 分ける線は_dxf_では動き_pdf_では動かない() {
    let (mut e, id) = divided();
    let (_, _, v) = e.joint_lines().into_iter().find(|j| j.0).unwrap();
    let y = e.cut_bounds(id).unwrap().center().y + 17.0;
    e.run(Cmd::OutPdf, 0);
    // PDF では紙が動くので、部品だけを比べる
    let before = json(&e);
    let parts = serde_json::to_string(&e.doc.parts).unwrap();
    drag(&mut e, pt(v, y), pt(v - 9.0, y));
    assert_eq!(serde_json::to_string(&e.doc.parts).unwrap(), parts);
    e.run(Cmd::OutDxf, 0);
    let (_, _, v) = e.joint_lines().into_iter().find(|j| j.0).unwrap();
    drag(&mut e, pt(v, y), pt(v - 9.0, y));
    assert_ne!(json(&e), before);
}

/// 400 × 300 mm の四角を、PDF の画面で紙に並べたところ。
fn printed() -> Editor {
    let mut e = editor();
    e.set(Field::ShapeW, 0, "400");
    e.set(Field::ShapeH, 0, "300");
    e.run(Cmd::PutRect, 0);
    // A4 と A3 の並びを見る
    e.doc.print.kind = katagami_core::print::Paper::Auto;
    e.doc.print.facing = katagami_core::print::Facing::Auto;
    e.go(Step::Output);
    e.run(Cmd::OutPdf, 0);
    assert!(!e.alert, "{}", e.message);
    e
}
fn middle(e: &Editor, i: usize) -> Pt {
    e.paper_rect(e.doc.print.sheets[i].rect()).center()
}
fn parts(e: &Editor) -> String {
    serde_json::to_string(&e.doc.parts).unwrap()
}

#[test]
fn pdf_に切り替えると紙が並び_紙を動かすと漏れが出て_元に戻せる() {
    let mut e = printed();
    let before = parts(&e);
    let laid = e.doc.print.sheets.clone();
    assert!(laid.len() > 1 && !e.doc.print.moved);
    assert!(e.print_view().missing.is_empty());
    assert!(
        e.print_view().issues.is_empty(),
        "{:?}",
        e.print_view().issues
    );
    let a = middle(&e, 0);
    drag(&mut e, a, a + pt(-600.0, 0.0));
    assert!((e.doc.print.sheets[0].at.x - laid[0].at.x + 600.0).abs() < 1.0);
    assert_eq!(e.sheet, Some(0));
    assert!(e.doc.print.moved);
    let v = e.print_view();
    assert!(
        !v.missing.is_empty() && !v.blocked(),
        "刷り漏れは保存できる"
    );
    e.run(Cmd::Undo, 0);
    assert_eq!(e.doc.print.sheets, laid);
    assert!(e.print_view().missing.is_empty());
    e.run(Cmd::Redo, 0);
    assert_ne!(e.doc.print.sheets, laid);
    // 何もない所のクリックは、紙の選択だけを外す
    let chosen = e.parts.clone();
    click(&mut e, pt(-2000.0, -2000.0));
    assert_eq!((e.sheet, &e.parts), (None, &chosen));
    assert_eq!(parts(&e), before);
}

#[test]
fn 紙は_重ね幅ちょうどの位置に吸い付く() {
    let mut e = printed();
    let s = e.doc.print.sheets[0];
    let exact = s.at.x + s.paper.0 - 2.0 * e.doc.print.margin - e.doc.print.overlap;
    e.sheet = Some(1);
    e.set(Field::PaperX, 0, &(exact + 30.0).to_string());
    e.set(Field::PaperY, 0, &s.at.y.to_string());
    let held = e.doc.print.sheets[1];
    // 重なっていない右の端をつかむ
    let a = e.paper_rect(held.rect()).center() + pt(held.paper.0 * 0.4, 0.0);
    drag(&mut e, a, a + pt(-29.0, 0.0));
    assert!((e.doc.print.sheets[1].at.x - exact).abs() < 1e-6);
    // Shift (Alt) を押していれば吸い付かない
    e.run(Cmd::Undo, 0);
    let v = e.view();
    e.sheet = Some(1);
    e.down(v.to_screen(a), Button::Left, Mods::default());
    e.moved(v.to_screen(a + pt(-29.0, 0.0)), true);
    e.up(v.to_screen(a + pt(-29.0, 0.0)));
    assert!((e.doc.print.sheets[1].at.x - exact - 1.0).abs() < 0.01);
}

#[test]
fn 紙の向き_足す_消す_番号の付け直し_数値とキーでの移動() {
    let mut e = printed();
    let before = parts(&e);
    let n = e.doc.print.sheets.len();
    e.sheet = Some(0);
    let s = e.doc.print.sheets[0];
    e.run(Cmd::SheetTurn, 0);
    let t = e.doc.print.sheets[0];
    assert_eq!(t.paper, (s.paper.1, s.paper.0));
    assert!(t.rect().center().dist(s.rect().center()) < 1e-6);
    e.run(Cmd::SheetA3, 0);
    assert_eq!(
        e.doc.print.sheets[0]
            .paper
            .0
            .max(e.doc.print.sheets[0].paper.1),
        420.0
    );
    e.set(Field::PaperX, 0, "-500");
    e.set(Field::PaperY, 0, "-50cm");
    assert_eq!(e.doc.print.sheets[0].at, pt(-500.0, -500.0));
    e.nudge(pt(1.0, 0.0));
    e.nudge(pt(0.0, 10.0));
    assert_eq!(e.doc.print.sheets[0].at, pt(-499.0, -490.0));
    e.run(Cmd::SheetAdd, 0);
    assert_eq!((e.doc.print.sheets.len(), e.sheet), (n + 1, Some(n)));
    e.run(Cmd::Delete, 0);
    assert_eq!((e.doc.print.sheets.len(), e.sheet), (n, None));
    // 右下へ動かした 1 枚目は、付け直すと最後の番号になる
    e.sheet = Some(0);
    e.set(Field::PaperX, 0, "5000");
    e.set(Field::PaperY, 0, "5000");
    let moved = e.doc.print.sheets[0];
    e.run(Cmd::SheetRenumber, 0);
    assert_eq!(e.doc.print.sheets[n - 1], moved);
    assert_eq!(e.sheet, Some(n - 1));
    e.run(Cmd::Cancel, 0);
    assert_eq!(e.sheet, None);
    // 紙を選んでいなければ、矢印も Delete も理由を返す
    e.nudge(pt(1.0, 0.0));
    assert!(e.alert);
    e.run(Cmd::Delete, 0);
    assert!(e.alert && e.message.contains("紙を選んで"));
    assert_eq!(parts(&e), before);
}

#[test]
fn 紙を足すと_刷り漏れの所に置く() {
    let mut e = printed();
    e.sheet = Some(0);
    e.run(Cmd::Delete, 0);
    assert!(!e.print_view().missing.is_empty());
    e.run(Cmd::SheetAdd, 0);
    assert!(e.print_view().missing.is_empty());
}

#[test]
fn 設定を変えると並べ直し_手で動かした後は並べ直さない() {
    let mut e = printed();
    let first = e.doc.print.sheets.clone();
    e.run(Cmd::PrintKind, 1);
    let a4 = e.doc.print.sheets.clone();
    assert!(a4 != first && a4.iter().all(|s| s.paper.0.max(s.paper.1) == 297.0));
    // 並べ直しは、元に戻すの段を増やさない
    e.run(Cmd::Undo, 0);
    assert_eq!(e.doc.print.sheets, first);
    e.run(Cmd::Redo, 0);
    assert_eq!(e.doc.print.sheets, a4);
    e.sheet = Some(0);
    e.nudge(pt(5.0, 0.0));
    let hand = e.doc.print.sheets.clone();
    e.run(Cmd::PrintKind, 2);
    assert_eq!(e.doc.print.sheets, hand);
    assert!(
        e.message.starts_with("紙を手で動かしています"),
        "{}",
        e.message
    );
    e.run(Cmd::PrintArrange, 0);
    assert!(!e.doc.print.moved);
    assert!(
        e.doc
            .print
            .sheets
            .iter()
            .all(|s| s.paper.0.max(s.paper.1) == 420.0)
    );
    // 対象の部品を選び替えると、並べ直す
    let one = e.doc.print.sheets.len();
    e.go(Step::Shape);
    e.set(Field::ShapeW, 0, "100");
    e.set(Field::ShapeH, 0, "100");
    e.run(Cmd::PutRect, 0);
    let small = *e.parts.last().unwrap();
    e.go(Step::Output);
    e.select(small, false);
    assert_eq!(e.doc.print.sheets.len(), 1);
    e.run(Cmd::PrintTarget, 1);
    assert!(e.doc.print.sheets.len() >= one);
}

#[test]
fn 印を切り替えると_pdf_が変わり_保存して開き直しても残る() {
    let dir = folder("印刷");
    let mut e = printed();
    let file = dir.join("型紙 髙.pdf");
    let save = |e: &mut Editor| {
        e.save_pdf(&file).unwrap();
        std::fs::read(&file).unwrap()
    };
    let mut last = save(&mut e);
    assert!(
        e.message.contains("100%") && e.message.contains("定規"),
        "{}",
        e.message
    );
    for cmd in [
        Cmd::PrintNumber,
        Cmd::PrintFrame,
        Cmd::PrintCross,
        Cmd::PrintRuler,
        Cmd::PrintCut,
    ] {
        e.run(cmd, 0);
        // カット線まで消すと、刷る物がなくなって保存できない
        if cmd == Cmd::PrintCut {
            assert!(
                e.save_pdf(&file)
                    .unwrap_err()
                    .contains("刷る物がありません")
            );
            e.run(cmd, 0);
            continue;
        }
        let now = save(&mut e);
        assert_ne!(now, last, "{cmd:?}");
        last = now;
    }
    assert!(!e.message.contains("定規"));
    e.sheet = Some(0);
    e.nudge(pt(3.0, 0.0));
    let kept = e.doc.print.clone();
    let work = dir.join("作業.ktg");
    std::fs::write(&work, store::pack(&e.doc).unwrap()).unwrap();
    let mut again = editor();
    again.open_work(&work, false).unwrap();
    again.go(Step::Output);
    again.run(Cmd::OutPdf, 0);
    assert_eq!(again.doc.print, kept);
}

#[test]
fn 縮尺を決めていないと_pdf_は保存できない() {
    let dir = folder("縮尺なし");
    let mut e = editor();
    open(&mut e, "型紙.png", card());
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    e.go(Step::Output);
    e.run(Cmd::OutPdf, 0);
    assert!(e.print_view().blocked());
    let why = e.save_pdf(&dir.join("だめ.pdf")).unwrap_err();
    assert!(why.contains("縮尺"), "{why}");
    assert!(!dir.join("だめ.pdf").exists());
}

#[test]
fn 覚えた紙の中身とカット線は_古い番地を使い回さない() {
    let mut e = printed();
    let id = e.doc.parts[0].id;
    let before = e.print_view();
    e.cuts(id);
    // 元に戻すための写しをなくして、覚えているほうの写しだけにする
    e.undo.clear();
    e.redo.clear();
    let p = &e.doc.parts[0];
    assert!(
        Arc::strong_count(&p.lines) > 1,
        "覚えるほうが線を持っていない"
    );
    let (old, line) = (Arc::as_ptr(&p.lines), p.lines[0].id);
    let cuts = e.cuts(id);
    e.doc.change_line(id, line, |p| {
        let mut p = p.clone();
        p.v[2].p = p.v[2].p + pt(20.0, 10.0);
        p
    });
    assert_ne!(
        Arc::as_ptr(&e.doc.parts[0].lines),
        old,
        "同じ番地のまま書き換わった"
    );
    assert!(!Arc::ptr_eq(&cuts, &e.cuts(id)));
    assert!(!Arc::ptr_eq(&before, &e.print_view()));
}

/// 100×100 の四角を 1 つ置いた作業。戻り値の Rect はシート上の範囲
fn square() -> (Editor, Rect) {
    let mut e = editor();
    e.set(Field::ShapeW, 0, "100");
    e.set(Field::ShapeH, 0, "100");
    e.run(Cmd::PutRect, 0);
    e.go(Step::Shape);
    e.select(e.doc.parts[0].id, false);
    e.run(Cmd::FitSelected, 0);
    let r = e.doc.bounds(&e.doc.parts[0]).unwrap();
    (e, r)
}

fn corners(e: &Editor) -> usize {
    e.doc.parts[0].lines[0].path.v.len()
}

fn height(e: &Editor) -> f64 {
    e.doc.bounds(&e.doc.parts[0]).unwrap().h()
}

#[test]
fn 角を足して引き_囲んで直線にして_元に戻せる() {
    let (mut e, r) = square();
    let top = pt(r.center().x, r.min.y);
    e.pick(Tool::AddPoint);
    drag(&mut e, top, top - pt(0.0, 30.0));
    assert_eq!(corners(&e), 5, "{}", e.message);
    assert!((height(&e) - 130.0).abs() < 0.3, "{}", height(&e));
    // 足して動かすのは、1 回で戻る
    e.run(Cmd::Undo, 0);
    assert_eq!((corners(&e), height(&e).round()), (4, 100.0));
    e.run(Cmd::Redo, 0);
    e.pick(Tool::Points);
    drag(&mut e, top + pt(-12.0, -45.0), top + pt(12.0, -20.0));
    assert_eq!(e.points.len(), 1, "囲んで選べない");
    e.run(Cmd::Straighten, 0);
    assert!(!e.alert, "{}", e.message);
    assert!(e.points.is_empty());
    assert_eq!((corners(&e), height(&e).round()), (4, 100.0));
    e.run(Cmd::Undo, 0);
    assert_eq!((corners(&e), height(&e).round()), (5, 130.0));
}

#[test]
fn 点は_ctrl_で足して選べ_delete_でまとめて消せる() {
    let (mut e, r) = square();
    let top = pt(r.center().x, r.min.y);
    e.pick(Tool::AddPoint);
    click(&mut e, top);
    click(&mut e, pt(r.center().x, r.max.y));
    assert_eq!(corners(&e), 6);
    e.pick(Tool::Points);
    drag(&mut e, top + pt(-8.0, -8.0), top + pt(8.0, 8.0));
    assert_eq!(e.points.len(), 1);
    // Ctrl で点を押すと、選択に足される
    let low = e.view().to_screen(pt(r.center().x, r.max.y));
    e.last_down = None;
    e.down(
        low,
        Button::Left,
        Mods {
            ctrl: true,
            shift: false,
        },
    );
    e.up(low);
    assert_eq!(e.points.len(), 2);
    // 選んでいない点を押すと、その点だけになる
    click(&mut e, r.min);
    assert_eq!(e.points.len(), 1);
    drag(&mut e, top + pt(-8.0, -8.0), top + pt(8.0, 8.0));
    let low = pt(r.center().x, r.max.y);
    let v = e.view();
    e.last_down = None;
    let add = Mods {
        ctrl: false,
        shift: true,
    };
    e.down(v.to_screen(low + pt(-8.0, -8.0)), Button::Left, add);
    e.moved(v.to_screen(low + pt(8.0, 8.0)), false);
    e.up(v.to_screen(low + pt(8.0, 8.0)));
    assert_eq!(e.points.len(), 2, "Shift で囲んで足せない");
    e.run(Cmd::Delete, 0);
    assert_eq!((corners(&e), height(&e).round()), (4, 100.0));
}

#[test]
fn 直線にできないときは_理由を出して変えない() {
    let (mut e, r) = square();
    e.pick(Tool::AddPoint);
    let before = json(&e);
    click(&mut e, r.center());
    assert!(e.alert && e.message.contains("線の上"), "{}", e.message);
    assert_eq!(json(&e), before);
    e.pick(Tool::Points);
    click(&mut e, pt(r.center().x, r.min.y));
    // 四角の全部の点を囲む
    drag(&mut e, r.min - pt(10.0, 10.0), r.max + pt(10.0, 10.0));
    assert_eq!(e.points.len(), 4);
    e.run(Cmd::Straighten, 0);
    assert!(e.alert && e.message.contains("3 点"), "{}", e.message);
    assert_eq!(json(&e), before);
    // 円
    e.set(Field::ShapeD, 0, "40");
    e.run(Cmd::PutCircle, 0);
    e.pick(Tool::Points);
    let last = e.doc.parts.last().unwrap().id;
    e.select(last, false);
    e.run(Cmd::FitSelected, 0);
    let c = e.doc.bounds(e.doc.part(last).unwrap()).unwrap();
    click(&mut e, pt(c.center().x, c.min.y));
    drag(&mut e, c.min - pt(3.0, 3.0), c.max + pt(3.0, 3.0));
    let before = json(&e);
    e.run(Cmd::Straighten, 0);
    assert!(e.alert && e.message.contains("円"), "{}", e.message);
    assert_eq!(json(&e), before);
}

#[test]
fn 出力の画面では_直線にできない() {
    let (mut e, r) = square();
    e.pick(Tool::Points);
    click(&mut e, pt(r.center().x, r.min.y));
    drag(&mut e, r.min - pt(10.0, 10.0), r.min + pt(10.0, 10.0));
    assert_eq!(e.points.len(), 1);
    e.go(Step::Output);
    let before = json(&e);
    for cmd in [Cmd::Straighten, Cmd::Delete] {
        e.run(cmd, 0);
        assert_eq!(json(&e), before);
    }
}

/// カット線にしている線の範囲 (シートの上の mm)
fn cut_bounds(e: &Editor, id: Id) -> Rect {
    let p = e.doc.part(id).unwrap();
    let m = e.doc.to_sheet(p);
    let lines = p.lines.iter().filter(|l| l.on);
    lines
        .filter_map(|l| l.path.transform(&m, 0.001).bounds())
        .reduce(Rect::union)
        .unwrap()
}

/// パターンの置き場を一時フォルダにした、手順 4 の作業
fn with_patterns(dir: &FilePath, mut e: Editor) -> Editor {
    e.pattern_dir = dir.join("パターン");
    e.go(Step::Shape);
    e
}

#[test]
fn 登録した外形は_ほかの作業に同じ寸法で置ける() {
    let dir = folder("パターン");
    let (e, p) = ready();
    let mut e = with_patterns(&dir, e);
    e.select(p, false);
    // 90 度回して登録する。向きも残る
    e.set(Field::Rot, 0, "90");
    e.set(Field::PatternName, 0, "ふた/大");
    e.run(Cmd::PatternAdd, 0);
    assert!(!e.alert, "{}", e.message);
    assert!(dir.join("パターン/ふた_大.dxf").is_file());
    let from = cut_bounds(&e, p);
    let mut other = with_patterns(&dir, editor());
    assert_eq!(other.patterns.entries.len(), 1);
    assert!(other.pattern_thumbs[0].starts_with('M'));
    other.run(Cmd::PatternPick, 0);
    other.run(Cmd::PatternPlace, -1);
    assert!(!other.alert, "{}", other.message);
    let part = &other.doc.parts[0];
    assert_eq!(part.name, "ふた_大");
    assert!(other.doc.decided(part));
    let to = cut_bounds(&other, part.id);
    assert!(
        (to.w() - from.w()).abs() < 0.01 && (to.h() - from.h()).abs() < 0.01,
        "{from:?} {to:?}"
    );
    let on = e.doc.part(p).unwrap().lines.iter().filter(|l| l.on).count();
    assert_eq!(part.lines.iter().filter(|l| l.on).count(), on);
    other.run(Cmd::Undo, 0);
    assert!(other.doc.parts.is_empty());
}

#[test]
fn 名前が空なら部品の名前で登録し_同じ名前は確かめる() {
    let dir = folder("上書き");
    let (mut e, _) = square();
    e.pattern_dir = dir.clone();
    let name = e.doc.parts[0].name.clone();
    e.run(Cmd::PatternAdd, 0);
    let file = dir.join(format!("{name}.dxf"));
    let first = std::fs::read(&file).unwrap();
    e.set(Field::Width, 0, "150");
    e.run(Cmd::PatternAdd, 0);
    assert_eq!(e.dialog, Dialog::PatternOverwrite, "{}", e.message);
    e.run(Cmd::CloseDialog, 0);
    assert!(e.pending.is_none());
    assert_eq!(std::fs::read(&file).unwrap(), first);
    e.run(Cmd::PatternAdd, 0);
    e.run(Cmd::PatternOverwrite, 0);
    assert_eq!(e.dialog, Dialog::None);
    let w = e.patterns.entries[0].result.as_ref().unwrap().w;
    assert!((w - 150.0).abs() < 0.01, "{w}");
}

#[test]
fn 縮尺が決まっていない部品と_書けないフォルダは断る() {
    let dir = folder("断る");
    let mut e = editor();
    let p = open(&mut e, "型紙.png", card());
    let mut e = with_patterns(&dir, e);
    e.run(Cmd::Trace, 0);
    e.select(p, false);
    e.run(Cmd::PatternAdd, 0);
    assert!(e.alert && e.message.contains("縮尺"), "{}", e.message);
    assert!(!dir.join("パターン").exists());
    let (mut e, _) = square();
    let file = dir.join("ただのファイル");
    std::fs::write(&file, "x").unwrap();
    e.pattern_dir = file.join("パターン");
    e.run(Cmd::PatternAdd, 0);
    assert!(e.alert && e.message.contains("書けません"), "{}", e.message);
}

#[test]
fn 消すときは確かめてから_ごみ箱へ移す処理を呼ぶ() {
    let dir = folder("消す");
    let (mut e, _) = square();
    e.pattern_dir = dir.clone();
    e.run(Cmd::PatternAdd, 0);
    let moved: std::rc::Rc<std::cell::RefCell<Vec<PathBuf>>> = Default::default();
    let log = moved.clone();
    e.trash = std::rc::Rc::new(move |f: &FilePath| {
        log.borrow_mut().push(f.into());
        Ok(())
    });
    e.run(Cmd::PatternRemove, 0);
    assert_eq!(e.dialog, Dialog::PatternDelete, "{}", e.message);
    assert!(moved.borrow().is_empty());
    e.run(Cmd::CloseDialog, 0);
    e.run(Cmd::PatternRemoveYes, 0);
    assert!(moved.borrow().is_empty(), "やめた後は消さない");
    e.run(Cmd::PatternRemove, 0);
    e.run(Cmd::PatternRemoveYes, 0);
    assert_eq!(*moved.borrow(), [e.patterns.entries[0].file.clone()]);
    // 移せないときは、理由を出して残す
    e.trash = std::rc::Rc::new(|_: &FilePath| Err("移せません。".into()));
    e.run(Cmd::PatternRemove, 0);
    e.run(Cmd::PatternRemoveYes, 0);
    assert!(e.alert);
    assert!(e.patterns.entries[0].file.is_file());
}

#[test]
fn 出力の画面では_パターンを置けず_作業を開き直しても置き場は変わらない() {
    let dir = folder("出力では");
    let (mut e, _) = square();
    e.pattern_dir = dir.join("p");
    e.run(Cmd::PatternAdd, 0);
    let work = dir.join("作業.kataz");
    e.save_to(&work).unwrap();
    e.open_work(&work, false).unwrap();
    assert_eq!(e.pattern_dir, dir.join("p"));
    assert_eq!(e.patterns.entries.len(), 1);
    e.go(Step::Output);
    let before = json(&e);
    for cmd in [Cmd::PatternPlace, Cmd::PatternRemove, Cmd::PatternAdd] {
        e.run(cmd, 0);
        assert_eq!(json(&e), before);
        assert_eq!(e.dialog, Dialog::None);
    }
}

/// `w`×`h` mm の四角を置いて、DXF の出力の画面にする
fn output_of(w: &str, h: &str) -> Editor {
    let mut e = editor();
    e.set(Field::ShapeW, 0, w);
    e.set(Field::ShapeH, 0, h);
    e.run(Cmd::PutRect, 0);
    e.go(Step::Output);
    e.run(Cmd::Fit, 0);
    e
}

fn choose(e: &mut Editor, name: &str) {
    let i = e.paper_choices().iter().position(|c| c == name).unwrap();
    e.run(Cmd::PaperChoice, i as i32);
}

fn register(e: &mut Editor, name: &str, w: &str, h: &str) {
    e.set(Field::PaperW, 0, w);
    e.set(Field::PaperH, 0, h);
    e.set(Field::SizeName, 0, name);
    e.run(Cmd::SizeAdd, 0);
}

fn divided_part(e: &Editor) -> Option<&katagami_core::cut::Split> {
    e.doc.parts[0].split.as_ref()
}

#[test]
fn 大きさを登録して_最適な並びにし_線を動かして元に戻す() {
    let mut e = output_of("500", "200");
    register(&mut e, "小判", "270", "220");
    assert!(!e.alert, "{}", e.message);
    assert_eq!(e.paper_choice(), "小判");
    e.run(Cmd::SplitBest, 0);
    let s = divided_part(&e)
        .unwrap_or_else(|| panic!("分かれていない: {} {}", e.message, e.alert))
        .clone();
    assert_eq!((s.x.len(), s.y.len(), s.paper), (1, 0, (270.0, 220.0)));
    assert!(
        e.message.contains("小判") && e.message.contains("2 枚"),
        "{}",
        e.message
    );
    e.set(Field::JointAt, 0, "240");
    assert_eq!(divided_part(&e).unwrap().x[0].at, 240.0, "{}", e.message);
    e.run(Cmd::Undo, 0);
    assert_eq!(divided_part(&e), Some(&s));
    e.run(Cmd::Undo, 0);
    assert!(divided_part(&e).is_none());
}

#[test]
fn 自動は_チェックした紙から選び_一枚に収まれば分けない() {
    let mut e = output_of("200", "500");
    choose(&mut e, "自動");
    e.run(Cmd::SplitBest, 0);
    assert_eq!(
        e.doc.parts[0].split.as_ref().unwrap().paper.0.min(210.0),
        210.0
    );
    assert!(e.message.contains("2 枚"), "{}", e.message);
    // A2 にもチェックを付けると、1 枚に収まる
    let a2 = e.auto_papers().iter().position(|p| p.0 == "A2").unwrap();
    assert!(!e.auto_papers()[a2].1);
    e.run(Cmd::SizeAuto, a2 as i32);
    e.run(Cmd::SplitBest, 0);
    assert!(divided_part(&e).is_none(), "{}", e.message);
    assert!(
        e.message.contains("分ける必要はありません"),
        "{}",
        e.message
    );
    for i in 0..3 {
        if e.auto_papers()[i].1 {
            e.run(Cmd::SizeAuto, i as i32);
        }
    }
    e.run(Cmd::SplitBest, 0);
    assert!(e.alert && e.message.contains("チェック"), "{}", e.message);
}

#[test]
fn 登録した大きさは_開き直しても初期値に戻しても残り_pdf_でも選べる() {
    let dir = folder("大きさ");
    let mut e = output_of("500", "200");
    register(&mut e, "", "250", "350");
    assert_eq!(e.set.sizes[0].name, "250 × 350 mm");
    let file = dir.join("settings.json");
    e.set.save(&file).unwrap();
    let (loaded, warn) = Settings::load(&file);
    assert!(warn.is_none(), "{warn:?}");
    let mut again = Editor::new(loaded);
    again.resize(1200, 800);
    again.run(Cmd::ResetSettings, 0);
    assert_eq!(again.set.sizes, e.set.sizes);
    assert!(again.paper_choices().contains(&"250 × 350 mm".to_string()));
    // PDF の紙の種類にも出る
    e.run(Cmd::OutPdf, 0);
    e.run(Cmd::PrintKind, 4);
    assert_eq!(
        e.doc.print.kind,
        katagami_core::print::Paper::Custom(250.0, 350.0)
    );
    // 消すと、選択欄からなくなる
    e.run(Cmd::OutDxf, 0);
    choose(&mut e, "250 × 350 mm");
    e.run(Cmd::SizeRemove, 0);
    assert!(e.set.sizes.is_empty(), "{}", e.message);
    e.run(Cmd::SizeRemove, 0);
    assert!(e.alert);
}

#[test]
fn 同じ名前の大きさは確かめ_使えない値は断り_古い設定も開ける() {
    let mut e = output_of("500", "200");
    register(&mut e, "帳票", "200", "300");
    register(&mut e, "帳票", "210", "320");
    assert_eq!(e.dialog, Dialog::SizeOverwrite, "{}", e.message);
    e.run(Cmd::CloseDialog, 0);
    assert_eq!(e.set.sizes[0].w, 200.0);
    register(&mut e, "帳票", "210", "320");
    e.run(Cmd::SizeOverwrite, 0);
    assert_eq!((e.set.sizes.len(), e.set.sizes[0].w), (1, 210.0));
    for (name, w) in [("A4", "200"), ("小さい", "10"), (&"あ".repeat(41), "200")] {
        register(&mut e, name, w, "300");
        assert!(e.alert, "{name} {w}");
        assert_eq!(e.set.sizes.len(), 1);
    }
    let file = folder("古い設定").join("settings.json");
    std::fs::write(&file, r#"{"range":[900.0,800.0],"paper":[297.0,210.0]}"#).unwrap();
    let (old, warn) = Settings::load(&file);
    assert!(warn.is_none(), "{warn:?}");
    assert!(old.sizes.is_empty() && old.auto_skip == ["A2"]);
    assert_eq!(Editor::new(old).paper_choice(), "A4");
}

#[test]
fn 点を引いている間に消しても_落ちず_ほかの点は動かない() {
    let (mut e, p) = ready();
    e.pick(Tool::Points);
    let edge = at(&e, p, 80.0, 300.0);
    click(&mut e, edge);
    e.run(Cmd::FitSelected, 0);
    let last = e.line().unwrap().v.len() - 1;
    for i in [last, 0] {
        let l = e.line().unwrap();
        let i = i.min(l.v.len() - 1);
        let from = e.doc.to_sheet(e.part().unwrap()).apply(l.v[i].p);
        let v = e.view();
        e.down(v.to_screen(from), Button::Left, Mods::default());
        e.moved(v.to_screen(from + pt(5.0, 5.0)), false);
        e.run(Cmd::Delete, 0);
        let left = json(&e);
        e.moved(v.to_screen(from + pt(9.0, 9.0)), false);
        e.up(v.to_screen(from + pt(9.0, 9.0)));
        e.last_down = None;
        assert_eq!(json(&e), left, "消した後に、別の点が動いた");
    }
}

#[test]
fn 回転と反転と縦横別の寸法を持つ部品は_パターンと貼り付けで同じ寸法になる() {
    let (mut e, p) = ready();
    e.pattern_dir = folder("形の寸法");
    e.go(Step::Shape);
    e.select(p, false);
    e.run(Cmd::Lock, 0);
    e.set(Field::Width, 0, "130");
    e.set(Field::Height, 0, "70");
    e.run(Cmd::Trace, 0);
    e.run(Cmd::FlipX, 0);
    e.set(Field::Rot, 0, "20");
    let size = |e: &Editor, id: Id| {
        let m = e.doc.part(id).unwrap().placement();
        e.doc
            .finished(e.doc.part(id).unwrap())
            .iter()
            .filter_map(|c| c.path.transform(&m, 0.005).bounds())
            .map(|b| (b.w(), b.h()))
            .collect::<Vec<_>>()
    };
    let want = size(&e, p);
    let same = |got: Vec<(f64, f64)>| {
        assert_eq!(got.len(), want.len());
        for (a, b) in got.iter().zip(&want) {
            assert!(
                (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05,
                "{a:?} {b:?}"
            );
        }
    };
    e.put(Field::PatternName, "斜め");
    e.run(Cmd::PatternAdd, 0);
    assert!(!e.alert, "{}", e.message);
    e.run(Cmd::PatternPlace, -1);
    same(size(&e, e.parts[0]));
    e.select(p, false);
    e.copy().unwrap();
    e.paste_parts().unwrap();
    assert_ne!(e.parts[0], p);
    same(size(&e, e.parts[0]));
}

#[test]
fn コピーした部品は_別の作業を開いても貼れる() {
    let (mut e, p) = ready();
    let other = folder("別の作業").join("b.katagami");
    ready().0.save_to(&other).unwrap();
    e.select(p, false);
    e.copy().unwrap();
    e.open_work(&other, false).unwrap();
    assert!(e.has_clip());
    let n = e.doc.parts.len();
    e.paste_parts().unwrap();
    assert_eq!(e.doc.parts.len(), n + 1, "{}", e.message);
}

#[test]
fn このパソコンにない材料の補正は_使わないことを知らせる() {
    let (mut e, _) = ready();
    e.go(Step::Output);
    e.run(Cmd::OutPdf, 0);
    e.doc.print.material = "帆布".into();
    e.print_view = None;
    let v = e.print_view();
    assert!(v.issues.iter().any(|i| i.text.contains("帆布")));
}

#[test]
fn 紙を重ねた細工の作業でも_点検の行は増えすぎない() {
    let (mut e, _) = ready();
    e.go(Step::Output);
    e.run(Cmd::OutPdf, 0);
    let sheet = |x| katagami_core::print::Sheet {
        at: pt(x, 0.0),
        paper: (210.0, 297.0),
    };
    e.doc.print.sheets = (0..500)
        .map(|i| sheet(if i < 250 { 0.0 } else { 199.0 }))
        .collect();
    e.doc.print.moved = true;
    let v = e.print_view();
    assert!(v.issues.len() <= 60, "{}", v.issues.len());
}

#[test]
fn 情報の小窓を開き直すと_確かめた結果は消える() {
    let mut e = editor();
    e.run(Cmd::About, 0);
    e.update = update::Check::Latest;
    e.run(Cmd::CloseDialog, 0);
    e.run(Cmd::About, 0);
    assert_eq!(e.update, update::Check::Idle);
    // 確かめている途中なら残し、二度目は問い合わせない
    assert!(e.update.start());
    e.run(Cmd::CloseDialog, 0);
    e.run(Cmd::About, 0);
    assert!(!e.update.start());
}

#[test]
fn 小窓が開いている間は_後ろの形を変える操作が効かない() {
    // Tab キーで後ろのボタンへ移ると、小窓が開いていても押せる
    let (mut e, _) = ready();
    e.run(Cmd::Duplicate, 0);
    let before = json(&e);
    e.dialog = Dialog::About;
    for c in [Cmd::Undo, Cmd::Delete, Cmd::Duplicate, Cmd::FlipX] {
        e.run(c, 0);
        assert_eq!(json(&e), before, "{c:?}");
    }
    e.run(Cmd::CloseDialog, 0);
    e.run(Cmd::Undo, 0);
    assert_ne!(json(&e), before);
}

#[test]
fn 作業を開き直しても_変更の番号は戻らない() {
    // 番号が戻ると、前の作業と同じ番号の変更が、自動保存されない
    let (mut e, _) = ready();
    for _ in 0..5 {
        e.run(Cmd::Duplicate, 0);
    }
    let dir = folder("rev");
    let file = dir.join("a.katagami");
    e.save_to(&file).unwrap();
    for restored in [false, true] {
        let old = e.rev;
        e.open_work(&file, restored).unwrap();
        assert!(e.rev > old, "{} <= {old}", e.rev);
        assert_eq!(e.dirty(), restored);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn 作業と一緒に選んだ物があれば_開かなかったことを知らせる() {
    let (mut e, _) = ready();
    let dir = folder("others");
    let file = dir.join("a.katagami");
    e.save_to(&file).unwrap();
    e.open_work_with(&file, 0).unwrap();
    assert!(!e.alert, "{}", e.message);
    e.open_work_with(&file, 2).unwrap();
    assert!(e.alert && e.message.contains("2 個"), "{}", e.message);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn 点の多いパターンでも_見本は軽く_一覧は_1_秒以内に出る() {
    let dir = folder("thumb");
    let ring = Path::poly(
        (0..20_000).map(|i| {
            let a = i as f64 / 20_000.0 * std::f64::consts::TAU;
            pt(a.cos(), a.sin()) * if i % 2 == 0 { 100.0 } else { 100.4 }
        }),
        true,
    );
    katagami_core::pattern::save(&dir, "多い", &[(ring, false)], false)
        .unwrap_or_else(|_| panic!("パターンを保存できない"));
    let (mut e, _) = square();
    e.pattern_dir = dir.clone();
    e.go(Step::Arrange);
    let at = std::time::Instant::now();
    e.go(Step::Shape);
    assert!(at.elapsed().as_secs_f64() < 1.0, "{:?}", at.elapsed());
    assert_eq!(e.pattern_thumbs.len(), 1);
    let n = e.pattern_thumbs[0].matches(['M', 'L']).count();
    assert!((100..=4100).contains(&n), "{n}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn 四隅や測る点を引いている間に消えても_落ちない() {
    let (mut e, _) = ready();
    e.go(Step::Correct);
    e.pick(Tool::Tilt);
    let v = e.view();
    let p = v.to_screen(pt(10.0, 10.0));
    e.down(p, Button::Left, Mods::default());
    e.run(Cmd::TiltClear, 0);
    e.moved(p + pt(30.0, 30.0), false);
    e.up(p);
    assert!(e.corners.is_empty());
    e.go(Step::Shape);
    e.pick(Tool::Measure);
    let v = e.view();
    let (a, b) = (v.to_screen(pt(30.0, 30.0)), v.to_screen(pt(200.0, 30.0)));
    for q in [a, b] {
        e.down(q, Button::Left, Mods::default());
        e.up(q);
        e.last_down = None;
    }
    e.down(b, Button::Left, Mods::default());
    e.set(Field::Measure, 0, "100");
    e.run(Cmd::MeasureAll, 0);
    e.moved(b + pt(30.0, 30.0), false);
    e.up(b);
}

#[test]
fn 画像を足せなかったときは_取り込んだと知らせない() {
    let mut e = editor();
    // 保存できない作業になる状態にして、足すのを断らせる
    e.doc.sheet = (0.0, 0.0);
    let r = e.import_bytes("a.png", card());
    assert!(r.is_err() || e.alert, "{}", e.message);
    assert!(e.doc.sources.is_empty());
}

#[test]
fn 塗りすぎは_理由を知らせて跡を足さない() {
    let mut e = editor();
    let p = open(&mut e, "a.png", png(2000, 2000, |_| false));
    e.select(p, false);
    e.go(Step::Arrange);
    e.run(Cmd::Recognize, 0);
    e.pick(Tool::Paint);
    e.set(Field::Brush, 0, "2000");
    let v = e.view();
    e.down(v.to_screen(pt(0.0, 1000.0)), Button::Left, Mods::default());
    for k in 0..3000 {
        e.moved(v.to_screen(pt((k % 2) as f64 * 2000.0, 1000.0)), false);
    }
    e.up(v.to_screen(pt(0.0, 1000.0)));
    assert!(
        e.alert && e.message.contains("これ以上は塗れません"),
        "{}",
        e.message
    );
    assert!(e.recog.as_ref().unwrap().item().bin.strokes.is_empty());
    assert!(e.image().unwrap().bin.strokes.is_empty());
}

#[test]
fn 写真_2_枚から保存まで通して_寸法と作業が保たれる() {
    let size = |e: &Editor, id| e.doc.size(e.doc.part(id).unwrap()).unwrap();
    let near = |a: (f64, f64), b: f64| (a.0 - b).abs() < 1.5 && (a.1 - b).abs() < 1.5;
    let dir = folder("長い流れ");
    let mut e = editor();
    // 4 画素が 1 mm。100 mm の四角だけが写っている
    let p = open(
        &mut e,
        "写真1.png",
        png(900, 600, |q| {
            q.x > 80.0 && q.x < 480.0 && q.y > 90.0 && q.y < 490.0
        }),
    );
    let other = open(
        &mut e,
        "写真2.png",
        png(400, 300, |q| {
            q.x > 100.0 && q.x < 300.0 && q.y > 80.0 && q.y < 220.0
        }),
    );
    assert_eq!(e.doc.parts.len(), 2);

    // 傾きを直す
    e.select(p, false);
    e.go(Step::Correct);
    e.pick(Tool::Tilt);
    e.corners = vec![
        pt(80.0, 90.0),
        pt(480.0, 90.0),
        pt(480.0, 490.0),
        pt(80.0, 490.0),
    ];
    e.set(Field::TiltW, 0, "100");
    e.set(Field::TiltH, 0, "100");
    e.run(Cmd::TiltApply, 0);
    assert!(!e.alert, "{}", e.message);
    let whole = e.parts[0];
    assert!(e.doc.decided(e.doc.part(whole).unwrap()));

    // 切り抜く
    e.go(Step::Arrange);
    let b = e.doc.picture(e.doc.part(whole).unwrap()).unwrap().bounds();
    let (a, c) = (
        at(&e, whole, 2.0, 2.0),
        at(&e, whole, b.max.x - 2.0, b.max.y - 2.0),
    );
    e.pick(Tool::CropRect);
    drag(&mut e, a, c);
    assert!(!e.alert, "{}", e.message);
    let part = e.parts[0];
    assert_ne!(part, whole);

    // 型紙の上の辺の 2 点で寸法を決めて、外形を取る。位置は一度認識して調べる
    e.run(Cmd::Trace, 0);
    let b = e.doc.outline_box(e.doc.part(part).unwrap()).unwrap();
    e.measure = vec![
        at(&e, part, b.min.x, b.min.y),
        at(&e, part, b.max.x, b.min.y),
    ];
    e.set(Field::Measure, 0, "600");
    e.run(Cmd::MeasurePart, 0);
    assert!(e.doc.part(part).unwrap().lines.is_empty(), "{}", e.message);
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    assert!(near(size(&e, part), 600.0), "{:?}", size(&e, part));

    // 角を足して、消す
    let outer = |e: &Editor| {
        let lines = &e.doc.part(part).unwrap().lines;
        let l = lines.iter().find(|l| l.on && l.kind == LineKind::Outer);
        l.unwrap().clone()
    };
    let before = outer(&e);
    let bounds = before.path.bounds().unwrap();
    e.lines = vec![before.id];
    e.pick(Tool::AddPoint);
    e.lines = vec![before.id];
    // 画像の画素で、外形の上の辺の中ほど
    let seg = before
        .path
        .segs()
        .min_by(|a, b| a.at(0.5).y.total_cmp(&b.at(0.5).y))
        .unwrap();
    let m = e.doc.to_sheet(e.doc.part(part).unwrap());
    let on_line = m.apply(seg.at(0.5));
    click(&mut e, on_line);
    let n = before.path.v.len();
    assert_eq!(outer(&e).path.v.len(), n + 1, "{}", e.message);
    let added = e.points.clone();
    e.pick(Tool::Points);
    e.lines = vec![before.id];
    e.points = if added.is_empty() {
        let v = outer(&e).path.v;
        (0..v.len())
            .filter(|i| v[*i].p.dist(seg.at(0.5)) < 2.0)
            .collect()
    } else {
        added
    };
    e.run(Cmd::Straighten, 0);
    assert_eq!(outer(&e).path.v.len(), n, "{}", e.message);
    assert_eq!(outer(&e).path.bounds().unwrap(), bounds);

    // 広げる
    e.set(Field::Outer, 0, "5");
    let cut = e.cut_size(part).unwrap();
    assert!(near(cut, 610.0), "{cut:?}");

    // パターンに登録して置き、コピーして貼る
    e.pattern_dir = dir.join("パターン");
    e.select(part, false);
    e.run(Cmd::PatternAdd, 0);
    assert!(!e.alert, "{}", e.message);
    e.run(Cmd::PatternPlace, 0);
    assert!(!e.alert, "{}", e.message);
    let placed = e.parts[0];
    assert_ne!(placed, part);
    assert!(near(size(&e, placed), 600.0), "{:?}", size(&e, placed));
    e.select(part, false);
    e.copy().unwrap();
    e.paste_parts().unwrap();
    let pasted = e.parts[0];
    assert_eq!(size(&e, pasted), size(&e, part));

    // DXF を最適に分ける
    e.select(part, false);
    e.go(Step::Output);
    e.run(Cmd::PaperChoice, 0);
    e.run(Cmd::SplitBest, 0);
    assert!(!e.alert, "{}", e.message);
    assert!(e.doc.part(part).unwrap().split.is_some(), "{}", e.message);
    let pieces = e.pieces();
    let mine = pieces.iter().find(|x| x.0 == part).unwrap();
    assert!(mine.1.as_ref().unwrap().list.len() > 1);
    let files = e.export_to(&dir.join("型紙.dxf"));
    assert!(files.is_ok(), "{files:?}");

    // PDF の紙を動かす
    e.run(Cmd::OutPdf, 0);
    assert!(!e.doc.print.sheets.is_empty(), "{}", e.message);
    e.sheet = Some(0);
    let was = e.doc.print.sheets[0].at;
    e.nudge(pt(3.0, 0.0));
    assert_eq!(e.doc.print.sheets[0].at, was + pt(3.0, 0.0));
    assert!(e.doc.print.moved);
    e.save_pdf(&dir.join("型紙.pdf")).unwrap();

    // 全部元に戻して、全部やり直す
    let done = json(&e);
    let sizes: Vec<_> = [part, placed, pasted, other]
        .map(|id| size(&e, id))
        .to_vec();
    while e.can_undo() {
        e.run(Cmd::Undo, 0);
    }
    assert!(e.doc.parts.is_empty(), "残り {}", e.doc.parts.len());
    while e.can_redo() {
        e.run(Cmd::Redo, 0);
    }
    assert_eq!(json(&e), done);

    // 保存して開き直す
    let work = dir.join("作業.katagami");
    e.save_to(&work).unwrap();
    let mut r = editor();
    r.open_work(&work, false).unwrap();
    assert_eq!(json(&r), done);
    assert_eq!(
        [part, placed, pasted, other]
            .map(|id| size(&r, id))
            .to_vec(),
        sizes
    );
}

fn entry(e: &mut Editor, name: &str, w: &str, h: &str) {
    e.set(Field::EntryName, 0, name);
    e.set(Field::EntryW, 0, w);
    e.set(Field::EntryH, 0, h);
    e.run(Cmd::EntryAdd, 0);
}

/// 保存した設定を読み直して、新しい作業を始める
fn restart(e: &Editor, name: &str) -> Editor {
    let file = folder(name).join("settings.json");
    e.set.save(&file).unwrap();
    let (set, warn) = Settings::load(&file);
    assert!(warn.is_none(), "{warn:?}");
    let mut e = Editor::new(set);
    e.resize(1200, 800);
    e
}

#[test]
fn 登録を初期値にすると_新しい作業に効き_開いた作業は変わらない() {
    let mut e = editor();
    let work = folder("初期値の作業").join("作業.kataz");
    e.save_to(&work).unwrap();
    for (tab, w, h) in [(0, "900", "600"), (1, "1000", "800")] {
        e.run(Cmd::SettingsOpen, tab);
        entry(&mut e, "小", w, h);
        assert!(!e.alert, "{}", e.message);
        e.run(Cmd::EntryDefault, 0);
    }
    // 今の作業は変わらない
    assert_eq!(
        (e.set.range, e.doc.sheet),
        ((1500.0, 1200.0), (1800.0, 1200.0))
    );
    let mut new = restart(&e, "登録を残す");
    assert_eq!(
        (new.set.range, new.doc.sheet),
        ((900.0, 600.0), (1000.0, 800.0))
    );
    new.open_work(&work, false).unwrap();
    assert_eq!(new.doc.sheet, (1800.0, 1200.0));
    assert_eq!(new.set.range, (900.0, 600.0));
    // 手順 3 の選択欄と、今の作業で使う
    new.run(Cmd::SheetChoose, 1);
    assert_eq!(new.doc.sheet, (1000.0, 800.0));
    new.run(Cmd::SettingsOpen, 0);
    new.run(Cmd::EntryPick, 0);
    new.run(Cmd::EntryUse, 0);
    assert_eq!(new.set.range, (1500.0, 1200.0));
}

#[test]
fn 登録は_直して消せて_同じ名前は確かめ_最後の_1_件は消せない() {
    let mut e = editor();
    e.run(Cmd::SettingsOpen, 0);
    e.run(Cmd::EntryRemove, 0);
    assert!(e.alert && e.message.contains("最後"), "{}", e.message);
    entry(&mut e, "小", "900", "600");
    entry(&mut e, "小", "800", "500");
    assert_eq!(e.dialog, Dialog::SettingsEntry);
    e.run(Cmd::CloseDialog, 0);
    assert_eq!(e.dialog, Dialog::Settings);
    assert_eq!(e.set.ranges[1].w, 900.0);
    entry(&mut e, "小", "800", "500");
    e.run(Cmd::EntryOverwrite, 0);
    assert_eq!((e.set.ranges.len(), e.set.ranges[1].w), (2, 800.0));
    // 初期値の名前を直すと、初期値も付いていく
    e.run(Cmd::EntryPick, 0);
    e.set(Field::EntryName, 0, "大");
    e.run(Cmd::EntrySave, 0);
    assert_eq!(e.set.range_default, "大");
    e.run(Cmd::EntryRemove, 0);
    assert_eq!(
        (e.set.ranges.len(), e.set.range_default.as_str()),
        (1, "小")
    );
    for (w, h) in [("10", "500"), ("900", "30000"), ("あ", "1")] {
        entry(&mut e, "x", w, h);
        assert!(e.alert, "{w} {h}");
    }
    for i in 0..40 {
        entry(&mut e, &format!("n{i}"), "100", "100");
    }
    assert_eq!(e.set.ranges.len(), 30);
}

#[test]
fn 出力の初期値は_新しい作業の_pdf_と_dxf_に効く() {
    let mut e = output_of("500", "200");
    e.set(Field::Overlap, 0, "25");
    e.set(Field::PaperW, 0, "400");
    e.set(Field::MarkLen, 0, "8");
    e.run(Cmd::OnlySelected, 0);
    e.run(Cmd::KeepDxf, 0);
    e.run(Cmd::OutPdf, 0);
    e.run(Cmd::PrintKind, 2);
    e.set(Field::PrintMargin, 0, "7");
    e.run(Cmd::PrintCross, 0);
    e.run(Cmd::KeepPdf, 0);
    assert!(!e.alert, "{}", e.message);
    // 覚えた後で変えても、初期値は変わらない
    e.set(Field::Overlap, 0, "3");
    let new = restart(&e, "出力の初期値");
    assert_eq!(
        (
            new.set.overlap,
            new.set.paper.0,
            new.set.mark_len,
            new.only_selected
        ),
        (25.0, 400.0, 8.0, true)
    );
    assert_eq!(new.doc.print.kind, katagami_core::print::Paper::A3);
    assert_eq!((new.doc.print.margin, new.doc.print.cross), (7.0, false));
    assert!(new.doc.print.sheets.is_empty());
    // 初期値に戻すと、出力の初期値はなくなり、登録は残る
    let mut e = new;
    e.run(Cmd::SettingsOpen, 0);
    entry(&mut e, "残る", "900", "600");
    e.run(Cmd::ResetAsk, 0);
    assert_eq!(e.dialog, Dialog::SettingsReset);
    assert!(e.set.pdf_default.is_some());
    e.run(Cmd::ResetSettings, 0);
    assert_eq!(e.dialog, Dialog::Settings);
    assert!(e.set.pdf_default.is_none() && e.set.dxf_default.is_none());
    assert_eq!(e.set.ranges.len(), 2);
}

#[test]
fn パターンの保存先を変えられ_なくなった保存先は知らせて登録を断る() {
    let dir = folder("保存先");
    let (home, moved) = (dir.join("元"), dir.join("先"));
    std::fs::create_dir_all(&moved).unwrap();
    let (mut e, _) = square();
    e.set_pattern_home(home.clone());
    e.run(Cmd::PatternAdd, 0);
    assert_eq!(e.patterns.entries.len(), 1, "{}", e.message);
    e.change_pattern_dir(&moved).unwrap();
    assert!(e.patterns.entries.is_empty());
    assert_eq!(
        std::fs::read_dir(&moved).unwrap().count(),
        0,
        "試しに作った物が残った"
    );
    e.set(Field::PatternName, 0, "先の形");
    e.run(Cmd::PatternAdd, 0);
    assert!(moved.join("先の形.dxf").is_file());
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1);
    assert!(e.change_pattern_dir(&dir.join("ない")).is_err());
    assert_eq!(e.set.pattern_dir, moved);
    // 次に起動したときになくなっていても、黙って元の場所にしない
    let mut set = e.set.clone();
    set.pattern_dir = dir.join("外した");
    let mut new = Editor::new(set);
    new.set_pattern_home(home.clone());
    assert!(new.pattern_missing());
    let (mut new, _) = {
        new.set(Field::ShapeW, 0, "50");
        new.set(Field::ShapeH, 0, "50");
        new.run(Cmd::PutRect, 0);
        new.go(Step::Shape);
        new.select(new.doc.parts[0].id, false);
        (new, ())
    };
    assert!(new.patterns.entries.is_empty() && new.pattern_gone);
    let note = crate::state::state(&mut new).pattern_note;
    assert!(note.contains("見つかりません"), "{note}");
    new.run(Cmd::PatternAdd, 0);
    assert!(
        new.alert && new.message.contains("見つかりません"),
        "{}",
        new.message
    );
    assert!(!dir.join("外した").exists());
    new.run(Cmd::PdirDefault, 0);
    assert_eq!(
        (new.pattern_dir.clone(), new.patterns.entries.len()),
        (home, 1)
    );
}

#[test]
fn 水平_垂直_45度で測ると_斜めに引いても_その線の上の距離になる() {
    let (mut e, _) = square();
    // 回した部品でも、シートの向きで測る
    e.set(Field::Rot, 0, "30");
    e.pick(Tool::Measure);
    let a = e.view().to_sheet(pt(300.0, 500.0));
    let to = a + pt(60.0, -40.0);
    for (mode, expect) in [
        (1, pt(60.0, 0.0)),
        (2, pt(0.0, -40.0)),
        (3, pt(50.0, -50.0)),
        (0, pt(60.0, -40.0)),
    ] {
        e.run(Cmd::MeasureDir, mode);
        e.measure.clear();
        click(&mut e, a);
        click(&mut e, to);
        let d = e.measure[1] - e.measure[0];
        assert!((d - expect).len() < 1e-6, "{mode}: {d:?}");
    }
    // 切り替えると、2 点目が新しい向きへ合う
    e.run(Cmd::MeasureDir, 3);
    let d = e.measure[1] - e.measure[0];
    assert!((d.len() - 50.0 * 2f64.sqrt()).abs() < 1e-6, "{d:?}");
    // 1 点目をつかんで動かしても、もう一方を基準に 45 度のまま
    let (p, other) = (e.measure[0], e.measure[1]);
    drag(&mut e, p, p + pt(-10.0, 2.0));
    let d = e.measure[0] - other;
    assert!((d.x.abs() - d.y.abs()).abs() < 1e-6, "{d:?}");
    // 自由のときの Shift は、いちばん近い向き
    e.run(Cmd::MeasureDir, 0);
    e.measure = vec![a];
    let v = e.view();
    let shift = Mods {
        ctrl: false,
        shift: true,
    };
    e.down(v.to_screen(a + pt(40.0, 36.0)), Button::Left, shift);
    e.up(v.to_screen(a + pt(40.0, 36.0)));
    let d = e.measure[1] - a;
    assert!((d - pt(38.0, 38.0)).len() < 1e-6, "{d:?}");
}

#[test]
fn 保存の確かめの言葉は_閉じるときと開くときで変わる() {
    let mut e = editor();
    e.dialog = Dialog::Confirm;
    for (then, word) in [
        (Then::Quit, "閉じる"),
        (Then::Open(None), "開く"),
        (Then::Open(Some("a.kataz".into())), "開く"),
    ] {
        e.then = Some(then);
        let s = crate::state::state(&mut e);
        for t in [
            s.confirm_save,
            s.confirm_discard,
            s.confirm_stop,
            s.dialog_text,
        ] {
            assert!(
                t.contains(word) || t.contains(&word.replace('く', "き")),
                "{t}"
            );
            assert!(!t.contains("続ける"), "{t}");
        }
    }
}

/// 画像 1 枚を取り込んで、認識の画面を開く
fn recognizing() -> (Editor, Id) {
    let mut e = editor();
    let p = open(&mut e, "a.png", card());
    e.go(Step::Shape);
    e.select(p, false);
    e.run(Cmd::Recognize, 0);
    assert!(e.recog.is_some(), "{}", e.message);
    (e, p)
}

fn paths(e: &Editor, p: Id) -> Vec<katagami_core::geom::Path> {
    e.doc
        .part(p)
        .unwrap()
        .lines
        .iter()
        .map(|l| l.path.clone())
        .collect()
}

#[test]
fn 下書きの線と決めた線は同じで_元に戻すのは_1_回() {
    let (mut e, p) = recognizing();
    let (undo, rev) = (e.undo.len(), e.rev);
    e.set(Field::Threshold, 0, "120");
    e.set(Field::Spot, 0, "300");
    let shown: Vec<_> = e
        .found()
        .unwrap()
        .lines
        .iter()
        .map(|t| t.path.clone())
        .collect();
    assert_eq!(shown.len(), 2);
    assert_eq!(
        (e.undo.len(), e.rev),
        (undo, rev),
        "決めるまで作業を変えない"
    );
    e.run(Cmd::RecogApply, 0);
    assert!(e.recog.is_none() && e.step == Step::Shape);
    assert_eq!(paths(&e, p), shown);
    assert_eq!(e.doc.part(p).unwrap().bin.as_ref().unwrap().threshold, 120);
    assert_eq!(e.undo.len(), undo + 1);
    e.run(Cmd::Undo, 0);
    assert!(paths(&e, p).is_empty() && e.doc.part(p).unwrap().bin.is_none());
}

#[test]
fn やめると作業は変わらず_変えていれば先に確かめる() {
    let (mut e, _) = recognizing();
    let (rev, undo, view) = (e.rev, e.undo.len(), e.sheet_view.zoom);
    e.run(Cmd::Cancel, 0);
    assert!(e.recog.is_none(), "変えていなければ、すぐ戻る");
    e.run(Cmd::Recognize, 0);
    e.run(Cmd::Invert, 0);
    e.wheel(pt(100.0, 100.0), 300.0);
    e.run(Cmd::Cancel, 0);
    assert_eq!(e.dialog, Dialog::RecognizeDiscard);
    // Esc は、まず確かめの小窓を閉じる
    e.run(Cmd::Cancel, 0);
    assert!(e.recog.is_some() && e.dialog == Dialog::None);
    e.run(Cmd::RecogQuit, 0);
    e.run(Cmd::RecogDiscard, 0);
    assert!(e.recog.is_none());
    assert_eq!((e.rev, e.undo.len(), e.sheet_view.zoom), (rev, undo, view));
}

#[test]
fn 認識の画面を開いている間は_ほかの操作が効かない() {
    let (mut e, p) = recognizing();
    let doc = serde_json_of(&e);
    for cmd in [
        Cmd::Delete,
        Cmd::Duplicate,
        Cmd::SettingsOpen,
        Cmd::SelectAll,
        Cmd::OutPdf,
    ] {
        e.run(cmd, 0);
        assert!(e.alert && e.message == BUSY, "{cmd:?}");
        e.say("");
    }
    e.go(Step::Correct);
    e.nudge(pt(1.0, 0.0));
    e.set(Field::Name, 0, "別の名前");
    e.pick(Tool::Rect);
    assert_eq!(e.message, BUSY);
    assert_eq!(serde_json_of(&e), doc);
    assert_eq!(
        (e.step, e.dialog, e.parts.clone()),
        (Step::Shape, Dialog::None, vec![p])
    );
    assert!(!recog_allows(Cmd::Paste) && !recog_allows(Cmd::OpenWork) && recog_allows(Cmd::Save));
}

fn serde_json_of(e: &Editor) -> usize {
    store::pack(&e.doc).unwrap().len()
}

#[test]
fn 手で直した線は_置き換えるか残すか戻るかを選ぶ() {
    for keep in [false, true] {
        let (mut e, p) = recognizing();
        e.run(Cmd::RecogApply, 0);
        let line = e.doc.part(p).unwrap().lines[0].id;
        e.doc.change_line(p, line, |path| {
            path.transform(&katagami_core::geom::Affine::translate(pt(3.0, 0.0)), 0.01)
        });
        let moved = paths(&e, p);
        e.run(Cmd::Recognize, 0);
        e.run(Cmd::RecogApply, 0);
        assert_eq!(e.dialog, Dialog::RecognizeReplace);
        e.run(Cmd::CloseDialog, 0);
        assert!(e.recog.is_some() && paths(&e, p) == moved, "戻る");
        e.run(Cmd::RecogApply, 0);
        e.run(
            if keep {
                Cmd::RecogKeep
            } else {
                Cmd::RecogReplace
            },
            0,
        );
        assert!(e.recog.is_none());
        assert_eq!(paths(&e, p).len(), 2);
        assert_eq!(paths(&e, p).contains(&moved[0]), keep);
    }
}

#[test]
fn 複数の部品は順に送り_前へも戻れる() {
    let mut e = editor();
    let a = open(&mut e, "a.png", card());
    e.run(Cmd::Duplicate, 0);
    let b = e.parts[0];
    e.go(Step::Arrange);
    e.run(Cmd::SelectAll, 0);
    e.run(Cmd::Recognize, 0);
    assert_eq!(e.recog.as_ref().unwrap().items.len(), 2);
    let second = e.recog.as_ref().unwrap().items[1].part;
    e.set(Field::Threshold, 0, "100");
    e.run(Cmd::RecogNext, 0);
    assert_eq!(e.recog.as_ref().unwrap().at, 1);
    e.run(Cmd::Holes, 0);
    e.run(Cmd::RecogPrev, 0);
    assert_eq!(e.recog.as_ref().unwrap().item().bin.threshold, 100);
    let undo = e.undo.len();
    e.run(Cmd::RecogNext, 0);
    e.run(Cmd::RecogApply, 0);
    assert_eq!(e.undo.len(), undo + 1);
    assert_eq!(e.step, Step::Arrange);
    for p in [a, b] {
        assert_eq!(paths(&e, p).len(), 2);
    }
    assert!(e.doc.part(second).unwrap().finish.holes);
    // 選んでいなければ、全部が対象
    e.run(Cmd::Cancel, 0);
    e.parts.clear();
    e.run(Cmd::Recognize, 0);
    assert_eq!(e.recog.as_ref().unwrap().items.len(), 2);
}

#[test]
fn 認識の設定は保存して開き直しても残り_傾き補正のやり直しで跡が消える() {
    let (mut e, p) = recognizing();
    e.pick(Tool::Paint);
    e.set(Field::Brush, 0, "60");
    let v = e.view();
    drag_screen(
        &mut e,
        v.to_screen(pt(470.0, 300.0)),
        v.to_screen(pt(620.0, 300.0)),
    );
    e.run(Cmd::RecogApply, 0);
    let work = folder("認識の保存").join("作業.kataz");
    e.save_to(&work).unwrap();
    let mut new = editor();
    new.open_work(&work, false).unwrap();
    let bin = new.doc.part(p).unwrap().bin.clone().unwrap();
    assert_eq!(bin.strokes.len(), 1);
    assert_eq!(new.doc.part(p).unwrap().lines, e.doc.part(p).unwrap().lines);
    // 傾きを直すと部品を置き直すので、部品の設定と跡は残らない
    new.go(Step::Correct);
    new.select(p, false);
    new.corners = vec![
        pt(80.0, 90.0),
        pt(480.0, 90.0),
        pt(480.0, 490.0),
        pt(80.0, 490.0),
    ];
    new.pick(Tool::Tilt);
    new.corners = vec![
        pt(80.0, 90.0),
        pt(480.0, 90.0),
        pt(480.0, 490.0),
        pt(80.0, 490.0),
    ];
    new.set(Field::TiltW, 0, "100");
    new.set(Field::TiltH, 0, "100");
    new.run(Cmd::TiltApply, 0);
    assert!(
        new.doc.parts.iter().all(|p| p.bin.is_none()),
        "{}",
        new.message
    );
}

#[test]
fn 認識した線の使い方を変えるのも_手直しに数える() {
    let (mut e, p) = recognizing();
    e.run(Cmd::RecogApply, 0);
    let line = e.doc.part(p).unwrap().lines[0].id;
    e.select(p, false);
    e.lines = vec![line];
    e.run(Cmd::LineOff, 0);
    e.run(Cmd::Recognize, 0);
    e.run(Cmd::RecogApply, 0);
    assert_eq!(e.dialog, Dialog::RecognizeReplace);
    e.run(Cmd::RecogKeep, 0);
    assert!(
        e.doc
            .part(p)
            .unwrap()
            .lines
            .iter()
            .any(|l| l.id == line && !l.on)
    );
}

#[test]
fn 認識できない部品の線は_決めても消えない() {
    let (mut e, p) = recognizing();
    e.run(Cmd::RecogApply, 0);
    let before = paths(&e, p);
    assert!(!before.is_empty());
    // 切り抜きの枠が、画像の外にある作業 (人からもらったファイル)
    e.doc.part_mut(p).unwrap().crop =
        vec![pt(5000.0, 5000.0), pt(5100.0, 5000.0), pt(5100.0, 5100.0)];
    e.select(p, false);
    e.run(Cmd::Recognize, 0);
    e.run(Cmd::RecogApply, 0);
    assert!(e.recog.is_none(), "{}", e.message);
    assert_eq!(paths(&e, p), before);
}

#[test]
fn 測る向きを続けて切り替えても_点は重ならない() {
    let (mut e, _) = ready();
    e.go(Step::Shape);
    e.pick(Tool::Measure);
    click(&mut e, pt(100.0, 100.0));
    click(&mut e, pt(400.0, 300.0));
    let [a, b] = e.measure[..] else {
        panic!("{:?}", e.measure)
    };
    e.run(Cmd::MeasureDir, 1);
    e.run(Cmd::MeasureDir, 2);
    assert_eq!(e.measure[1], pt(a.x, b.y));
    e.run(Cmd::MeasureDir, 0);
    assert_eq!(e.measure[1], b);
}

use katagami_core::geom::Affine;

#[test]
fn 全部まとめては_手で直した線があれば先に確かめる() {
    let (mut e, p) = recognizing();
    e.run(Cmd::RecogApply, 0);
    let line = e.doc.part(p).unwrap().lines[0].id;
    e.doc.change_line(p, line, |path| {
        path.transform(&Affine::translate(pt(3.0, 0.0)), 0.01)
    });
    let edited = paths(&e, p);
    e.run(Cmd::TraceAll, 0);
    assert_ne!(e.dialog, Dialog::None);
    assert_eq!(paths(&e, p), edited);
    e.run(Cmd::CloseDialog, 0);
    assert_eq!(paths(&e, p), edited);
    e.run(Cmd::TraceAll, 0);
    e.run(Cmd::RecogKeep, 0);
    assert_eq!(e.dialog, Dialog::None);
    assert!(paths(&e, p).iter().any(|x| edited.contains(x)));
    assert!(e.doc.part(p).unwrap().lines.iter().any(|l| l.edited));
    e.run(Cmd::TraceAll, 0);
    e.run(Cmd::RecogReplace, 0);
    assert!(e.doc.part(p).unwrap().lines.iter().all(|l| !l.edited));
}

#[test]
fn 認識の画面で変えた内容があれば_閉じず_ファイルも開かない() {
    let mut e = editor();
    assert!(e.openable().is_ok() && !e.recog_blocks_close());
    let (mut e2, _) = recognizing();
    assert!(e2.openable().is_err());
    assert!(!e2.recog_blocks_close());
    e2.run(Cmd::Invert, 0);
    assert!(e2.recog_blocks_close());
    assert!(e2.recog.is_some());
}

#[test]
fn 認識の画面の穴の点線には_説明が出る() {
    let mut e = editor();
    let ring = png(600, 600, |p| {
        let d = p.dist(pt(300.0, 300.0));
        d < 200.0 && d > 100.0
    });
    let p = open(&mut e, "r.png", ring);
    e.go(Step::Shape);
    e.select(p, false);
    e.run(Cmd::Recognize, 0);
    if !e.recog.as_ref().unwrap().item().holes {
        e.run(Cmd::Holes, 0);
    }
    assert!(!e.recog_words().0.contains("点線"));
    e.run(Cmd::Holes, 0);
    assert!(
        e.recog_words()
            .0
            .contains("点線の穴は、カット線になりません")
    );
}

#[test]
fn 別の部品へ戻ると_引いている途中の跡は捨てる() {
    let mut e = editor();
    let a = open(&mut e, "a.png", card());
    let b = open(&mut e, "b.png", card());
    e.go(Step::Shape);
    e.select(a, false);
    e.select(b, true);
    e.run(Cmd::Recognize, 0);
    e.run(Cmd::Invert, 0);
    e.run(Cmd::RecogNext, 0);
    e.pick(Tool::Paint);
    let at = e.view().to_screen(pt(200.0, 200.0));
    e.down(at, Button::Left, Mods::default());
    e.run(Cmd::Undo, 0);
    e.up(at);
    let r = e.recog.as_ref().unwrap();
    assert!(!r.can_undo(), "跡が別の部品に付いた");
}

#[test]
fn 部品の設定がない作業は_認識の画面を通しても_画像の塗り跡のまま() {
    let (mut e, p) = recognizing();
    e.run(Cmd::RecogQuit, 0);
    let source = e.doc.part(p).unwrap().source;
    let img = e.doc.source_mut(source).unwrap().image.as_mut().unwrap();
    img.bin.strokes.push(katagami_core::raster::Stroke {
        points: vec![pt(600.0, 100.0), pt(620.0, 100.0)],
        radius: 20.0,
        paint: true,
    });
    e.select(p, false);
    e.run(Cmd::Recognize, 0);
    e.run(Cmd::RecogApply, 0);
    assert!(e.doc.part(p).unwrap().bin.is_none());
    let doc = store::unpack(&store::pack(&e.doc).unwrap()).unwrap();
    let img = doc.source(source).unwrap().image.as_ref().unwrap();
    assert_eq!(img.bin.strokes.len(), 1);
    assert_eq!(doc.part(p).unwrap().lines, e.doc.part(p).unwrap().lines);
}

fn lines(e: &Editor, id: Id) -> usize {
    e.doc.part(id).unwrap().lines.len()
}
/// 空いた所に四角の枠を書いて、線だけの部品を作る。
fn frame(e: &mut Editor) -> Id {
    e.go(Step::Shape);
    e.pick(Tool::Rect);
    drag(e, pt(700.0, 300.0), pt(800.0, 400.0));
    e.pick(Tool::Select);
    e.parts[0]
}
/// 画像の部品の上に四角を書く (手で書いた線)。
fn draw_on(e: &mut Editor, part: Id) {
    e.go(Step::Shape);
    e.pick(Tool::Rect);
    let (a, b) = (at(e, part, 100.0, 500.0), at(e, part, 200.0, 560.0));
    let n = lines(e, part);
    drag(e, a, b);
    assert_eq!(lines(e, part), n + 1, "{}", e.message);
    e.pick(Tool::Select);
}
const ERASED: &str =
    "大きさを変えたので、1 個の部品のカット線を消しました。「カット線」で作り直してください。";

#[test]
fn 幅や高さを変えると_画像の部品の線は手書きも消え_元に戻す_1_回で両方戻る() {
    for field in [Field::Width, Field::Height] {
        let (mut e, p) = ready();
        draw_on(&mut e, p);
        e.go(Step::Arrange);
        e.select(p, false);
        e.pick(Tool::Lines);
        e.run(Cmd::SelectAll, 0);
        e.pick(Tool::Select);
        assert!(!e.lines.is_empty());
        let before = json(&e);
        e.set(field, 0, "500");
        assert_eq!(lines(&e, p), 0);
        assert!(e.lines.is_empty() && e.points.is_empty());
        assert!(e.message.contains(ERASED) && !e.alert, "{}", e.message);
        e.run(Cmd::Undo, 0);
        assert_eq!(json(&e), before);
    }
}

#[test]
fn 二点で縮尺を変えると_変わった画像の部品の線だけ消える() {
    for cmd in [Cmd::MeasureAll, Cmd::MeasureSource, Cmd::MeasurePart] {
        let (mut e, p) = ready();
        e.go(Step::Arrange);
        let q = open(&mut e, "別.png", card());
        e.go(Step::Shape);
        e.run(Cmd::Trace, 0);
        let f = frame(&mut e);
        e.go(Step::Arrange);
        e.select(p, false);
        // 別の画像も全体の縮尺に従うので、「全体」では両方消える
        let other = lines(&e, q);
        e.measure = vec![at(&e, p, 80.0, 90.0), at(&e, p, 480.0, 90.0)];
        e.set(Field::Measure, 0, "200");
        e.run(cmd, 0);
        assert_eq!(lines(&e, p), 0, "{cmd:?} {}", e.message);
        let all = cmd == Cmd::MeasureAll;
        assert_eq!(lines(&e, q), if all { 0 } else { other }, "{cmd:?}");
        assert_eq!(lines(&e, f), 1, "線だけの部品は残す");
        let n = if all { 2 } else { 1 };
        let want = ERASED.replace("1 個", &format!("{n} 個"));
        assert!(e.message.contains(&want), "{}", e.message);
    }
}

#[test]
fn 全体の縮尺に戻すと_縮尺が変わる部品の線は消える() {
    let (mut e, p) = ready();
    e.go(Step::Arrange);
    e.set(Field::Width, 0, "500");
    draw_on(&mut e, p);
    e.go(Step::Arrange);
    e.run(Cmd::FollowGlobal, 0);
    assert_eq!(lines(&e, p), 0);
    assert!(e.message.contains(ERASED), "{}", e.message);
}

#[test]
fn 線のある画像に幅を入れると_線が消えた後も_入れた値のまま() {
    let (mut e, p) = ready();
    e.go(Step::Arrange);
    e.set(Field::Width, 0, "200");
    assert_eq!(lines(&e, p), 0);
    assert_eq!(crate::state::state(&mut e).width, "200");
}

#[test]
fn 縮尺が変わらない操作では_線を消さない() {
    let (mut e, p) = ready();
    let n = lines(&e, p);
    e.go(Step::Arrange);
    let w = e.doc.frame_size(e.doc.part(p).unwrap()).unwrap().0;
    e.set(Field::Width, 0, &input::show(w));
    assert_eq!(lines(&e, p), n);
    // 個別の寸法が全体と同じなら、戻しても変わらない
    e.run(Cmd::FollowGlobal, 0);
    assert_eq!(lines(&e, p), n);
    // 同じ 2 点に、同じ長さをもう一度入れる
    e.measure = vec![at(&e, p, 80.0, 90.0), at(&e, p, 480.0, 90.0)];
    e.set(Field::Measure, 0, "100");
    e.run(Cmd::MeasureAll, 0);
    assert_eq!(lines(&e, p), n);
    e.pick(Tool::Select);
    let c = at(&e, p, 300.0, 300.0);
    drag(&mut e, c, c + pt(50.0, -50.0));
    e.nudge(pt(1.0, 0.0));
    for cmd in [Cmd::TurnRight, Cmd::FlipX, Cmd::FlipY, Cmd::Duplicate] {
        e.run(cmd, 0);
    }
    assert_eq!(lines(&e, p), n);
    assert_eq!(lines(&e, e.parts[0]), n);
    assert!(!e.message.contains("カット線を消しました"), "{}", e.message);
}

#[test]
fn カット線の画面では_画像のある部品を動かせず_線だけの部品は動く() {
    let (mut e, p) = ready();
    let f = frame(&mut e);
    let pos = |e: &Editor, id| e.doc.part(id).unwrap().pos;
    let (p0, f0) = (pos(&e, p), pos(&e, f));
    // 選べるが、つまみは出ず、引いても矢印キーでも動かない
    let c = at(&e, p, 300.0, 300.0);
    drag(&mut e, c, c + pt(100.0, -100.0));
    assert_eq!((e.parts.clone(), pos(&e, p)), (vec![p], p0));
    assert!(e.handle().is_none());
    let undo = e.undo.len();
    e.nudge(pt(1.0, 0.0));
    assert_eq!((pos(&e, p), e.undo.len()), (p0, undo));
    // 混じって選んだときは、線だけの部品が動く
    e.parts = vec![p, f];
    e.nudge(pt(1.0, 0.0));
    assert_eq!((pos(&e, p), pos(&e, f)), (p0, f0 + pt(1.0, 0.0)));
    let c = at(&e, p, 300.0, 300.0);
    drag(&mut e, c, c + pt(100.0, -100.0));
    assert_eq!(pos(&e, p), p0);
    assert!(pos(&e, f).dist(f0 + pt(101.0, -100.0)) < 1e-6);
    e.select(f, false);
    assert!(e.handle().is_some(), "線だけの部品は回せる");
}

#[test]
fn カット線の画面の_delete_は_画像のある部品を消さない() {
    let (mut e, p) = ready();
    let f = frame(&mut e);
    // 書いた直後は線を選んでいるので、部品を選び直す
    e.select(p, false);
    e.run(Cmd::Delete, 0);
    assert!(e.doc.part(p).is_some());
    assert_eq!(e.message, "部品を消すのは「切り抜き・配置」でできます。");
    // 線を選んでいれば、線が消える
    e.pick(Tool::Lines);
    e.run(Cmd::SelectAll, 0);
    e.pick(Tool::Select);
    e.run(Cmd::Delete, 0);
    assert!(e.doc.part(p).is_some(), "{}", e.message);
    assert_eq!(lines(&e, p), 0);
    // 混じって選んだときは、線だけの部品が消える
    e.parts = vec![p, f];
    e.lines.clear();
    e.run(Cmd::Delete, 0);
    assert!(e.doc.part(p).is_some() && e.doc.part(f).is_none());
    assert!(e.message.contains("「切り抜き・配置」"), "{}", e.message);
    e.go(Step::Arrange);
    e.parts = vec![p];
    e.run(Cmd::Delete, 0);
    assert!(e.doc.part(p).is_none());
}

// ---- 線を動かす・大きさを変える・まとめて消す ----

/// 縦横 `w`×`h` mm の四角を置いた、手順 4 の作業。周りに余白を取って表示する。
fn boxed(w: &str, h: &str) -> (Editor, Id) {
    let mut e = editor();
    e.go(Step::Shape);
    e.set(Field::ShapeW, 0, w);
    e.set(Field::ShapeH, 0, h);
    e.run(Cmd::PutRect, 0);
    let p = e.parts[0];
    let r = span(&e, p);
    e.sheet_view = View::fit(e.size, r.grow(100.0));
    e.auto_fit = false;
    (e, p)
}
/// 部品の線の範囲 (シートの上)。
fn span(e: &Editor, part: Id) -> Rect {
    e.doc.bounds(e.doc.part(part).unwrap()).unwrap()
}
fn near_rect(a: Rect, b: Rect) {
    assert!(
        a.min.dist(b.min) < 1e-6 && a.max.dist(b.max) < 1e-6,
        "{a:?} {b:?}"
    );
}
fn drag_shift(e: &mut Editor, a: Pt, b: Pt) {
    let v = e.view();
    e.down(v.to_screen(a), Button::Left, Mods::default());
    e.moved(v.to_screen(b), true);
    e.up(v.to_screen(b));
    e.last_down = None;
}
fn knob(e: &Editor, hx: i8, hy: i8) -> Pt {
    let b = e.line_box().expect("枠");
    b.handles()
        .find(|h| (h.0, h.1) == (hx, hy))
        .expect("つまみ")
        .2
}

#[test]
fn 書いた直後は線を選んでいて_そのまま線か枠の内側を引いて動かせる() {
    let (mut e, p) = boxed("100", "60");
    assert_eq!((e.tool, e.lines.len()), (Tool::Lines, 1));
    let r = span(&e, p);
    let undo = e.undo.len();
    let a = pt(r.min.x, r.min.y + 15.0);
    drag(&mut e, a, a + pt(20.0, 10.0));
    let by = pt(20.0, 10.0);
    near_rect(span(&e, p), Rect::new(r.min + by, r.max + by));
    assert_eq!(e.undo.len(), undo + 1);
    e.run(Cmd::Undo, 0);
    near_rect(span(&e, p), r);
    drag(&mut e, r.center(), r.center() + by);
    near_rect(span(&e, p), Rect::new(r.min + by, r.max + by));
    // ドラッグで書いた四角も同じ
    e.pick(Tool::Rect);
    drag(&mut e, pt(700.0, 300.0), pt(800.0, 400.0));
    assert_eq!((e.tool, e.lines.len()), (Tool::Lines, 1));
}

#[test]
fn 四隅のつまみは反対の角を残し_shift_で縦横比を保つ() {
    let (mut e, p) = boxed("100", "60");
    let r = span(&e, p);
    let undo = e.undo.len();
    drag(&mut e, r.max, r.max + pt(50.0, 20.0));
    near_rect(span(&e, p), Rect::new(r.min, r.max + pt(50.0, 20.0)));
    assert_eq!(e.undo.len(), undo + 1);
    e.run(Cmd::Undo, 0);
    near_rect(span(&e, p), r);
    drag(&mut e, r.min, r.min - pt(20.0, 10.0));
    near_rect(span(&e, p), Rect::new(r.min - pt(20.0, 10.0), r.max));
    e.run(Cmd::Undo, 0);
    drag_shift(&mut e, r.max, r.max + pt(100.0, 5.0));
    near_rect(span(&e, p), Rect::new(r.min, r.min + pt(200.0, 120.0)));
}

#[test]
fn 辺のつまみは片方向だけで_1_mm_より小さくも裏返りもしない() {
    let (mut e, p) = boxed("100", "60");
    let r = span(&e, p);
    let right = pt(r.max.x, r.center().y);
    drag(&mut e, right, right + pt(30.0, 30.0));
    near_rect(span(&e, p), Rect::new(r.min, r.max + pt(30.0, 0.0)));
    let right = right + pt(30.0, 0.0);
    drag(&mut e, right, right - pt(500.0, 0.0));
    near_rect(span(&e, p), Rect::new(r.min, pt(r.min.x + 1.0, r.max.y)));
}

#[test]
fn 回した部品と裏返した部品でも_見たとおりに大きさが変わる() {
    let (mut e, p) = boxed("100", "60");
    e.run(Cmd::TurnRight, 0);
    let r = span(&e, p);
    assert!((r.w() - 60.0).abs() < 1e-6, "{r:?}");
    drag(&mut e, r.max, r.max + pt(30.0, 40.0));
    near_rect(span(&e, p), Rect::new(r.min, r.max + pt(30.0, 40.0)));

    let (mut e, p) = boxed("100", "60");
    e.set(Field::Rot, 0, "30");
    e.run(Cmd::FlipX, 0);
    let _ = p;
    let (still, grab) = (knob(&e, -1, -1), knob(&e, 1, 1));
    // 枠の向きに沿って、幅を 50 mm 足す
    let along = (knob(&e, 1, 0) - knob(&e, -1, 0)).unit();
    drag(&mut e, grab, grab + along * 50.0);
    assert!(knob(&e, -1, -1).dist(still) < 1e-6);
    assert!((knob(&e, 1, 0).dist(knob(&e, -1, 0)) - 150.0).abs() < 1e-6);
    assert!((knob(&e, 0, 1).dist(knob(&e, 0, -1)) - 60.0).abs() < 1e-6);
}

#[test]
fn 円を片方向に伸ばすと_その向きだけ大きくなる() {
    let mut e = editor();
    e.go(Step::Shape);
    e.set(Field::ShapeD, 0, "80");
    e.run(Cmd::PutCircle, 0);
    let p = e.parts[0];
    let r = span(&e, p);
    e.sheet_view = View::fit(e.size, r.grow(100.0));
    let right = pt(r.max.x, r.center().y);
    drag(&mut e, right, right + pt(40.0, 0.0));
    let now = span(&e, p);
    assert!((now.w() - 120.0).abs() < 0.01, "{now:?}");
    assert!((now.h() - 80.0).abs() < 0.01, "{now:?}");
}

#[test]
fn 小さい枠は_真ん中を引くと動く() {
    let (mut e, p) = boxed("4", "4");
    let r = span(&e, p);
    drag(&mut e, r.center(), r.center() + pt(30.0, 0.0));
    near_rect(
        span(&e, p),
        Rect::new(r.min + pt(30.0, 0.0), r.max + pt(30.0, 0.0)),
    );
}

#[test]
fn 枠の内側の別の線は_選ぶのが先で_選んだ線はまとめて動く() {
    let (mut e, p) = boxed("100", "60");
    let outer = e.lines[0];
    let r = span(&e, p);
    e.pick(Tool::Rect);
    drag(&mut e, r.min + pt(20.0, 15.0), r.min + pt(70.0, 45.0));
    let inner = e.lines[0];
    let shape = |e: &Editor, l| e.doc.part(p).unwrap().line(l).unwrap().path.clone();
    let (o0, i0) = (shape(&e, outer), shape(&e, inner));
    e.lines = vec![outer];
    let on_inner = r.min + pt(20.0, 25.0);
    drag(&mut e, on_inner, on_inner + pt(5.0, 0.0));
    assert_eq!(e.lines, [inner]);
    assert_eq!(shape(&e, outer), o0);
    assert_ne!(shape(&e, inner), i0);
    e.run(Cmd::Undo, 0);
    // 2 本選んで、片方の線を引くと両方動く。動かさずに離せば、その 1 本だけ
    e.run(Cmd::SelectAll, 0);
    let on_outer = pt(r.min.x, r.min.y + 15.0);
    drag(&mut e, on_outer, on_outer + pt(9.0, 0.0));
    assert_eq!(e.lines.len(), 2);
    assert_ne!(shape(&e, outer), o0);
    assert_ne!(shape(&e, inner), i0);
    click(&mut e, on_outer + pt(9.0, 0.0));
    assert_eq!(e.lines, [outer]);
}

#[test]
fn 矢印キーは_選んだ線を動かし_部品は動かさない() {
    let (mut e, p) = ready();
    e.lines = vec![e.doc.part(p).unwrap().lines[0].id];
    let pos = e.doc.part(p).unwrap().pos;
    let at0 = |e: &Editor| {
        let m = e.doc.to_sheet(e.doc.part(p).unwrap());
        m.apply(e.doc.part(p).unwrap().lines[0].path.v[0].p)
    };
    let from = at0(&e);
    e.nudge(pt(10.0, 0.0));
    assert!(at0(&e).dist(from + pt(10.0, 0.0)) < 1e-6);
    assert_eq!(e.doc.part(p).unwrap().pos, pos);
    e.run(Cmd::Undo, 0);
    assert!(at0(&e).dist(from) < 1e-6);
}

#[test]
fn 手順_4_は線を選ぶ道具で始まり_画像のクリックで部品を選べる() {
    let (mut e, p) = ready();
    assert_eq!(e.tool, Tool::Lines);
    e.parts.clear();
    let c = at(&e, p, 300.0, 300.0);
    click(&mut e, c);
    assert_eq!((e.parts.clone(), e.lines.len()), (vec![p], 0));
    click(&mut e, pt(1400.0, 100.0));
    assert!(e.parts.is_empty());
}

#[test]
fn 大きさを変えている間は_縮尺があれば幅と高さが分かる() {
    let (mut e, p) = boxed("100", "60");
    let r = span(&e, p);
    let v = e.view();
    e.down(v.to_screen(r.max), Button::Left, Mods::default());
    assert_eq!(e.sizing(), None);
    e.moved(v.to_screen(r.max + pt(20.0, 0.0)), false);
    let (w, h) = e.sizing().expect("大きさ");
    assert!(
        (w - 120.0).abs() < 1e-6 && (h - 60.0).abs() < 1e-6,
        "{w} {h}"
    );
    e.up(v.to_screen(r.max + pt(20.0, 0.0)));
    assert_eq!(e.sizing(), None);
    // 縮尺が決まっていない画像の線では出さない
    let mut e = editor();
    let p = open(&mut e, "型紙.png", card());
    draw_on(&mut e, p);
    e.pick(Tool::Lines);
    let grab = knob(&e, 1, 1);
    let v = e.view();
    e.down(v.to_screen(grab), Button::Left, Mods::default());
    e.moved(v.to_screen(grab + pt(40.0, 40.0)), false);
    assert!(e.dragging());
    assert_eq!(e.sizing(), None);
}

/// 画像の部品 (外形の四角と円) と、線だけの部品 (四角)。
fn two_kinds() -> (Editor, Id, Id) {
    let (mut e, p) = ready();
    let f = frame(&mut e);
    e.pick(Tool::Sweep);
    (e, p, f)
}

#[test]
fn 囲んで消すは_掛かる線だけを消し_画像は残る() {
    let (mut e, p, f) = two_kinds();
    let before = json(&e);
    let undo = e.undo.len();
    // 線に触れない内側、ただのクリック
    let (a, b) = (at(&e, p, 250.0, 250.0), at(&e, p, 300.0, 300.0));
    drag(&mut e, a, b);
    let c = at(&e, p, 80.0, 250.0);
    click(&mut e, c);
    assert_eq!((json(&e), e.undo.len()), (before.clone(), undo));
    let (a, b) = (at(&e, p, 40.0, 250.0), at(&e, p, 120.0, 300.0));
    drag(&mut e, a, b);
    assert_eq!((lines(&e, p), lines(&e, f)), (1, 1));
    assert_eq!(e.message, "線を 1 本消しました。");
    assert_eq!((e.tool, e.undo.len()), (Tool::Sweep, undo + 1));
    e.run(Cmd::Undo, 0);
    assert_eq!(json(&e), before);
}

#[test]
fn 囲んで消すは_全部の部品から消し_線だけの部品は部品ごと消える() {
    let (mut e, p, f) = two_kinds();
    let before = json(&e);
    let v = e.view();
    e.down(v.to_screen(pt(-50.0, -50.0)), Button::Left, Mods::default());
    e.moved(v.to_screen(pt(3000.0, 3000.0)), false);
    assert_eq!(e.swept().len(), 3);
    e.up(v.to_screen(pt(3000.0, 3000.0)));
    assert_eq!(lines(&e, p), 0);
    assert!(e.doc.part(f).is_none());
    assert!(e.doc.picture(e.doc.part(p).unwrap()).is_some());
    assert_eq!(e.message, "線を 3 本消しました。");
    e.run(Cmd::Undo, 0);
    assert_eq!(json(&e), before);
}

#[test]
fn カット線をすべて消すは_選んでいる部品か_全部の部品の線を消す() {
    let (mut e, p, f) = two_kinds();
    e.pick(Tool::Lines);
    // 使わない線も消える
    e.select(p, false);
    e.lines = vec![e.doc.part(p).unwrap().lines[0].id];
    e.run(Cmd::LineOff, 0);
    e.run(Cmd::LinesClear, 0);
    assert_eq!((lines(&e, p), lines(&e, f)), (0, 1));
    assert!(e.message.contains("「元に戻す」"), "{}", e.message);
    e.run(Cmd::Undo, 0);
    assert_eq!(lines(&e, p), 2);
    e.parts.clear();
    e.run(Cmd::LinesClear, 0);
    assert_eq!(lines(&e, p), 0);
    assert!(e.doc.part(p).is_some() && e.doc.part(f).is_none());
    let undo = e.undo.len();
    e.run(Cmd::LinesClear, 0);
    assert_eq!(e.message, "消す線がありません。");
    assert_eq!(e.undo.len(), undo);
}

// ---- PDF の線の取り込み ----

/// `body` を中身にした 1 ページの PDF。
fn pdf_of(body: &str) -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 300] /Contents 4 0 R >>".into(),
        format!(
            "<< /Length {} >>\nstream\n{body}\nendstream",
            body.len() + 1
        ),
    ];
    let mut out = String::from("%PDF-1.7\n");
    let mut at = vec![];
    for (i, o) in objects.iter().enumerate() {
        at.push(out.len());
        out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
    }
    let x = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    at.iter()
        .for_each(|a| out += &format!("{a:010} 00000 n \n"));
    out += &format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n",
        objects.len() + 1
    );
    out.into_bytes()
}
/// 二重の四角、開いた線、離れた所の破線の四角。
const DOUBLE: &str =
    "50 50 200 150 re S 80 80 50 50 re S 20 20 m 390 20 l S [4 4] 0 d 300 100 80 60 re S";

fn take_lines(e: &mut Editor, body: &str) -> usize {
    e.import_bytes("図面.pdf", pdf_of(body)).unwrap();
    e.run(Cmd::PdfLines, 0);
    assert_eq!(e.dialog, Dialog::None, "{}", e.message);
    e.part().expect("部品").lines.len()
}

#[test]
fn pdf_の線は_既定ではいちばん外の閉じた実線だけを取り込む() {
    let mut e = editor();
    assert_eq!(take_lines(&mut e, DOUBLE), 1);
    assert_eq!(
        e.message,
        "中の線など 3 本は取り込みませんでした。要るときは「中の線も取り込む」を付けて開き直してください。"
    );
    assert!(e.part().unwrap().lines[0].on);
    e.run(Cmd::PdfInner, 0);
    assert_eq!(take_lines(&mut e, DOUBLE), 4);
    // 起動の間は覚えている
    assert_eq!(take_lines(&mut e, DOUBLE), 4);
    e.run(Cmd::PdfInner, 0);
    assert_eq!(take_lines(&mut e, DOUBLE), 1);
}

#[test]
fn 閉じた線のない_pdf_は_全部取り込んで知らせる() {
    let mut e = editor();
    assert_eq!(
        take_lines(&mut e, "20 20 m 390 20 l S 20 80 m 390 80 l S"),
        2
    );
    assert_eq!(
        e.message,
        "閉じた外形がないので、線を全部（2 本）取り込みました。"
    );
}

#[test]
fn 線のない画像も_そのまま_pdf_に保存できる() {
    use katagami_core::print::{Facing, Paper, Shown};
    let dir = folder("線なし");
    let mut e = editor();
    open(&mut e, "型紙.png", card());
    e.go(Step::Arrange);
    e.set(Field::Width, 0, "300");
    e.go(Step::Output);
    // DXF は今まで通り、カット線が要る
    assert!(crate::state::state(&mut e).hint.contains("カット線を作る"));
    e.run(Cmd::OutPdf, 0);
    let p = &e.doc.print;
    assert_eq!(
        (p.kind, p.facing, p.picture),
        (Paper::A3, Facing::Landscape, Shown::Original)
    );
    assert!(!e.print_view().blocked(), "{:?}", e.print_view().issues);
    let s = crate::state::state(&mut e);
    assert!(!s.hint.contains("カット線を作る"), "{}", s.hint);
    assert_eq!((s.print_kind, s.print_facing), (2, 0));
    assert_eq!(s.print_summary.as_str(), "1 枚: A3 横 1 枚");
    let file = dir.join("型紙.pdf");
    e.save_pdf(&file).unwrap();
    let page = &katagami_core::pdf::pages(&std::fs::read(&file).unwrap()).unwrap()[0];
    assert!((page.w_mm - 420.0).abs() < 0.01 && !page.images.is_empty());
}

#[test]
fn 刷る物の_3_つの選択は_まとめて変わり_今の設定を示す() {
    use katagami_core::print::Shown;
    let mut e = printed();
    let now = |e: &mut Editor| {
        let p = &e.doc.print;
        let v = (p.picture, p.outline, p.cut, p.label);
        (v, crate::state::state(e).print_preset)
    };
    assert_eq!(now(&mut e), ((Shown::Original, false, true, true), 0));
    e.run(Cmd::PrintPreset, 1);
    assert_eq!(now(&mut e), ((Shown::Original, false, false, true), 1));
    e.run(Cmd::PrintPreset, 2);
    assert_eq!(now(&mut e), ((Shown::None, false, true, true), 2));
    e.run(Cmd::PrintOutline, 0);
    assert_eq!(now(&mut e), ((Shown::None, true, true, true), -1));
    e.run(Cmd::PrintPreset, 0);
    assert_eq!(now(&mut e), ((Shown::Original, false, true, true), 0));
    e.run(Cmd::Undo, 0);
    assert_eq!(now(&mut e), ((Shown::None, true, true, true), -1));
}

#[test]
fn 向きの設定は_並びと足す紙と_a4_a3_のボタンに効く() {
    use katagami_core::print::{Facing, Sheet};
    let mut e = printed();
    for (n, facing, wide) in [
        (0, Facing::Landscape, Some(true)),
        (1, Facing::Portrait, Some(false)),
        (2, Facing::Auto, None),
    ] {
        e.run(Cmd::PrintFacing, n);
        assert_eq!(e.doc.print.facing, facing);
        assert_eq!(crate::state::state(&mut e).print_facing, n);
        if let Some(wide) = wide {
            e.sync_print();
            let all = &e.doc.print.sheets;
            assert!(all.iter().all(|s| (s.paper.0 > s.paper.1) == wide));
        }
        // 自動なら、手で置く紙は横
        let wide = wide.unwrap_or(true);
        let turn = |p: (f64, f64)| if wide { (p.1, p.0) } else { p };
        e.sheet = Some(0);
        for (cmd, size) in [
            (Cmd::SheetA4, (210.0, 297.0)),
            (Cmd::SheetA3, (297.0, 420.0)),
        ] {
            e.run(cmd, 0);
            assert_eq!(e.doc.print.sheets[0].paper, turn(size));
        }
        for (kind, size) in [(1, (210.0, 297.0)), (2, (297.0, 420.0))] {
            e.run(Cmd::PrintKind, kind);
            // 向きの違う紙しかなくても、足す紙は設定の向き
            let (w, h) = turn(size);
            e.doc.print.sheets = vec![Sheet {
                at: pt(0.0, 0.0),
                paper: (h, w),
            }];
            e.doc.print.moved = true;
            e.run(Cmd::SheetAdd, 0);
            assert_eq!(e.doc.print.sheets[1].paper, turn(size), "{}", e.message);
            e.doc.print.moved = false;
        }
    }
}

#[test]
fn 紙の向きも_pdf_の初期値に覚える() {
    use katagami_core::print::{Facing, Paper};
    let mut e = printed();
    e.run(Cmd::PrintKind, 2);
    e.run(Cmd::PrintFacing, 1);
    e.run(Cmd::KeepPdf, 0);
    let new = restart(&e, "向きの初期値");
    assert_eq!(
        (new.doc.print.kind, new.doc.print.facing),
        (Paper::A3, Facing::Portrait)
    );
}

#[test]
fn 印刷する中身は_pdf_と同じで_止まる問題があれば作らない() {
    let mut e = printed();
    let job = e.print_job().unwrap();
    assert_eq!(job.papers.len(), e.doc.print.sheets.len());
    let pages = katagami_core::pdf::pages(&job.bytes).unwrap();
    for (page, paper) in pages.iter().zip(&job.papers) {
        assert!((page.w_mm - paper.0).abs() < 0.01 && (page.h_mm - paper.1).abs() < 0.01);
    }
    e.printed(&job);
    assert!(e.message.contains("プリンタに送りました"), "{}", e.message);
    e.doc.parts.clear();
    assert!(e.print_job().is_err());
}

#[test]
fn 画像だけを刷るとき_線だけの部品が抜けることを知らせる() {
    let (mut e, _) = ready();
    e.parts.clear();
    e.run(Cmd::PutRect, 0);
    e.go(Step::Output);
    e.run(Cmd::OutPdf, 0);
    e.run(Cmd::PrintTarget, 1);
    let told = |e: &mut Editor| {
        let v = e.print_view();
        v.issues
            .iter()
            .any(|i| i.text.contains("画像のない部品 1 個"))
    };
    assert!(!told(&mut e));
    e.run(Cmd::PrintPreset, 1);
    assert!(told(&mut e));
    assert!(!e.print_view().blocked());
}

fn part_name(e: &Editor, p: Id) -> String {
    e.doc.part(p).unwrap().name.clone()
}
fn label_text(e: &Editor, p: Id) -> Option<String> {
    let l = e.doc.part(p).unwrap().label.as_ref();
    l.map(|l| l.text.clone())
}
fn labelled(e: &Editor) -> Vec<bool> {
    e.doc.parts.iter().map(|p| p.label.is_some()).collect()
}
/// 枠を 3 つ置いた、名札の無い状態
fn three() -> (Editor, Vec<Id>) {
    let mut e = editor();
    e.go(Step::Shape);
    for _ in 0..3 {
        e.run(Cmd::PutRect, 0);
    }
    let ids = e.doc.parts.iter().map(|p| p.id).collect();
    (e, ids)
}

#[test]
fn 名前を変えると_名札の文字は_空か前の名前と同じなら付いていく() {
    let (mut e, ids) = three();
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    for p in [a, b, c] {
        e.run(Cmd::Label, p as i32);
    }
    e.select(b, false);
    e.set(Field::LabelText, 0, "別の文字");
    e.select(c, false);
    e.set(Field::LabelText, 0, "");
    // 選んでいない部品も、番号を指して変えられる
    for p in [a, b, c] {
        let undo = e.undo.len();
        e.set(Field::Name, p as i32, "  仕切り  ");
        assert_eq!(e.undo.len(), undo + 1);
        assert_eq!(part_name(&e, p), "仕切り");
    }
    assert_eq!(label_text(&e, a).unwrap(), "仕切り");
    assert_eq!(label_text(&e, b).unwrap(), "別の文字");
    assert_eq!(label_text(&e, c).unwrap(), "");
    let old = part_name(&e, a);
    e.set(Field::Name, a as i32, "扉");
    e.run(Cmd::Undo, 0);
    assert_eq!(
        (part_name(&e, a), label_text(&e, a).unwrap()),
        (old.clone(), old)
    );
}

#[test]
fn 名前を空にしたり_同じ名前にしたら_何も変えない() {
    let (mut e, ids) = three();
    let (name, undo) = (part_name(&e, ids[0]), e.undo.len());
    for text in ["", "   ", "　", &name.clone()] {
        e.set(Field::Name, ids[0] as i32, text);
        assert!(!e.alert, "{}", e.message);
    }
    assert_eq!((part_name(&e, ids[0]), e.undo.len()), (name, undo));
}

#[test]
fn 名札のチェックは_選んでいる部品ならまとめて_ほかはその部品だけ() {
    let (mut e, ids) = three();
    e.select(ids[0], false);
    e.select(ids[1], true);
    let chosen = e.parts.clone();
    // 選んでいない部品を押しても、選択は変わらない
    e.run(Cmd::Label, ids[2] as i32);
    assert_eq!(
        (labelled(&e), e.parts.clone()),
        (vec![false, false, true], chosen.clone())
    );
    let undo = e.undo.len();
    e.run(Cmd::Label, ids[1] as i32);
    assert_eq!((labelled(&e), e.undo.len()), (vec![true; 3], undo + 1));
    // 混ざっていても、押した部品に合わせて同じ値にする
    e.run(Cmd::Label, ids[2] as i32);
    e.doc.part_mut(ids[0]).unwrap().label = None;
    e.run(Cmd::Label, ids[1] as i32);
    assert_eq!(labelled(&e), [false, false, false]);
    e.run(Cmd::Undo, 0);
    assert_eq!(labelled(&e), [false, true, false]);
    let rows = crate::state::lists(&mut e).parts;
    assert_eq!(
        rows.iter().map(|r| r.label).collect::<Vec<_>>(),
        [false, true, false]
    );
}

#[test]
fn 全部付けると全部外すは_元に戻すのが_1_回() {
    let (mut e, ids) = three();
    e.run(Cmd::Label, ids[1] as i32);
    e.doc.part_mut(ids[1]).unwrap().label.as_mut().unwrap().text = "残す".into();
    let undo = e.undo.len();
    e.run(Cmd::LabelAll, 0);
    assert_eq!((labelled(&e), e.undo.len()), (vec![true; 3], undo + 1));
    assert_eq!(label_text(&e, ids[1]).unwrap(), "残す");
    // 変わらなければ、元に戻す回数を増やさない
    e.run(Cmd::LabelAll, 0);
    assert_eq!(e.undo.len(), undo + 1);
    e.run(Cmd::LabelNone, 0);
    assert_eq!((labelled(&e), e.undo.len()), (vec![false; 3], undo + 2));
    e.run(Cmd::Undo, 0);
    assert_eq!(labelled(&e), [true; 3]);
}

#[test]
fn 出力の画面でも_名札と名前は変えられる() {
    let (mut e, p) = ready();
    e.go(Step::Output);
    e.run(Cmd::Label, p as i32);
    assert!(!e.alert && label_text(&e, p).is_some(), "{}", e.message);
    e.set(Field::Name, p as i32, "側板");
    assert_eq!(label_text(&e, p).unwrap(), "側板");
    e.run(Cmd::LabelNone, 0);
    assert!(label_text(&e, p).is_none());
    e.run(Cmd::LabelAll, 0);
    assert!(label_text(&e, p).is_some());
    let doc = json(&e);
    e.run(Cmd::Delete, 0);
    assert!(
        e.alert && json(&e) == doc,
        "形を変える操作は、今まで通り効かない"
    );
}

#[test]
fn 認識の画面と小窓の間は_名札も名前も変えない() {
    let (mut e, p) = recognizing();
    let doc = json(&e);
    for cmd in [Cmd::Label, Cmd::LabelAll, Cmd::LabelNone] {
        e.run(cmd, p as i32);
        assert!(e.alert && e.message == BUSY, "{cmd:?}");
        e.say("");
    }
    e.set(Field::Name, p as i32, "別の名前");
    assert_eq!(json(&e), doc);
    let (mut e, p) = ready();
    e.run(Cmd::SettingsOpen, 0);
    let doc = json(&e);
    for cmd in [Cmd::Label, Cmd::LabelAll] {
        e.run(cmd, p as i32);
    }
    assert_eq!(json(&e), doc);
}

// ---- 文字 ----

/// 欄に文字を入れて、「文字を置く」。
fn place_text(e: &mut Editor, body: &str) -> Id {
    e.set(Field::TextBody, 0, body);
    e.run(Cmd::TextPut, 0);
    assert!(!e.alert, "{}", e.message);
    e.parts[0]
}
fn part_of(e: &Editor, id: Id) -> Part {
    e.doc.part(id).unwrap().clone()
}
/// シートの上の、部品の中心。
fn text_center(e: &Editor, id: Id) -> Pt {
    e.doc.bounds(e.doc.part(id).unwrap()).unwrap().center()
}
fn same_place(a: Pt, b: Pt) {
    assert!(a.dist(b) < 0.01, "{a:?} {b:?}");
}
/// 100 mm の四角の型紙と、その上に置いた文字 (カット線)。
fn lettered(body: &str) -> (Editor, Id, Id) {
    let (mut e, p) = ready();
    e.select(p, false);
    let t = place_text(&mut e, body);
    (e, p, t)
}

#[test]
fn 選んだ部品の外形の中心に文字を置き_部品に載せる() {
    let (mut e, p) = ready();
    let outline = {
        let d = &e.doc;
        let part = d.part(p).unwrap();
        let b = d.outline_box(part).unwrap();
        d.to_sheet(part).apply(b.center())
    };
    let t = place_text(&mut e, "口");
    let text = part_of(&e, t).text.unwrap();
    assert_eq!((text.body.as_str(), text.height), ("口", 20.0));
    assert_eq!((text.kind, text.host), (TextKind::Cut, Some(p)));
    same_place(text_center(&e, t), outline);
    // 高さ 20 mm の字。外側と穴の 2 本が、カット線になる
    let (w, h) = e.doc.size(e.doc.part(t).unwrap()).unwrap();
    assert!(w > 10.0 && w < 20.0 && h > 10.0 && h <= 20.0, "{w} {h}");
    let lines = part_of(&e, t).lines;
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|l| l.on && l.path.closed));
    assert_eq!(lines.iter().filter(|l| l.kind == LineKind::Hole).count(), 1);
    assert_eq!(part_of(&e, t).finish, Finish::default());
    assert!(part_of(&e, t).label.is_none());
    e.run(Cmd::Undo, 0);
    assert!(e.doc.part(t).is_none());
}

#[test]
fn 何も選ばなければ_見えている画面の中心に置く() {
    let mut e = editor();
    e.go(Step::Arrange);
    let t = place_text(&mut e, "型");
    let v = e.view();
    same_place(text_center(&e, t), v.to_sheet(pt(600.0, 400.0)));
    let text = part_of(&e, t).text.unwrap();
    assert_eq!((text.kind, text.host), (TextKind::Print, None));
    assert!(part_of(&e, t).lines.iter().all(|l| !l.on));
}

#[test]
fn 使えない文字は置かず_理由を出す() {
    let mut e = editor();
    e.go(Step::Arrange);
    for (body, height, why) in [
        ("", "20", "文字を入れて"),
        ("　", "20", "文字を入れて"),
        ("a😀", "20", "フォントに無い"),
        ("あ", "0", "1〜2000"),
        ("あ", "3000", "1〜2000"),
    ] {
        e.put(Field::TextBody, body);
        e.put(Field::TextHeight, height);
        e.run(Cmd::TextPut, 0);
        assert!(e.alert && e.message.contains(why), "{body} {}", e.message);
    }
    assert!(e.doc.parts.is_empty() && !e.can_undo());
}

#[test]
fn 部品を動かし_回し_反転すると_文字も一緒に動く() {
    let (mut e, p, t) = lettered("文");
    e.go(Step::Arrange);
    e.select(t, false);
    // 部品の中心からずらして置く
    e.nudge(pt(30.0, -20.0));
    let offset = |e: &Editor| e.doc.part(t).unwrap().pos - e.doc.part(p).unwrap().pos;
    let off = offset(&e);
    let host = e.doc.part(p).unwrap().pos;
    same_place(off, e.doc.part(t).unwrap().pos - host);

    // ドラッグ。文字の外の、部品の上をつかむ
    let from = at(&e, p, 100.0, 450.0);
    drag(&mut e, from, from + pt(120.0, 40.0));
    assert_eq!(e.parts, vec![p]);
    same_place(e.doc.part(p).unwrap().pos, host + pt(120.0, 40.0));
    same_place(offset(&e), off);
    e.run(Cmd::Undo, 0);
    same_place(e.doc.part(p).unwrap().pos, host);
    same_place(offset(&e), off);
    e.run(Cmd::Redo, 0);

    e.select(p, false);
    e.nudge(pt(1.0, 0.0));
    e.nudge(pt(1.0, 0.0));
    same_place(offset(&e), off);

    // 右へ 90 度。位置は部品の中心のまわりを回り、文字も回る
    e.run(Cmd::TurnRight, 0);
    same_place(offset(&e), pt(-off.y, off.x));
    assert_eq!(e.doc.part(t).unwrap().rot, 90.0);
    e.run(Cmd::TurnLeft, 0);
    same_place(offset(&e), off);

    // 反転は位置だけを映し、文字は裏返さない
    e.run(Cmd::FlipX, 0);
    same_place(offset(&e), pt(-off.x, off.y));
    let text = part_of(&e, t);
    assert!(!text.flip_x && !text.flip_y && text.rot == 0.0);
    e.run(Cmd::FlipY, 0);
    same_place(offset(&e), pt(-off.x, -off.y));

    // そろえるときも同じ
    let before = offset(&e);
    e.run(Cmd::AlignLeft, 0);
    same_place(offset(&e), before);
}

#[test]
fn 文字だけを動かしても_部品は動かない() {
    let (mut e, p, t) = lettered("文");
    let host = e.doc.part(p).unwrap().pos;
    let was = text_center(&e, t);
    // カット線の画面の、初めの道具のまま引く
    assert_eq!(e.tool, Tool::Lines);
    drag(&mut e, was, was + pt(25.0, 10.0));
    same_place(text_center(&e, t), was + pt(25.0, 10.0));
    same_place(e.doc.part(p).unwrap().pos, host);
    assert!(part_of(&e, t).text.is_some());
    e.nudge(pt(1.0, 0.0));
    same_place(text_center(&e, t), was + pt(26.0, 10.0));
    same_place(e.doc.part(p).unwrap().pos, host);
}

#[test]
fn 部品と文字を両方選んで動かしても_二重に動かない() {
    let (mut e, p, t) = lettered("文");
    e.go(Step::Arrange);
    let (a, b) = (e.doc.part(p).unwrap().pos, e.doc.part(t).unwrap().pos);
    e.run(Cmd::SelectAll, 0);
    let from = at(&e, p, 100.0, 450.0);
    drag(&mut e, from, from + pt(50.0, 30.0));
    same_place(e.doc.part(p).unwrap().pos, a + pt(50.0, 30.0));
    same_place(e.doc.part(t).unwrap().pos, b + pt(50.0, 30.0));
    e.nudge(pt(5.0, 0.0));
    same_place(e.doc.part(t).unwrap().pos, b + pt(55.0, 30.0));
}

#[test]
fn 部品を消すと文字も消え_複製とコピーでは一緒に写る() {
    let (mut e, p, t) = lettered("文");
    e.go(Step::Arrange);
    e.select(t, false);
    e.nudge(pt(15.0, 0.0));
    let off = e.doc.part(t).unwrap().pos - e.doc.part(p).unwrap().pos;
    let texts = |e: &Editor| {
        let list = e.doc.parts.iter().filter(|p| p.text.is_some());
        list.map(|p| (p.id, p.text.as_ref().unwrap().host, p.pos))
            .collect::<Vec<_>>()
    };
    let follows = |e: &Editor, host: Id| {
        let t = texts(e).into_iter().find(|t| t.1 == Some(host)).unwrap();
        same_place(t.2 - e.doc.part(host).unwrap().pos, off);
    };

    e.select(p, false);
    e.run(Cmd::Duplicate, 0);
    let copy = e.parts[0];
    assert_eq!((e.parts.len(), texts(&e).len()), (1, 2));
    follows(&e, copy);
    follows(&e, p);

    // 両方を選んで複製しても、文字は 1 つだけ増える
    e.parts = vec![p, t];
    e.run(Cmd::Duplicate, 0);
    assert_eq!(texts(&e).len(), 3);
    e.run(Cmd::Undo, 0);

    e.select(p, false);
    e.copy().unwrap();
    assert!(e.message.starts_with("部品をコピー"), "{}", e.message);
    e.paste_parts().unwrap();
    let pasted = e.parts[0];
    assert_eq!(texts(&e).len(), 3);
    follows(&e, pasted);

    e.select(p, false);
    e.run(Cmd::FlipCopy, 0);
    let mirrored = e.parts[0];
    let m = texts(&e)
        .into_iter()
        .find(|t| t.1 == Some(mirrored))
        .unwrap();
    same_place(m.2 - e.doc.part(mirrored).unwrap().pos, pt(-off.x, off.y));

    let n = texts(&e).len();
    e.select(p, false);
    e.run(Cmd::Delete, 0);
    assert!(e.doc.part(t).is_none());
    assert_eq!(texts(&e).len(), n - 1);
    e.run(Cmd::Undo, 0);
    assert!(e.doc.part(t).is_some());

    // 画像ごと消しても、載せた文字は残らない
    let source = e.doc.part(p).unwrap().source;
    e.run(Cmd::DeleteSource, source as i32);
    assert!(texts(&e).is_empty());
    assert!(e.doc.sources.is_empty());
}

#[test]
fn 文字の部品だけのコピーは_部品に載せない() {
    let (mut e, _, t) = lettered("文");
    e.go(Step::Arrange);
    e.select(t, false);
    e.run(Cmd::Duplicate, 0);
    assert_eq!(part_of(&e, e.parts[0]).text.unwrap().host, None);
    e.select(t, false);
    e.run(Cmd::Delete, 0);
    assert!(e.doc.part(t).is_none());
    assert_eq!(e.doc.parts.len(), 2);
}

#[test]
fn 置いた文字は欄で直せ_1_回で元に戻る() {
    let (mut e, _, t) = lettered("口");
    let center = text_center(&e, t);
    e.set(Field::TextBody, 0, "回転");
    assert_eq!(part_of(&e, t).text.unwrap().body, "回転");
    assert_eq!(part_of(&e, t).name, "回転");
    same_place(text_center(&e, t), center);
    e.run(Cmd::Undo, 0);
    assert_eq!(part_of(&e, t).text.unwrap().body, "口");
    e.run(Cmd::Redo, 0);

    let h = |e: &Editor| e.doc.size(e.doc.part(t).unwrap()).unwrap().1;
    let was = h(&e);
    e.set(Field::TextHeight, 0, "40");
    assert_eq!(part_of(&e, t).text.unwrap().height, 40.0);
    assert!((h(&e) / was - 2.0).abs() < 0.02);
    same_place(text_center(&e, t), center);
    e.run(Cmd::Undo, 0);
    assert_eq!(part_of(&e, t).text.unwrap().height, 20.0);

    // 印刷の画面でも、同じ欄で直せる
    e.go(Step::Arrange);
    e.select(t, false);
    e.set(Field::TextBody, 0, "");
    assert!(e.alert && part_of(&e, t).text.unwrap().body == "回転");
    let n = e.doc.parts.len();
    e.set(Field::Name, 0, "札");
    e.set(Field::TextBody, 0, "扉");
    assert_eq!((part_of(&e, t).name.as_str(), e.doc.parts.len()), ("札", n));

    // 「別の文字」で欄を空にして、次を置ける
    e.run(Cmd::TextNext, 0);
    assert_eq!(e.form(Field::TextBody), "");
    assert!(e.part().is_none_or(|p| p.text.is_none()));
    assert_ne!(place_text(&mut e, "窓"), t);
    assert_eq!(e.doc.parts.len(), n + 1);
}

#[test]
fn 寸法の欄と角のつまみは_文字の高さを変える() {
    let (mut e, _, t) = lettered("国");
    e.go(Step::Arrange);
    e.select(t, false);
    let size = |e: &Editor| e.doc.frame_size(e.doc.part(t).unwrap()).unwrap();
    let height = |e: &Editor| part_of(e, t).text.unwrap().height;
    let (w, h) = size(&e);
    e.set(Field::Width, 0, &input::show(w * 2.0));
    assert!((height(&e) - 40.0).abs() < 0.1, "{}", height(&e));
    assert!((size(&e).1 / h - 2.0).abs() < 0.02);
    assert!(part_of(&e, t).own.is_none());
    e.run(Cmd::Undo, 0);

    // 右下の角を引く。左上は動かず、縦横の比は保つ
    let b = e.doc.bounds(e.doc.part(t).unwrap()).unwrap();
    let to = pt(b.min.x + b.w() * 3.0, b.min.y + b.h() * 3.0);
    drag(&mut e, b.max, to);
    assert!((height(&e) - 60.0).abs() < 1.0, "{}", height(&e));
    let after = e.doc.bounds(e.doc.part(t).unwrap()).unwrap();
    assert!(after.min.dist(b.min) < 0.2, "{:?} {:?}", after.min, b.min);
    assert!((after.w() / after.h() - b.w() / b.h()).abs() < 0.01);
    e.run(Cmd::Undo, 0);
    assert_eq!(height(&e), 20.0);

    // カット線の画面でも、つまみと回転が使える
    e.go(Step::Shape);
    e.select(t, false);
    let b = e.doc.bounds(e.doc.part(t).unwrap()).unwrap();
    drag(
        &mut e,
        b.max,
        pt(b.min.x + b.w() * 2.0, b.min.y + b.h() * 2.0),
    );
    assert!((height(&e) - 40.0).abs() < 1.0, "{}", height(&e));
    assert!(e.handle().is_some() && part_of(&e, t).text.is_some());
}

#[test]
fn 文字の線を_1_本直すと_ふつうの部品になる() {
    let (mut e, p, t) = lettered("口");
    // 点の道具で線を選び、使わない線にする
    e.pick(Tool::Points);
    let first = part_of(&e, t).lines[0].path.v[0].p;
    let q = at(&e, t, first.x, first.y);
    click(&mut e, q);
    assert_eq!(e.lines.len(), 1);
    e.run(Cmd::LineOff, 0);
    assert!(part_of(&e, t).text.is_none());
    e.run(Cmd::Undo, 0);
    assert!(part_of(&e, t).text.is_some());

    e.pick(Tool::Sweep);
    let b = e.doc.bounds(e.doc.part(t).unwrap()).unwrap();
    drag(
        &mut e,
        b.min - pt(1.0, 1.0),
        pt(b.min.x + 4.0, b.center().y),
    );
    assert!(e.doc.part(p).is_some());
    assert!(e.doc.part(t).is_none_or(|p| p.text.is_none()));
    e.run(Cmd::Undo, 0);

    // 穴の切り替えは、文字には効かない
    e.select(t, false);
    e.run(Cmd::Holes, 0);
    assert!(part_of(&e, t).text.is_some() && part_of(&e, t).lines.iter().all(|l| l.on));
}

#[test]
fn 名札の全部付けると_全体の縮尺は_文字を変えない() {
    let (mut e, _, t) = lettered("文");
    e.run(Cmd::LabelAll, 0);
    assert!(part_of(&e, t).label.is_none());
    e.go(Step::Arrange);
    e.select(t, false);
    let was = e.doc.frame_size(e.doc.part(t).unwrap());
    e.run(Cmd::FollowGlobal, 0);
    e.run(Cmd::SelectAll, 0);
    e.doc.scale_all(2.0);
    assert_eq!(e.doc.frame_size(e.doc.part(t).unwrap()), was);
}

#[test]
fn 文字は保存して開き直せ_元に戻せる() {
    let dir = folder("文字の保存");
    let (mut e, p, t) = lettered("型紙");
    let file = dir.join("作業.kata");
    e.save_to(&file).unwrap();
    let mut back = editor();
    back.open_work(&file, false).unwrap();
    assert_eq!(part_of(&back, t).text, part_of(&e, t).text);
    assert_eq!(part_of(&back, t).text.unwrap().host, Some(p));
    assert_eq!(part_of(&back, t).lines, part_of(&e, t).lines);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn 寸法を決める案内は_次にすることの順に進む() {
    let mut e = editor();
    let p = open(&mut e, "型紙.png", card());
    assert_eq!(e.measure_stage(), 0, "取り込みの手順では出さない");
    e.go(Step::Arrange);
    assert_eq!(e.measure_stage(), 0);
    e.pick(Tool::Measure);
    assert_eq!(e.measure_stage(), 1, "2 点を選ぶ");
    let (a, b) = (at(&e, p, 80.0, 90.0), at(&e, p, 480.0, 90.0));
    click(&mut e, a);
    assert_eq!(e.measure_stage(), 1);
    click(&mut e, b);
    assert_eq!(e.measure_stage(), 2, "実寸を入れる");
    e.set(Field::Measure, 0, "100");
    assert_eq!(e.measure_stage(), 3, "ボタンを押す");
    // 点を直しても、入れた値はそのまま使える
    let c = at(&e, p, 470.0, 90.0);
    drag(&mut e, b, c);
    assert_eq!(e.measure_stage(), 3);
    e.run(Cmd::MeasureAll, 0);
    assert!(!e.alert, "{}", e.message);
    assert_eq!(e.measure_stage(), 4, "次の手順へ");
    // 測り直すときは、前の値を残さない
    let a = at(&e, p, 80.0, 90.0);
    click(&mut e, a);
    assert_eq!(e.measure_stage(), 1);
    let b = at(&e, p, 480.0, 90.0);
    click(&mut e, b);
    assert_eq!(e.measure_stage(), 2);
    assert_eq!(
        e.form(Field::Measure),
        "",
        "前の実寸が残ると、そのまま押し間違える"
    );
}

#[test]
fn 寸法を決める案内は_道具や手順を変えると消え_戻すとやり直せる() {
    let mut e = editor();
    let p = open(&mut e, "型紙.png", card());
    e.go(Step::Arrange);
    e.pick(Tool::Measure);
    let a = at(&e, p, 80.0, 90.0);
    click(&mut e, a);
    let b = at(&e, p, 480.0, 90.0);
    click(&mut e, b);
    // 読めない値では、ボタンへ進まない
    e.set(Field::Measure, 0, "あ");
    assert_eq!(e.measure_stage(), 2);
    e.set(Field::Measure, 0, "100");
    e.run(Cmd::MeasureSource, 0);
    assert_eq!(e.measure_stage(), 4);
    // 前の 2 点が出ている画像で、値を入れ直すと、ボタンへ
    e.set(Field::Measure, 0, "120");
    assert_eq!(e.measure_stage(), 3);
    e.pick(Tool::Select);
    assert_eq!(e.measure_stage(), 0);
    e.pick(Tool::Measure);
    assert_eq!(e.measure_stage(), 4, "決めた 2 点が出る");
    e.run(Cmd::Undo, 0);
    assert_ne!(e.measure_stage(), 4, "元に戻したら、決まったとは出さない");
    e.go(Step::Shape);
    assert_eq!(e.measure_stage(), 0);
}

/// 300 × 200 mm の板。左上が (100, 100)。
fn board() -> (Editor, Id) {
    let mut e = editor();
    e.go(Step::Shape);
    e.pick(Tool::Rect);
    drag(&mut e, pt(100.0, 100.0), pt(400.0, 300.0));
    let id = e.parts[0];
    (e, id)
}
/// 選んでいる 1 本の線 (シートの座標)。
fn picked(e: &Editor) -> Path {
    let p = e.part().unwrap();
    assert_eq!(e.lines.len(), 1, "{}", e.message);
    let l = p.line(e.lines[0]).unwrap();
    assert_eq!(l.kind, LineKind::Slit);
    assert!(l.on && !l.path.closed);
    l.path.transform(&e.doc.to_sheet(p), 1e-3)
}

#[test]
fn 直線は_2_回のクリックでもドラッグでも書けて_板の切り込みになる() {
    let (mut e, id) = board();
    e.pick(Tool::Line);
    click(&mut e, pt(200.0, 200.0));
    assert_eq!(e.draft.len(), 1);
    click(&mut e, pt(260.0, 200.0));
    assert_eq!(e.parts, [id]);
    let l = picked(&e);
    same_place(l.v[0].p, pt(200.0, 200.0));
    same_place(l.v[1].p, pt(260.0, 200.0));
    e.pick(Tool::Line);
    drag(&mut e, pt(200.0, 240.0), pt(260.0, 250.0));
    same_place(picked(&e).v[1].p, pt(260.0, 250.0));
    assert_eq!(e.doc.parts.len(), 1);
    e.run(Cmd::Undo, 0);
    e.run(Cmd::Undo, 0);
    assert_eq!(e.doc.part(id).unwrap().lines.len(), 1);
}

#[test]
fn 切り込みの端は縁に吸い付き_外から書き始めても板に入る() {
    let (mut e, id) = board();
    let near = 5.0 / e.view().zoom;
    e.pick(Tool::Line);
    // 縁の少し外から
    click(&mut e, pt(100.0 - near, 200.0));
    click(&mut e, pt(180.0, 200.0));
    assert_eq!(e.parts, [id]);
    same_place(picked(&e).v[0].p, pt(100.0, 200.0));
    // 角は、辺より先に吸い付く
    e.pick(Tool::Line);
    click(&mut e, pt(100.0 + near * 0.6, 100.0 + near * 0.5));
    click(&mut e, pt(200.0, 170.0));
    same_place(picked(&e).v[0].p, pt(100.0, 100.0));
    e.go(Step::Output);
    let j = e.job();
    assert!(j.issues.is_empty(), "{:?}", j.issues);
}

#[test]
fn 広げた外形では_広げた後の縁に吸い付く() {
    let (mut e, id) = board();
    e.select(id, false);
    e.set(Field::Outer, 0, "5");
    e.pick(Tool::Line);
    click(&mut e, pt(95.0, 200.0));
    click(&mut e, pt(180.0, 200.0));
    same_place(picked(&e).v[0].p, pt(95.0, 200.0));
    e.go(Step::Output);
    assert!(e.job().issues.is_empty(), "{:?}", e.job().issues);
}

#[test]
fn 円弧は_3_つ目の点を通る() {
    for third in [pt(250.0, 170.0), pt(250.0, 260.0), pt(180.0, 230.0)] {
        let (mut e, _) = board();
        e.pick(Tool::Arc);
        click(&mut e, pt(200.0, 200.0));
        click(&mut e, pt(300.0, 200.0));
        click(&mut e, third);
        let l = picked(&e);
        assert_eq!(l.v.len(), 2);
        same_place(l.v[0].p, pt(200.0, 200.0));
        same_place(l.v[1].p, pt(300.0, 200.0));
        assert!(l.v[0].bulge != 0.0 && l.dist(third) < 1e-6, "{l:?}");
    }
    // 一直線に並んだら、直線
    let (mut e, _) = board();
    e.pick(Tool::Arc);
    drag(&mut e, pt(200.0, 200.0), pt(300.0, 200.0));
    assert_eq!(e.draft.len(), 2);
    click(&mut e, pt(250.0, 200.0));
    assert!((picked(&e).length() - 100.0).abs() < 1e-6);
}

#[test]
fn 書きかけの直線は_同じ所の二度押しでは終わらず_やめられる() {
    let (mut e, id) = board();
    e.pick(Tool::Line);
    double(&mut e, pt(200.0, 200.0));
    assert_eq!(e.draft.len(), 1, "{}", e.message);
    e.run(Cmd::Cancel, 0);
    assert!(e.draft.is_empty() && e.tool == Tool::Line);
    assert_eq!(e.doc.part(id).unwrap().lines.len(), 1);
}

#[test]
fn shift_で水平にそろえて書ける() {
    let (mut e, _) = board();
    e.pick(Tool::Line);
    click(&mut e, pt(200.0, 200.0));
    let q = e.view().to_screen(pt(260.0, 206.0));
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    e.down(q, Button::Left, shift);
    e.up(q);
    same_place(picked(&e).v[1].p, pt(260.0, 200.0));
}

#[test]
fn 直線は長さと角度でも置ける() {
    let (mut e, id) = board();
    e.select(id, false);
    e.set(Field::LineLen, 0, "4cm");
    e.set(Field::LineAngle, 0, "90");
    e.run(Cmd::PutLine, 0);
    let l = picked(&e);
    // 90 度は上向き。板の真ん中に置く
    same_place(l.v[0].p, pt(250.0, 220.0));
    same_place(l.v[1].p, pt(250.0, 180.0));
    // 部品を選んでいなければ、新しい部品になる
    e.go(Step::Arrange);
    e.parts.clear();
    e.run(Cmd::PutLine, 0);
    assert_eq!(e.doc.parts.len(), 2);
}

#[test]
fn 切り込みを等間隔に並べ_ミシン目にできる() {
    let (mut e, _) = board();
    e.pick(Tool::Line);
    drag(&mut e, pt(150.0, 200.0), pt(150.0, 260.0));
    e.set(Field::RepeatGap, 0, "20");
    e.set(Field::RepeatCount, 0, "5");
    e.set(Field::RepeatAngle, 0, "0");
    e.run(Cmd::Repeat, 0);
    assert_eq!(e.lines.len(), 5, "{}", e.message);
    let p = e.part().unwrap();
    let last = p.line(e.lines[4]).unwrap().path.bounds().unwrap();
    same_place(e.doc.to_sheet(p).apply(last.min), pt(230.0, 200.0));
    e.set(Field::DashCut, 0, "5");
    e.set(Field::DashKeep, 0, "2");
    e.run(Cmd::Perforate, 0);
    // 60 mm は (60 + 2) / 7 = 8.9 なので 9 本ずつ
    assert_eq!(e.lines.len(), 45, "{}", e.message);
    e.go(Step::Output);
    assert!(e.job().issues.is_empty(), "{:?}", e.job().issues);
    // 出力の画面では変えられない
    let before = json(&e);
    e.run(Cmd::Perforate, 0);
    e.run(Cmd::Repeat, 0);
    e.run(Cmd::PutLine, 0);
    assert_eq!(json(&e), before);
    e.go(Step::Shape);
    // 外形はミシン目にしない
    let outer = e.part().unwrap().lines[0].id;
    e.lines = vec![outer];
    e.run(Cmd::Perforate, 0);
    assert!(e.alert && json(&e) == before);
}

#[test]
fn 閉じていない線は_切り込みに変えられる() {
    let (mut e, id) = board();
    let l = Path::poly([pt(200.0, 200.0), pt(260.0, 200.0)], false);
    let line = e.doc.add_line(id, &l).unwrap();
    // 前の版で書いた折れ線は、外形のまま残っている
    let lines = Arc::make_mut(&mut e.doc.part_mut(id).unwrap().lines);
    lines[1].kind = LineKind::Outer;
    e.stale();
    e.go(Step::Output);
    assert!(
        e.job()
            .issues
            .iter()
            .any(|i| i.text.contains("閉じていない線"))
    );
    e.go(Step::Shape);
    e.select(id, false);
    e.lines = vec![line];
    let s = crate::state::state(&mut e);
    assert!(s.line_open && !s.line_slit);
    e.run(Cmd::LineKind, 0);
    let s = crate::state::state(&mut e);
    assert!(
        s.line_slit && s.line_info.contains("切り込み"),
        "{}",
        s.line_info
    );
    e.go(Step::Output);
    assert!(e.job().issues.is_empty());
}

#[test]
fn 書き出した_dxf_を読むと_切り込みのまま戻る() {
    let (mut e, _) = board();
    e.pick(Tool::Line);
    drag(&mut e, pt(150.0, 200.0), pt(250.0, 200.0));
    e.go(Step::Output);
    let text = dxf::write_with(&e.job().sheets[0].shapes, &Default::default());
    let mut e = editor();
    e.import_dxf("戻す.dxf", text.into_bytes(), None).unwrap();
    let lines = &e.part().unwrap().lines;
    let slit: Vec<_> = lines.iter().filter(|l| l.kind == LineKind::Slit).collect();
    assert!(slit.len() == 1 && slit[0].on);
}

#[test]
fn 初めはダークで_ライトに変えると覚える() {
    let mut e = editor();
    assert!(!crate::state::state(&mut e).light);
    // 前の版の設定ファイルには、色の値がない
    let mut old = serde_json::to_value(&e.set).unwrap();
    old.as_object_mut().unwrap().remove("light");
    assert!(!serde_json::from_value::<Settings>(old).unwrap().light);
    e.run(Cmd::Theme, 1);
    assert!(e.set_dirty && crate::state::state(&mut e).light);
    let text = serde_json::to_string(&e.set).unwrap();
    assert!(serde_json::from_str::<Settings>(&text).unwrap().light);
    e.run(Cmd::Theme, 0);
    assert!(!crate::state::state(&mut e).light);
}

#[test]
fn 作業シートの色は_ダークとライトで変わり_紙の画面は白いまま() {
    let (mut e, _) = board();
    let (w, h) = e.size;
    let at = |e: &mut Editor, q: Pt| {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        crate::draw::draw(e, &mut buf, w, h, 1.0);
        let p = e.view().to_screen(q);
        let i = (p.y as usize * w as usize + p.x as usize) * 4;
        buf[i] as u32 + buf[i + 1] as u32 + buf[i + 2] as u32
    };
    // 目盛りと部品に掛からない所
    let q = pt(433.0, 343.0);
    assert!(at(&mut e, q) < 200);
    e.run(Cmd::Theme, 1);
    assert!(at(&mut e, q) > 700);
    e.run(Cmd::Theme, 0);
    e.go(Step::Output);
    e.run(Cmd::OutPdf, 0);
    assert!(at(&mut e, q) > 650);
}

// ---- カット・ハーフカット・ペンの使い分け ----

/// 選んでいる線の種類と、書き出したときのレイヤー
fn kinds(e: &Editor, id: Id) -> Vec<LineKind> {
    let p = e.doc.part(id).unwrap();
    p.lines.iter().filter(|l| l.on).map(|l| l.kind).collect()
}
fn layers(e: &mut Editor, dir: &FilePath, name: &str) -> Vec<(String, Vec<String>)> {
    e.go(Step::Output);
    assert!(!e.job().blocked(), "{:?}", e.job().issues);
    let files = e.export_to(&dir.join(name)).unwrap();
    let one = |f: &PathBuf| {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let d = dxf::parse(&std::fs::read(f).unwrap(), None).unwrap();
        (name, d.found.into_iter().map(|l| l.layer).collect())
    };
    files.iter().map(one).collect()
}

#[test]
fn half_で書いた線は_板の形を変えずに_half_のレイヤーで出る() {
    let (mut e, id) = board();
    let was = size(&mut e, id);
    e.run(Cmd::Knife, 1);
    for tool in [Tool::Line, Tool::Rect] {
        e.pick(tool);
        drag(&mut e, pt(150.0, 150.0), pt(200.0, 200.0));
        assert!(!e.alert, "{}", e.message);
    }
    use LineKind::{Half, Outer};
    assert_eq!(kinds(&e, id), [Outer, Half, Half]);
    // 数値で置く線も、同じ道具になる
    e.run(Cmd::PutLine, 0);
    assert_eq!(kinds(&e, id)[3], Half);
    assert_eq!(size(&mut e, id), was);
    // CUT に戻すと、切り込みになる
    e.run(Cmd::Knife, 0);
    e.run(Cmd::PutLine, 0);
    assert_eq!(kinds(&e, id)[4], LineKind::Slit);
    let out = layers(&mut e, &folder("ハーフ"), "板.dxf");
    assert_eq!(out[0].1, ["HALF", "HALF", "HALF", "CUT_SLIT", "CUT_OUTER"]);
}

#[test]
fn 選んだ線の道具を後から変えられ_1_回で元に戻る() {
    let (mut e, id) = board();
    e.pick(Tool::Line);
    drag(&mut e, pt(150.0, 150.0), pt(200.0, 150.0));
    e.run(Cmd::LineWork, 1);
    assert_eq!(kinds(&e, id), [LineKind::Outer, LineKind::Half]);
    assert_eq!(e.lines.len(), 1, "続けて動かせるように、選んだままにする");
    // 外形／穴のボタンは、ハーフカットには効かない
    e.run(Cmd::LineKind, 0);
    assert_eq!(kinds(&e, id)[1], LineKind::Half);
    // ペンにすると、この画面では直せないので選択を外す
    e.run(Cmd::LineWork, 2);
    assert_eq!(kinds(&e, id)[1], LineKind::Pen);
    assert!(e.lines.is_empty());
    e.run(Cmd::Undo, 0);
    assert_eq!(kinds(&e, id)[1], LineKind::Half);
}

#[test]
fn ペン線の画面ではペンだけ_カット線の画面ではそれ以外だけが動く() {
    let (mut e, id) = board();
    e.go(Step::Pen);
    e.pick(Tool::Line);
    drag(&mut e, pt(150.0, 200.0), pt(300.0, 200.0));
    assert_eq!(kinds(&e, id), [LineKind::Outer, LineKind::Pen]);
    let pen = e.lines.clone();
    e.run(Cmd::SelectAll, 0);
    assert_eq!(e.lines, pen);
    // 外形の縁を押しても、選べない
    e.lines.clear();
    click(&mut e, pt(100.0, 150.0));
    assert!(e.lines.is_empty());
    click(&mut e, pt(200.0, 200.0));
    assert_eq!(e.lines, pen);
    // 画面を移ると、直せない線の選択は外れる
    e.go(Step::Shape);
    assert!(e.lines.is_empty());
    click(&mut e, pt(200.0, 200.0));
    assert!(e.lines.is_empty());
    // 囲んで消す・すべて消すも、その画面の線だけ
    e.pick(Tool::Sweep);
    drag(&mut e, pt(190.0, 190.0), pt(210.0, 210.0));
    assert_eq!(kinds(&e, id).len(), 2);
    e.go(Step::Pen);
    e.run(Cmd::LinesClear, 0);
    assert_eq!(kinds(&e, id), [LineKind::Outer]);
}

#[test]
fn ペン線だけの作業を_書いて出して_開き直せる() {
    let dir = folder("ペンだけ");
    let mut e = editor();
    e.go(Step::Pen);
    e.pick(Tool::Polyline);
    click(&mut e, pt(100.0, 100.0));
    click(&mut e, pt(200.0, 100.0));
    double(&mut e, pt(200.0, 160.0));
    e.pick(Tool::Circle);
    drag(&mut e, pt(400.0, 400.0), pt(500.0, 500.0));
    assert_eq!(e.doc.parts.len(), 2, "{}", e.message);
    assert_eq!(e.doc.parts[0].name, "ペン線 1");
    let work = dir.join("ペン.work");
    e.save_to(&work).unwrap();
    let out = layers(&mut e, &dir, "ペン.dxf");
    assert_eq!(out[0].1, ["PEN", "PEN"]);
    let mut again = editor();
    again.open_work(&work, false).unwrap();
    assert_eq!(again.step, Step::Pen);
    assert_eq!(kinds(&again, again.doc.parts[0].id), [LineKind::Pen]);
}

#[test]
fn 外形の内側にペン線を引き_破線にできる() {
    let (mut e, id) = board();
    e.go(Step::Pen);
    e.set(Field::InsetBy, 0, "20");
    e.run(Cmd::Inset, 0);
    assert_eq!(e.lines.len(), 1, "{}", e.message);
    let p = e.doc.part(id).unwrap();
    assert_eq!(e.doc.line_size(id, e.lines[0]), Some((260.0, 160.0)));
    assert_eq!(p.lines.len(), 2);
    e.run(Cmd::Perforate, 0);
    assert!(e.lines.len() > 50, "{}", e.message);
    assert!(e.message.starts_with("破線"), "{}", e.message);
    assert!(kinds(&e, id)[1..].iter().all(|k| *k == LineKind::Pen));
}

#[test]
fn ペンの文字は_ペンのレイヤーで出て_カット線の画面では動かない() {
    let (mut e, id) = board();
    e.go(Step::Pen);
    e.select(id, false);
    e.set(Field::TextBody, 0, "A1");
    e.run(Cmd::TextPut, 0);
    let t = e.text().expect("文字").id;
    let at = e.doc.part(t).unwrap().pos;
    e.go(Step::Shape);
    e.parts.clear();
    drag(&mut e, at, at + pt(40.0, 0.0));
    same_place(e.doc.part(t).unwrap().pos, at);
    let out = layers(&mut e, &folder("ペン文字"), "文字.dxf");
    let (pen, cut): (Vec<_>, Vec<_>) = out[0].1.iter().partition(|l| *l == "PEN");
    assert!(pen.len() >= 3 && cut == ["CUT_OUTER"], "{:?}", out[0].1);
}

#[test]
fn 設定した分け方と_出す線のチェックで書き出す() {
    let dir = folder("分け方");
    let (mut e, _) = board();
    e.go(Step::Pen);
    e.pick(Tool::Line);
    drag(&mut e, pt(150.0, 200.0), pt(300.0, 200.0));
    e.set(Field::RuleLayer, 5, "PLOT");
    assert_eq!(layers(&mut e, &dir, "名前.dxf")[0].1, ["PLOT", "CUT_OUTER"]);
    e.run(Cmd::RuleBy, 2);
    let mut names: Vec<_> = layers(&mut e, &dir, "板.dxf")
        .into_iter()
        .map(|f| f.0)
        .collect();
    names.sort();
    assert_eq!(names, ["板_CUT.dxf", "板_PEN.dxf"]);
    e.run(Cmd::RuleAnswer, 0);
    e.run(Cmd::OutWork, 0);
    assert_eq!(layers(&mut e, &dir, "線だけ.dxf")[0].1, ["PLOT"]);
    // 1 本も出さないときは、保存できない
    e.run(Cmd::OutWork, 2);
    assert!(e.job().blocked());
}

#[test]
fn 分け方の設定は_使えない名前を断り_色は入れ替える() {
    let mut e = editor();
    for bad in ["", "A:B", "half"] {
        e.set(Field::RuleLayer, 5, bad);
        assert!(e.alert, "{bad}");
        assert_eq!(e.set.rule.layers[5], "PEN");
    }
    let was = e.set.rule.colors;
    let to = e.color_choices().iter().position(|c| *c == was[2]).unwrap();
    e.run(Cmd::RuleColorCut, to as i32);
    assert_eq!(e.set.rule.colors, [was[2], was[1], was[0]]);
    e.run(Cmd::RuleReset, 0);
    assert_eq!(e.set.rule, Default::default());
}

/// カット 1 本、ハーフ 1 本、ペン 1 本の作業を、今の設定で書き出す。
fn worked(dir: &FilePath, by: i32) -> Vec<PathBuf> {
    let (mut e, _) = board();
    e.run(Cmd::Knife, 1);
    e.pick(Tool::Line);
    drag(&mut e, pt(150.0, 150.0), pt(300.0, 150.0));
    e.go(Step::Pen);
    e.pick(Tool::Line);
    drag(&mut e, pt(150.0, 200.0), pt(300.0, 200.0));
    e.run(Cmd::RuleBy, by);
    e.go(Step::Output);
    let mut f = e.export_to(&dir.join("板.dxf")).unwrap();
    f.sort();
    f
}

#[test]
fn 取り込みは_振り分けを尋ね_元の道具に戻す() {
    for by in [0, 1] {
        let files = worked(&folder(&format!("振り分け{by}")), by);
        let mut e = editor();
        e.run(Cmd::RuleBy, by);
        e.import(&files[0]).unwrap();
        assert_eq!(e.dialog, Dialog::DxfSort);
        let s = e.sorting.as_ref().unwrap();
        // 色で分けたファイルにもレイヤー名を書いてあるので、確かな方の名前で見分ける
        assert_eq!((s.by, s.rows.len()), (katagami_core::rule::By::Layer, 3));
        assert!(e.doc.parts.is_empty(), "決めるまでは置かない");
        e.run(Cmd::SortDo, 0);
        assert_eq!(e.dialog, Dialog::None, "{}", e.message);
        let mut got = kinds(&e, e.doc.parts[0].id);
        got.sort_by_key(|k| *k as u8);
        assert_eq!(got, [LineKind::Outer, LineKind::Half, LineKind::Pen]);
    }
}

#[test]
fn 道具ごとのファイルは_名前から道具を選び_同じ位置に重なる() {
    let files = worked(&folder("別ファイル"), 2);
    assert_eq!(files.len(), 3);
    let mut e = editor();
    e.run(Cmd::RuleBy, 2);
    for f in &files {
        e.import(f).unwrap();
        assert_eq!(e.dialog, Dialog::DxfSort);
        e.run(Cmd::SortDo, 0);
        assert!(!e.alert, "{}", e.message);
    }
    let all: Vec<_> = e.doc.parts.iter().map(|p| kinds(&e, p.id)[0]).collect();
    assert_eq!(all, [LineKind::Outer, LineKind::Half, LineKind::Pen]);
    let b = |i: usize| e.doc.bounds(&e.doc.parts[i]).unwrap();
    // 板の左上から (50, 50) と (50, 100)
    same_place(b(1).min - b(0).min, pt(50.0, 50.0));
    same_place(b(2).min - b(0).min, pt(50.0, 100.0));
}

#[test]
fn 振り分けは_直して覚えられ_やめれば何も置かない() {
    let text = "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nA1\n62\n1\n10\n0\n20\n0\n11\n50\n21\n0\n0\nLINE\n8\nB2\n62\n5\n10\n0\n20\n10\n11\n50\n21\n10\n0\nLINE\n8\nC3\n62\n3\n10\n0\n20\n20\n11\n50\n21\n20\n0\nENDSEC\n0\nEOF\n";
    let mut e = editor();
    e.import_dxf("見本.dxf", text.into(), Some(1.0)).unwrap();
    assert_eq!(e.dialog, Dialog::DxfSort);
    e.run(Cmd::CloseDialog, 0);
    assert!(e.sorting.is_none() && e.doc.parts.is_empty());
    e.import_dxf("見本.dxf", text.into(), Some(1.0)).unwrap();
    e.run(Cmd::SortBy, 0);
    // A1 はカット、B2 はペン、C3 は使わない
    for n in [0, 4 + 2, 8 + 3] {
        e.run(Cmd::SortRow, n);
    }
    e.run(Cmd::SortLearn, 0);
    e.run(Cmd::SortDo, 0);
    assert_eq!(e.dialog, Dialog::None, "{}", e.message);
    let p = &e.doc.parts[0];
    assert!(p.lines.iter().any(|l| l.kind == LineKind::Pen));
    assert_eq!(p.lines.len(), 2);
    assert_eq!(
        (&*e.set.rule.layers[0], &*e.set.rule.layers[5]),
        ("A1", "B2")
    );
    assert!(e.message.contains("覚えました"), "{}", e.message);
    // 設定を後で変えても、取り込んだ線は元のレイヤー名のまま出る
    e.run(Cmd::RuleReset, 0);
    e.go(Step::Shape);
    e.run(Cmd::SelectAll, 0);
    e.run(Cmd::LineOn, 0);
    let mut out = layers(&mut e, &folder("元の名前"), "見本.dxf")[0].1.clone();
    out.sort();
    assert_eq!(out, ["A1", "B2"]);
}

#[test]
fn ハーフカットとペンは_パターンに登録しない() {
    let dir = folder("パターンとペン");
    let (e, id) = board();
    let mut e = with_patterns(&dir, e);
    e.run(Cmd::Knife, 1);
    e.pick(Tool::Rect);
    drag(&mut e, pt(150.0, 150.0), pt(200.0, 200.0));
    e.select(id, false);
    e.set(Field::PatternName, 0, "板");
    e.run(Cmd::PatternAdd, 0);
    assert!(e.message.contains("1 本は入れていません"), "{}", e.message);
    assert_eq!(read(&dir.join("パターン/板.dxf")).paths.len(), 1);
}

#[test]
fn 名前と始めの絵は_何も開いていないときに出る() {
    let mut e = editor();
    let s = crate::state::state(&mut e);
    assert_eq!(s.title, "名前のない作業 - カタトリ");
    assert!(s.blank);
    // 取り込みの画面だけに出す
    e.go(Step::Arrange);
    assert!(!crate::state::state(&mut e).blank);
    // 何か開いたら、取り込みの画面へ戻っても出さない
    let (mut e, _) = board();
    e.go(Step::Import);
    assert!(!crate::state::state(&mut e).blank);
}

/// 案内を出す設定の画面
fn guided() -> Editor {
    let mut e = editor();
    e.guide.on = true;
    crate::state::state(&mut e);
    e
}
/// 描き直して、出ている吹き出しの題を返す
fn shown(e: &mut Editor) -> String {
    crate::state::state(e).guide_title.to_string()
}

#[test]
fn 案内は_初めの画面と_初めて開いた手順で_一度だけ出る() {
    let mut e = guided();
    let first = shown(&mut e);
    assert_eq!(first, "作業の流れ");
    e.run(Cmd::GuideNext, 0);
    assert_ne!(shown(&mut e), first);
    e.run(Cmd::GuideBack, 0);
    assert_eq!(shown(&mut e), first);
    // 初めの 1 つから戻っても、消えない
    e.run(Cmd::GuideBack, 0);
    assert_eq!(shown(&mut e), first);
    e.set_dirty = false;
    for _ in 0..tips(Step::Import).len() {
        assert_ne!(shown(&mut e), "");
        e.run(Cmd::GuideNext, 0);
    }
    assert_eq!(shown(&mut e), "");
    assert!(e.set_dirty, "見終えたことを設定に残す");
    // 手順を飛ばして開いても、その手順の案内だけが出る
    e.go(Step::Shape);
    assert_eq!(shown(&mut e), "画像から線を作る");
    e.go(Step::Import);
    assert_eq!(shown(&mut e), "");
    // 途中で離れた案内は、次に開いたときに出し直す
    e.go(Step::Shape);
    assert_eq!(shown(&mut e), "画像から線を作る");
    // 次に起動したときは、見終えた分は出ない
    let text = serde_json::to_string(&e.set).unwrap();
    let mut e = Editor::new(serde_json::from_str(&text).unwrap());
    e.guide.on = true;
    assert_eq!(shown(&mut e), "");
}

#[test]
fn 案内を終えると_どの手順でも出ず_もう一度見ると出る() {
    let mut e = guided();
    e.run(Cmd::GuideQuit, 0);
    for step in [
        Step::Import,
        Step::Correct,
        Step::Arrange,
        Step::Pen,
        Step::Shape,
        Step::Output,
    ] {
        e.go(step);
        assert_eq!(shown(&mut e), "");
    }
    // 設定を初期値に戻しても、案内は出し直さない
    e.run(Cmd::ResetSettings, 0);
    assert_eq!(shown(&mut e), "");
    e.run(Cmd::About, 0);
    e.run(Cmd::GuideAgain, 0);
    assert!(e.dialog == Dialog::None && e.step == Step::Import);
    assert_eq!(shown(&mut e), "作業の流れ");
}

#[test]
fn 案内は_小窓が閉じるのを待ち_間はほかの操作を受けない() {
    let mut e = editor();
    e.run(Cmd::PutRect, 0);
    let parts = e.doc.parts.len();
    assert!(parts > 0);
    e.go(Step::Import);
    e.dialog = Dialog::Restore;
    e.guide.on = true;
    assert_eq!(shown(&mut e), "");
    e.close_dialog();
    assert_eq!(shown(&mut e), "作業の流れ");
    for cmd in [Cmd::SelectAll, Cmd::Delete, Cmd::Undo] {
        e.run(cmd, 0);
        assert_eq!(e.doc.parts.len(), parts);
    }
    // PDF の画面には指す物がないので、DXF に切り替えてから出す
    e.run(Cmd::GuideQuit, 0);
    e.set.guide_seen.clear();
    e.guide.on = false;
    e.go(Step::Output);
    e.run(Cmd::OutPdf, 0);
    e.guide.on = true;
    assert_eq!(shown(&mut e), "");
    e.run(Cmd::OutDxf, 0);
    assert_eq!(shown(&mut e), "切る前の点検");
}
