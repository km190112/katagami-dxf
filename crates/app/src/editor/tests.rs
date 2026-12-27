//! 画面で行う操作を、画面なしで通す。

use super::*;
use katagami_core::dxf::Imported;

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
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    e.measure = vec![at(&e, p, 80.0, 90.0), at(&e, p, 480.0, 90.0)];
    e.set(Field::Measure, 0, "10cm");
    e.run(Cmd::MeasureAll, 0);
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
    e.go(Step::Shape);
    e.pick(Tool::Measure);
    e.wheel(pt(600.0, 400.0), 300.0);
    let (a, b) = (at(&e, p, 80.0, 90.0), at(&e, p, 480.0, 90.0));
    click(&mut e, a);
    click(&mut e, b);
    assert_eq!(e.measure.len(), 2);
    e.set(Field::Measure, 0, "100");
    e.run(Cmd::MeasureAll, 0);
    assert!(!e.alert, "{}", e.message);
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
    let before = dxf::write(&e.job().sheets[0].shapes);
    for d in [9000.0, -30000.0, 500.0] {
        e.wheel(pt(300.0, 200.0), d);
    }
    e.stale();
    assert_eq!(dxf::write(&e.job().sheets[0].shapes), before);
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
    e.select(p, false);
    e.run(Cmd::Delete, 0);
    check(&mut e, "部品");
    let s = e.doc.sources[0].id;
    e.run(Cmd::DeleteSource, s as i32);
    assert!(e.doc.sources.is_empty());
    check(&mut e, "画像");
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
    assert!(e.point.is_some(), "点を選べない");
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
    assert!((w(&e, a) - wide / 2.0).abs() < 0.1);
    e.measure = vec![at(&e, b, 80.0, 90.0), at(&e, b, 480.0, 90.0)];
    e.set(Field::Measure, 0, "200");
    e.run(Cmd::MeasureAll, 0);
    assert!((w(&e, a) - wide / 2.0).abs() < 0.1 && (w(&e, b) - wide * 2.0).abs() < 0.4);
    assert!(e.message.contains("1 個は変えていません"), "{}", e.message);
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
    e.go(Step::Correct);
    let undo = e.undo.len();
    for v in [100, 110, 120, 130] {
        e.set(Field::Threshold, 0, &v.to_string());
    }
    assert_eq!(e.undo.len(), undo + 1);
    assert_eq!((e.set.bin.threshold, e.set.bin.auto), (130, false));
    e.run(Cmd::Undo, 0);
    assert!(e.image().unwrap().bin.auto);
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

#[test]
fn ブラシで塗った所は_形になる() {
    let mut e = editor();
    open(&mut e, "1.png", card());
    e.go(Step::Correct);
    e.pick(Tool::Paint);
    e.set(Field::Brush, 0, "60");
    // 四角と円をつなぐ
    drag(&mut e, pt(470.0, 300.0), pt(620.0, 300.0));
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
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    e.set(Field::Width, 0, "180");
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
    e.set(Field::Width, 0, &(w * 2.0).to_string());
    near(size(&mut e, p), (w * 2.0, h), 0.02);
    e.run(Cmd::FollowGlobal, 0);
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
    e.go(Step::Shape);
    e.run(Cmd::Trace, 0);
    e.set(Field::Width, 0, "100");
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
