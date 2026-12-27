//! 編集の中身を、画面に出す言葉と数に直す。

use crate::editor::{Editor, SQUARES};
use crate::{Dialog, Field, Item, JointRow, State, Step, Tool};
use katagami_core::doc::{LineKind, ScaleBy};
use katagami_core::geom::Rect;
use katagami_core::input::show;
use katagami_core::output::Level;

pub struct Lists {
    pub sources: Vec<Item>,
    pub parts: Vec<Item>,
    pub issues: Vec<Item>,
    pub pages: Vec<Item>,
    pub checks: Vec<Item>,
    pub joints: Vec<JointRow>,
    pub lenses: Vec<slint::SharedString>,
    pub materials: Vec<slint::SharedString>,
}

fn item(id: u32, name: &str, note: String, selected: bool, alert: bool) -> Item {
    Item {
        id: id as i32,
        name: name.into(),
        note: note.into(),
        selected,
        alert,
    }
}

pub fn lists(e: &mut Editor) -> Lists {
    let image = e.image_id();
    let sources = e
        .doc
        .sources
        .iter()
        .filter(|s| s.image.is_some())
        .map(|s| {
            let ok = e.doc.source_decided(s.id);
            let how = match s.by {
                _ if !ok => "縮尺 未決定",
                ScaleBy::Global => "縮尺 全体に従う",
                ScaleBy::TwoPoints { .. } => "縮尺 2 点で決定",
                ScaleBy::Known => "縮尺 決定済み",
            };
            item(s.id, &s.name, how.into(), image == Some(s.id), !ok)
        })
        .collect();
    let parts = e
        .doc
        .parts
        .iter()
        .map(|p| {
            let on = p.lines.iter().filter(|l| l.on).count();
            let note = match () {
                _ if p.origin => "切り抜き済み".to_string(),
                _ if on > 0 => format!(
                    "カット線 {on} 本{}",
                    if p.own.is_some() { "・個別" } else { "" }
                ),
                _ => "カット線なし".into(),
            };
            item(p.id, &p.name, note, e.parts.contains(&p.id), false)
        })
        .collect();
    let (mut issues, mut checks, mut joints) = (vec![], vec![], vec![]);
    if e.step == Step::Output && !e.dragging() {
        let job = e.job();
        issues = job
            .issues
            .iter()
            .enumerate()
            .map(|(i, x)| {
                item(
                    i as u32,
                    &x.text,
                    String::new(),
                    x.at.is_some(),
                    x.level == Level::Stop,
                )
            })
            .collect();
        let rows = job.checks.iter().enumerate();
        checks = rows
            .map(|(i, (p, t, v))| {
                item(
                    i as u32,
                    &format!("{p}: {t}"),
                    format!("{v:.1} mm"),
                    false,
                    false,
                )
            })
            .collect();
    }
    if let Some(s) = e.part().and_then(|p| p.split.as_ref()) {
        let row = |title: String, j: &katagami_core::cut::Joint| JointRow {
            title: title.into(),
            at: show(j.at).into(),
            overlap: show(j.overlap).into(),
            marks: j
                .marks
                .iter()
                .map(|m| show(*m))
                .collect::<Vec<_>>()
                .join("、")
                .into(),
        };
        joints.extend(
            s.x.iter()
                .enumerate()
                .map(|(i, j)| row(format!("左右 {}", i + 1), j)),
        );
        joints.extend(
            s.y.iter()
                .enumerate()
                .map(|(i, j)| row(format!("上下 {}", i + 1), j)),
        );
    }
    let pages = e.pdf.as_ref().map(|p| {
        let row = |(i, x): (usize, &katagami_core::pdf::PageInfo)| {
            let note = format!("{:.0} × {:.0} mm・{}", x.w_mm, x.h_mm, x.kind());
            item(
                i as u32,
                &format!("{} ページ", i + 1),
                note,
                i == p.page,
                false,
            )
        };
        p.pages.iter().enumerate().map(row).collect()
    });
    let none = |s: &str| vec![slint::SharedString::from(s)];
    Lists {
        sources,
        parts,
        issues,
        pages: pages.unwrap_or_default(),
        checks,
        joints,
        lenses: none("補正しない")
            .into_iter()
            .chain(e.set.lenses.iter().map(|l| l.name.as_str().into()))
            .collect(),
        materials: none("補正なし")
            .into_iter()
            .chain(e.set.materials.iter().map(|m| m.name.as_str().into()))
            .collect(),
    }
}

/// 次にすることの案内。
fn hint(e: &Editor) -> String {
    let d = &e.doc;
    let has_lines = d.parts.iter().any(|p| p.lines.iter().any(|l| l.on));
    let open = d.parts.iter().any(|p| !p.origin && !d.decided(p));
    let tool = match e.tool {
        Tool::Select => "",
        Tool::CropRect => "切り抜く範囲を、ドラッグで囲む",
        Tool::CropPoly => "角を順にクリックし、最後にダブルクリックか Enter",
        Tool::CropFree => "ドラッグでなぞって囲む",
        Tool::Lines => "線をクリックするか、ドラッグで囲んで選ぶ。Ctrl で追加",
        Tool::Points if e.lines.is_empty() => "直す線をクリックする",
        Tool::Points if !e.dots_shown() => "点が込み合っています。拡大すると点が出る",
        Tool::Points => "点をドラッグで動かす。線をダブルクリックで追加、Delete で消す",
        Tool::Rect | Tool::Circle => "ドラッグで書く。Shift で縦横を同じにする",
        Tool::Poly => "角を順にクリックし、最後にダブルクリックか Enter",
        Tool::Polyline => "点を順にクリックし、最後にダブルクリックか Enter",
        Tool::Measure if e.measure.len() < 2 => {
            "長さの分かる 2 点をクリックする。Shift で水平・垂直"
        }
        Tool::Measure if e.step == Step::Shape => {
            "距離を確かめる。寸法を変えるなら実寸を入れる。点は動かせる"
        }
        Tool::Measure => "2 点の距離を確かめる。点は動かせる",
        Tool::Tilt if e.corners.len() < 4 => "大きさの分かる四角の、四隅をクリックする",
        Tool::Tilt => "四隅を合わせ、幅と高さを入れて「傾きを直す」を押す",
        Tool::Paint => "形が欠けた所を塗る",
        Tool::Erase => "影やごみを消す",
    };
    if !tool.is_empty() {
        return tool.into();
    }
    if d.parts.is_empty() {
        return "写真・PDF・DXF を開くか、画面キャプチャを貼り付ける".into();
    }
    match e.step {
        Step::Import => "写真のゆがみや傾きを直すなら「補正」へ。切り抜くなら「切り抜き・配置」へ",
        Step::Correct if e.image().is_none() => "左の一覧から画像を選ぶ",
        Step::Correct => "形が黒くはっきり出るように、しきい値を合わせる",
        Step::Arrange => "要る所を囲んで切り抜く。1 つだけなら、そのまま「外形・寸法」へ",
        Step::Shape if !has_lines => "「外形を認識」を押す",
        Step::Shape if open => "「2 点を測る」で、長さの分かる 2 点を選んで実寸を入れる",
        Step::Shape => "カット線を確かめて「点検・出力」へ",
        Step::Output if !has_lines => "「外形・寸法」で、カット線を作る",
        Step::Output if open => "「外形・寸法」で、縮尺を決める",
        Step::Output => "点検の結果を確かめて、DXF を保存する",
    }
    .into()
}

pub fn state(e: &mut Editor) -> State {
    let mut s = State {
        step: e.step,
        tool: e.tool,
        dialog: e.dialog,
        can_undo: e.can_undo(),
        can_redo: e.can_redo(),
        message: e.message.as_str().into(),
        alert: e.alert,
        hint: hint(e).into(),
        lock: e.set.lock_ratio,
        dims: e.set.show_dims,
        mask: e.mask_on,
        only_selected: e.only_selected,
        square_index: e.square as i32,
        square_adjust: e.square_adjust,
        ..State::default()
    };
    let name = e
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or("名前のない作業".into(), |n| {
            n.to_string_lossy().into_owned()
        });
    s.title = format!("{}{name} - 型紙DXF", if e.dirty() { "● " } else { "" }).into();
    let zoom = e.view().zoom;
    s.zoom = if e.in_image() {
        format!("{:.0}%", zoom * 100.0)
    } else {
        format!("1 mm = {} 画素", show(zoom))
    }
    .into();

    let open = e
        .doc
        .parts
        .iter()
        .filter(|p| !p.origin && !e.doc.decided(p))
        .count();
    s.scale_ok = open == 0;
    s.scale_text = match (e.doc.parts.is_empty(), open) {
        (true, _) => String::new(),
        (_, 0) => "縮尺: 決定済み".into(),
        (_, n) => format!("縮尺: 未決定（部品 {n} 個）"),
    }
    .into();

    for (f, v) in [
        (Field::Brush, &mut s.brush),
        (Field::TiltW, &mut s.tilt_w),
        (Field::TiltH, &mut s.tilt_h),
        (Field::Measure, &mut s.measure),
        (Field::Smooth, &mut s.smooth),
        (Field::Tidy, &mut s.tidy),
        (Field::ShapeW, &mut s.shape_w),
        (Field::ShapeH, &mut s.shape_h),
        (Field::ShapeD, &mut s.shape_d),
        (Field::Cols, &mut s.cols),
        (Field::Rows, &mut s.rows),
        (Field::MaterialName, &mut s.material_name),
        (Field::WantW, &mut s.want_w),
        (Field::WantH, &mut s.want_h),
        (Field::GotW, &mut s.got_w),
        (Field::GotH, &mut s.got_h),
        (Field::PdfRatio, &mut s.pdf_ratio),
        (Field::PdfDpi, &mut s.pdf_dpi),
        (Field::LensName, &mut s.lens_name),
    ] {
        *v = e.form(f).into();
    }

    if e.step == Step::Correct {
        let used = if e.tool == Tool::Tilt {
            None
        } else {
            e.mask().map(|m| m.1)
        };
        let id = e.image_id();
        if let Some(src) = id.and_then(|id| e.doc.source(id))
            && let Some(i) = &src.image
        {
            s.has_image = true;
            s.image_name = src.name.as_str().into();
            let size = i
                .pic
                .as_ref()
                .map(|p| format!("{} × {} 画素", p.w(), p.h()))
                .unwrap_or_default();
            let camera = if i.shot.is_known() {
                let f = i
                    .shot
                    .focal
                    .map(|f| format!(" {f:.1} mm"))
                    .unwrap_or_default();
                format!("\n{}{f}", i.shot.camera)
            } else {
                String::new()
            };
            s.image_info = format!("{size}{camera}").into();
            s.threshold = used.unwrap_or(i.bin.threshold) as f32;
            s.auto = i.bin.auto;
            s.invert = i.bin.invert;
            s.flatten = i.bin.flatten;
            s.spot = i.bin.min_spot.to_string().into();
            s.fill = i.bin.min_hole.to_string().into();
            s.strokes = i.bin.strokes.len() as i32;
            s.tilt_on = i.tilt.is_some();
            s.tilt_count = e.corners.len() as i32;
            let at = i
                .lens
                .as_ref()
                .map(|l| e.set.lenses.iter().position(|x| x.name == l.name));
            s.lens_index = at.flatten().map_or(0, |i| i as i32 + 1);
            s.lens_note = i
                .lens
                .as_ref()
                .map_or(String::new(), |l| format!("「{}」で補正中", l.name))
                .into();
        }
    }

    s.part_count = e.parts.len() as i32;
    let id = e.parts.first().copied();
    if let Some(at) = id.and_then(|id| e.place_of(id)) {
        s.pos_x = show(at.0).into();
        s.pos_y = show(at.1).into();
    }
    let cut = e
        .parts
        .first()
        .copied()
        .filter(|_| e.parts.len() == 1)
        .and_then(|id| e.cut_size(id));
    if let Some(p) = e.part() {
        let d = &e.doc;
        // 縮尺が決まる前の仮の大きさは、寸法として見せない
        let show_size = |v: Option<(f64, f64)>| match v {
            None => String::new(),
            Some(_) if !d.decided(p) => "未決定".into(),
            Some((w, h)) => format!("{} × {} mm", show(w), show(h)),
        };
        let of = |b: Option<Rect>| show_size(b.map(|b| d.size_of_box(p, b)));
        s.size_picture = of(d.picture_box(p)).into();
        s.size_outline = of(d.outline_box(p)).into();
        s.size_cut = show_size(cut).into();
        s.name = p.name.as_str().into();
        s.has_picture = d.picture(p).is_some();
        s.is_crop = !p.crop.is_empty();
        s.rot = show(p.rot).into();
        s.own = p.own.is_some();
        s.decided = d.decided(p);
        if let Some((w, h)) = d.size(p) {
            s.width = show(w).into();
            s.height = show(h).into();
            // 決まっていない間は、仮の大きさを本当の寸法と取り違えないようにする
            s.size_text = if s.decided {
                format!("{} × {} mm", show(w), show(h))
            } else {
                "寸法 未決定".into()
            }
            .into();
        }
        s.holes = p.finish.holes;
        s.round = p.finish.round;
        s.outer = show(p.finish.outer).into();
        s.hole = show(p.finish.hole).into();
        s.line_count = e.lines.len() as i32;
        s.line_total = p.lines.len() as i32;
        if let [l] = e.lines[..]
            && let Some(line) = p.line(l)
        {
            if let Some((w, h)) = d.line_size(p.id, l) {
                s.line_w = show(w).into();
                s.line_h = show(h).into();
            }
            let kind = if line.kind == LineKind::Hole {
                "穴"
            } else {
                "外形"
            };
            let used = if line.on {
                "カット線"
            } else {
                "使わない線"
            };
            let shut = if line.path.closed {
                ""
            } else {
                "・閉じていない"
            };
            s.line_info = format!("{kind}・{used}{shut}・点 {} 個", line.path.v.len()).into();
        } else if e.lines.len() > 1 {
            s.line_info = format!("{} 本を選んでいます", e.lines.len()).into();
        }
        if let Some(l) = &p.label {
            s.label = true;
            s.label_text = l.text.as_str().into();
            s.label_height = show(l.height).into();
            s.label_x = show(l.at.x).into();
            s.label_y = show(-l.at.y).into();
            s.label_direction = l.direction;
            s.label_output = l.output;
        }
        s.split = p.split.is_some();
    }
    if let [a, b] = e.measure[..] {
        s.measure_ready = true;
        s.measure_now = if e.part().is_none_or(|p| e.doc.decided(p)) {
            let v = b - a;
            let (x, y) = (show(v.x.abs()), show(v.y.abs()));
            format!("2 点の間 {} mm（横 {x}、縦 {y}）", show(a.dist(b)))
        } else if e.step == Step::Shape {
            "縮尺がまだ決まっていません。実寸を入れてください。".into()
        } else {
            "縮尺がまだ決まっていません。「外形・寸法」で実寸を入れると、距離が出ます。".into()
        }
        .into();
    }

    let paper = e
        .part()
        .and_then(|p| p.split.as_ref())
        .map_or(e.set.paper, |s| s.paper);
    let marks = e
        .part()
        .and_then(|p| p.split.as_ref())
        .map_or((e.set.mark_len, e.set.mark_count, e.set.mark_inset), |s| {
            (s.mark_len, s.mark_count, s.mark_inset)
        });
    s.paper_w = show(paper.0).into();
    s.paper_h = show(paper.1).into();
    s.overlap = show(e.set.overlap).into();
    s.mark_len = show(marks.0).into();
    s.mark_count = marks.1.to_string().into();
    s.mark_inset = show(marks.2).into();
    s.range_w = show(e.set.range.0).into();
    s.range_h = show(e.set.range.1).into();
    s.sheet_w = show(e.doc.sheet.0).into();
    s.sheet_h = show(e.doc.sheet.1).into();
    s.min_len = show(e.set.min_len).into();
    let m = e.set.material();
    s.material_index = e
        .set
        .materials
        .iter()
        .position(|x| x.name == e.set.material)
        .map_or(0, |i| i as i32 + 1);
    s.material_info = format!("横 {:.3}%・縦 {:.3}%", m.x * 100.0, m.y * 100.0).into();
    if e.step == Step::Output && !e.dragging() {
        let job = e.job();
        s.blocked = job.blocked();
        let stop = job.issues.iter().filter(|i| i.level == Level::Stop).count();
        s.issue_title = match (stop, job.issues.len() - stop) {
            (0, 0) => "問題は見つかりませんでした".to_string(),
            (0, n) => format!("確かめること {n} 件（出力はできます）"),
            (n, _) => format!("直すこと {n} 件（直すまで出力できません）"),
        }
        .into();
        if let Some(id) = id
            && let Some((_, Ok(r))) = e.pieces().iter().find(|p| p.0 == id)
        {
            let size = |p: &katagami_core::cut::Piece| {
                format!(
                    "{}: {} × {} mm",
                    p.no,
                    show(p.bounds.w()),
                    show(p.bounds.h())
                )
            };
            let list: Vec<String> = r.list.iter().take(12).map(size).collect();
            let more = if r.list.len() > 12 { "\n…" } else { "" };
            s.split_info = format!("{} 枚\n{}{more}", r.list.len(), list.join("\n")).into();
        }
    }

    match e.dialog {
        Dialog::Pdf => {
            if let Some(p) = &e.pdf
                && let Some(x) = p.pages.get(p.page)
            {
                s.pdf_title = format!("{}（{} ページ）", p.name, p.pages.len()).into();
                s.pdf_kind = format!("線 {} 本、画像 {} 枚", x.lines, x.images.len()).into();
                s.pdf_has_lines = x.lines > 0;
                s.pdf_has_images = !x.images.is_empty();
                s.pdf_real = p.real;
            }
        }
        Dialog::DxfUnit => {
            s.dialog_text = e
                .waiting_dxf
                .as_ref()
                .map(|w| format!("「{}」には、長さの単位が書かれていません。", w.0))
                .unwrap_or_default()
                .into();
        }
        Dialog::Lens => {
            s.lens_result = match &e.lens_result {
                None => String::new(),
                Some(Err(t)) => t.clone(),
                Some(Ok(l)) => {
                    let good = if l.rest <= 0.5 { "うまくいきました。" } else { "残った歪みが大きめです。角度を変えて撮り足してください。" };
                    let one = if l.photos < 3 { "写真が少ないので、10 枚ほど撮ると確かになります。" } else { "" };
                    format!("「{}」を保存しました。写真 {} 枚から計算し、残った歪みは平均 {:.2} 画素、最大 {:.2} 画素です。{good}{one}", l.name, l.photos, l.rest, l.worst)
                }
            }
            .into();
        }
        Dialog::Restore => {
            s.dialog_text = format!(
                "前に正しく終わらなかった作業が {} 件あります。いちばん新しいものを開きますか。",
                e.left_over.len()
            )
            .into();
        }
        _ => {}
    }
    debug_assert!(e.square < SQUARES.len());
    s
}
