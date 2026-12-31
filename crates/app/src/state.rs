//! 編集の中身を、画面に出す言葉と数に直す。

use crate::editor::{Editor, Pending, SQUARES, Then, paper_name};
use crate::update::Check;
use crate::{Dialog, Field, Item, JointRow, Out, PatternRow, SortRow, State, Step, Tool};
use katagami_core::doc::{LineKind, ScaleBy};
use katagami_core::dxf::Layer;
use katagami_core::geom::Rect;
use katagami_core::input::show;
use katagami_core::output::Level;
use katagami_core::print::{Facing, Paper, Shown};
use katagami_core::raster::Binarize;
use katagami_core::rule::{By, Work, color_name};

pub struct Lists {
    pub entries: Vec<Item>,
    pub sheet_choices: Vec<slint::SharedString>,
    pub paper_choices: Vec<slint::SharedString>,
    pub print_kinds: Vec<slint::SharedString>,
    pub auto_papers: Vec<Item>,
    pub patterns: Vec<PatternRow>,
    pub sources: Vec<Item>,
    pub parts: Vec<Item>,
    pub issues: Vec<Item>,
    pub pages: Vec<Item>,
    pub checks: Vec<Item>,
    pub joints: Vec<JointRow>,
    pub sort_rows: Vec<SortRow>,
    pub colors: Vec<slint::SharedString>,
    pub layers: Vec<slint::SharedString>,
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
        label: false,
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
            let count = |w: Work| {
                p.lines
                    .iter()
                    .filter(|l| l.on && l.kind.work() == w)
                    .count()
            };
            let [on, half, pen] = Work::ALL.map(count);
            let mut more = String::new();
            if half > 0 {
                more += &format!("・ハーフ {half}");
            }
            if pen > 0 {
                more += &format!("・ペン {pen}");
            }
            let note = match () {
                _ if p.origin => "切り抜き済み".to_string(),
                _ if p.is_print_text() => "文字（印刷）".into(),
                _ if p.text.is_some() && pen > 0 => format!("文字（ペン線 {pen} 本）"),
                _ if p.text.is_some() => format!("文字（カット線 {on} 本）"),
                _ if on > 0 || half + pen > 0 => format!(
                    "カット線 {on} 本{more}{}",
                    if p.own.is_some() { "・個別" } else { "" }
                ),
                _ => "カット線なし".into(),
            };
            Item {
                label: p.label.is_some(),
                ..item(p.id, &p.name, note, e.parts.contains(&p.id), false)
            }
        })
        .collect();
    let (mut issues, mut checks, mut joints) = (vec![], vec![], vec![]);
    let row = |i: usize, x: &katagami_core::output::Issue| {
        item(
            i as u32,
            &x.text,
            String::new(),
            x.at.is_some(),
            x.level == Level::Stop,
        )
    };
    if e.printing() {
        issues = e
            .print_view()
            .issues
            .iter()
            .enumerate()
            .map(|(i, x)| row(i, x))
            .collect();
    } else if e.step == Step::Output && !e.dragging() {
        let job = e.job();
        issues = job
            .issues
            .iter()
            .enumerate()
            .map(|(i, x)| row(i, x))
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
    let picked = e.pattern_index();
    let patterns = e
        .patterns
        .entries
        .iter()
        .zip(&e.pattern_thumbs)
        .enumerate()
        .map(|(i, (p, thumb))| {
            let (note, broken) = match &p.result {
                Ok(s) => (format!("{} × {} mm", show(s.w), show(s.h)), false),
                Err(t) => (t.clone(), true),
            };
            PatternRow {
                name: p.name.as_str().into(),
                note: note.into(),
                shape: thumb.as_str().into(),
                broken,
                selected: picked == Some(i),
            }
        })
        .collect();
    let paper_choices = e
        .paper_choices()
        .iter()
        .map(|c| c.as_str().into())
        .collect();
    let print_kinds = ["自動（A4 と A3）", "A4", "A3", "自由な大きさ"]
        .into_iter()
        .chain(e.set.sizes.iter().map(|s| s.name.as_str()))
        .map(Into::into)
        .collect();
    let auto_papers = e
        .auto_papers()
        .into_iter()
        .enumerate()
        .map(|(i, (name, on))| item(i as u32, &name, String::new(), on, false))
        .collect();
    let (list, default) = e.entries();
    let now = e.entry_now();
    let entries = list
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut note = format!("{} × {} mm", show(p.w), show(p.h));
            if p.name == default {
                note += "・初期値";
            }
            if (p.w, p.h) == now {
                note += "・今の作業で使用中";
            }
            item(i as u32, &p.name, note, e.entry_pick == Some(i), false)
        })
        .collect();
    let sheet_choices = e
        .set
        .sheets
        .iter()
        .map(|p| p.name.as_str().into())
        .chain([slint::SharedString::from("自由な大きさ")])
        .collect();
    Lists {
        entries,
        sheet_choices,
        paper_choices,
        print_kinds,
        auto_papers,
        patterns,
        sources,
        parts,
        issues,
        pages: pages.unwrap_or_default(),
        checks,
        joints,
        sort_rows: e
            .sorting
            .iter()
            .flat_map(|s| s.rows.iter().map(move |r| (s, r)))
            .map(|(s, r)| SortRow {
                name: match s.by {
                    By::Layer => r.layer.as_str().into(),
                    By::Color => color_name(r.color).into(),
                    By::Files => "全部の線".into(),
                },
                color: if s.by == By::Layer {
                    color_name(r.color).into()
                } else {
                    "".into()
                },
                count: format!("{} 本", r.count).into(),
                work: r
                    .work
                    .and_then(|w| Work::ALL.iter().position(|x| *x == w))
                    .unwrap_or(3) as i32,
            })
            .collect(),
        layers: (e.set.rule.layers.iter())
            .map(|n| n.as_str().into())
            .collect(),
        colors: e
            .color_choices()
            .into_iter()
            .map(|c| color_name(c).into())
            .collect(),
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
    let mut on = d.parts.iter().flat_map(|p| p.lines.iter().filter(|l| l.on));
    let touched = on.any(|l| e.touches(l.kind));
    let open = d.parts.iter().any(|p| !p.origin && !d.decided(p));
    let tool = match e.tool {
        Tool::Select | Tool::Lines if e.text().is_some() && e.step != Step::Output => {
            "文字をドラッグで動かし、角のつまみで大きさを変える。矢印キーでも動く"
        }
        Tool::Select => "",
        Tool::CropRect => "切り抜く範囲を、ドラッグで囲む",
        Tool::CropPoly => "角を順にクリックし、最後にダブルクリックか Enter",
        Tool::CropFree => "ドラッグでなぞって囲む",
        // 「カット線」では初めの道具なので、選ぶまでは次にすることを出す
        Tool::Lines if e.lines.is_empty() => "",
        Tool::Lines => "線をドラッグで動かし、四角いつまみで大きさを変える。矢印キーでも動く",
        Tool::Sweep => "消したい線に掛かるように、ドラッグで四角く囲む",
        Tool::Points if e.lines.is_empty() => "直す線をクリックする",
        Tool::Points if !e.points.is_empty() => {
            "「角を消して直線にする」か Delete で消す。Ctrl で追加"
        }
        Tool::Points if !e.dots_shown() => "点が込み合っています。拡大すると点が出る",
        Tool::Points => "点をドラッグで動かす。何もない所から囲むと、まとめて選べる",
        Tool::AddPoint => "線の上をクリックすると点が増える。そのままドラッグで動かせる",
        Tool::Rect | Tool::Circle => "ドラッグで書く。Shift で縦横を同じにする",
        Tool::Line if e.draft.is_empty() => {
            "始点をクリックし、終点をクリックする。ドラッグでも書ける。端は近くの線に吸い付く"
        }
        Tool::Line => "終点をクリックする。Shift で水平・垂直・45 度",
        Tool::Arc if e.draft.is_empty() => "円弧の始点をクリックする。端は近くの線に吸い付く",
        Tool::Arc if e.draft.len() == 1 => "円弧の終点をクリックする。Shift で水平・垂直・45 度",
        Tool::Arc => "円弧が通る所をクリックする",
        Tool::Poly => "角を順にクリックし、最後にダブルクリックか Enter",
        Tool::Polyline => "点を順にクリックし、最後にダブルクリックか Enter",
        Tool::Measure if e.measure.len() < 2 && e.lines_step() => {
            "測りたい 2 点をクリックする。Shift で水平・垂直・45 度"
        }
        Tool::Measure if e.measure.len() < 2 => {
            "長さの分かる 2 点をクリックする。Shift で水平・垂直・45 度"
        }
        Tool::Measure if e.measure_stage() == 4 && !open => "右の「次へ: カット線を作る」を押す",
        Tool::Measure if e.measure_stage() == 2 => "右の点滅している枠に、2 点の実寸 (mm) を入れる",
        Tool::Measure if e.measure_stage() == 3 => "右の点滅しているボタンで、寸法を合わせる",
        Tool::Measure if e.step == Step::Arrange => {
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
        Step::Correct => "傾きや歪みを直す。写真を白黒の絵にするなら「シルエット」",
        Step::Arrange if open => "切り抜いたら、「2 点を測る」か幅・高さで実寸を入れる",
        Step::Arrange => "要る所を囲んで切り抜き、配置と寸法を確かめて「カット線」へ",
        Step::Shape if open => "「切り抜き・配置」で、縮尺を決める",
        Step::Pen if open => "「切り抜き・配置」で、縮尺を決める",
        Step::Pen if !touched => "ペン線を書く。ペンを使わないときは「カット線」へ",
        Step::Pen => "線はドラッグで動かせる。ペン線を確かめて「カット線」へ",
        Step::Shape if !touched => "「外形を認識…」を押す",
        Step::Shape => "線はドラッグで動かせる。カット線を確かめて「点検・出力」へ",
        Step::Output if open => "「切り抜き・配置」で、縮尺を決める",
        // PDF は、線がなくても画像を刷れる
        Step::Output if !has_lines && e.out != Out::Pdf => "「カット線」で、カット線を作る",
        Step::Output if e.out == Out::Pdf => "紙の並びを確かめて、印刷するか PDF を保存する",
        Step::Output => "点検の結果を確かめて、DXF を保存する",
    }
    .into()
}

fn issue_title(stop: usize, warn: usize) -> String {
    match (stop, warn) {
        (0, 0) => "問題は見つかりませんでした".to_string(),
        (0, n) => format!("確かめること {n} 件（出力はできます）"),
        (n, _) => format!("直すこと {n} 件（直すまで出力できません）"),
    }
}

/// PDF の画面の値。
fn print_state(e: &mut Editor, s: &mut State) {
    let view = e.print_view();
    let stop = view
        .issues
        .iter()
        .filter(|i| i.level == Level::Stop)
        .count();
    s.blocked = view.blocked();
    s.issue_title = issue_title(stop, view.issues.len() - stop).into();
    let p = e.doc.print.clone();
    let (kind, custom) = match p.kind {
        Paper::Auto => (0, (210.0, 297.0)),
        Paper::A4 => (1, (210.0, 297.0)),
        Paper::A3 => (2, (210.0, 297.0)),
        Paper::Custom(w, h) => {
            let named = e.set.sizes.iter().position(|s| (s.w, s.h) == (w, h));
            (named.map_or(3, |i| 4 + i as i32), (w, h))
        }
    };
    s.print_kind = kind;
    s.print_facing = match p.facing {
        Facing::Landscape => 0,
        Facing::Portrait => 1,
        Facing::Auto => 2,
    };
    s.custom_w = show(custom.0).into();
    s.custom_h = show(custom.1).into();
    s.print_overlap = show(p.overlap).into();
    s.print_margin = show(p.margin).into();
    s.print_summary = format!("{} 枚: {}", p.sheets.len(), e.print_summary()).into();
    if let Some((i, sheet)) = e.sheet.and_then(|i| Some((i, *p.sheets.get(i)?))) {
        let name = paper_name(sheet.paper);
        s.sheet_title = format!("選んだ紙: {} 枚目（{name}）", i + 1).into();
        s.paper_x = show(sheet.at.x).into();
        s.paper_y = show(sheet.at.y).into();
        s.sheet_size = if name.starts_with("A4") {
            1
        } else if name.starts_with("A3") {
            2
        } else {
            0
        };
    }
    s.print_all = p.all || e.parts.is_empty();
    s.print_none_chosen = !p.all && e.parts.is_empty();
    s.print_picture = match p.picture {
        Shown::None => 0,
        Shown::Original => 1,
        Shown::Binary => 2,
    };
    s.print_preset = match (p.picture, p.outline, p.cut) {
        (Shown::Original, false, true) => 0,
        (Shown::Original, false, false) => 1,
        (Shown::None, false, true) => 2,
        _ => -1,
    };
    s.print_outline = p.outline;
    s.print_cut = p.cut;
    s.print_label = p.label;
    s.print_text = p.text;
    s.print_number = p.number;
    s.print_frame = p.frame;
    s.print_cross = p.cross;
    s.print_ruler = p.ruler;
    s.print_material = e
        .set
        .materials
        .iter()
        .position(|m| m.name == p.material)
        .map_or(0, |i| i as i32 + 1);
    let m = e.print_material();
    s.print_material_info = format!("横 {:.3}%・縦 {:.3}%", m.x * 100.0, m.y * 100.0).into();
}

fn binarize_state(s: &mut State, b: &Binarize, used: Option<u8>) {
    s.threshold = used.unwrap_or(b.threshold) as f32;
    s.auto = b.auto;
    s.invert = b.invert;
    s.flatten = b.flatten;
    s.spot = b.min_spot.to_string().into();
    s.fill = b.min_hole.to_string().into();
    s.strokes = b.strokes.len() as i32;
}

/// 外形の認識の画面の値。
fn recog_state(e: &mut Editor, s: &mut State) {
    let used = e.found().map(|f| f.threshold);
    let (counts, advice) = e.recog_words();
    let Some(r) = &e.recog else { return };
    let item = r.item();
    let name = e.doc.part(item.part).map_or("", |p| p.name.as_str());
    s.recog = true;
    s.recog_at = r.at as i32;
    s.recog_count = r.items.len() as i32;
    s.recog_title = if r.items.len() > 1 {
        format!("{} / {}　{name}", r.at + 1, r.items.len())
    } else {
        name.to_string()
    }
    .into();
    s.recog_counts = counts.into();
    s.recog_advice = advice.into();
    s.recog_holes = item.holes;
    binarize_state(s, &item.bin, used);
    s.can_undo = r.can_undo();
    s.can_redo = r.can_redo();
    s.hint =
        "赤い線を確かめて決める。線がおかしいときは、しきい値を変えるか、塗る・消すで直す".into();
}

pub fn state(e: &mut Editor) -> State {
    e.sync_guide();
    let mut s = State {
        step: e.step,
        out: e.out,
        tool: e.tool,
        dialog: e.dialog,
        can_undo: e.can_undo(),
        can_redo: e.can_redo(),
        message: e.message.as_str().into(),
        alert: e.alert,
        hint: hint(e).into(),
        lock: e.set.lock_ratio,
        dims: e.set.show_dims,
        light: e.set.light,
        mask: e.recog.as_ref().is_some_and(|r| r.mask),
        only_selected: e.only_selected,
        square_index: e.square as i32,
        square_adjust: e.square_adjust,
        ..State::default()
    };
    if let Some((tip, i, count)) = e.tip() {
        s.guide_spot = tip.spot;
        s.guide_title = tip.title.into();
        s.guide_text = tip.text.into();
        s.guide_no = i as i32 + 1;
        s.guide_count = count as i32;
    }
    let name = e
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or("名前のない作業".into(), |n| {
            n.to_string_lossy().into_owned()
        });
    s.title = format!("{}{name} - カタトリ", if e.dirty() { "● " } else { "" }).into();
    s.blank = e.step == Step::Import
        && e.recog.is_none()
        && e.doc.sources.is_empty()
        && e.doc.parts.is_empty();
    let zoom = e.view().zoom;
    s.zoom = if e.in_image() || e.recog.is_some() {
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
        (Field::LineLen, &mut s.line_len),
        (Field::LineAngle, &mut s.line_angle),
        (Field::DashCut, &mut s.dash_cut),
        (Field::DashKeep, &mut s.dash_keep),
        (Field::RepeatGap, &mut s.repeat_gap),
        (Field::RepeatCount, &mut s.repeat_count),
        (Field::RepeatAngle, &mut s.repeat_angle),
        (Field::InsetBy, &mut s.inset_by),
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
        (Field::PatternName, &mut s.pattern_name),
        (Field::SizeName, &mut s.size_name),
        (Field::EntryName, &mut s.entry_name),
        (Field::EntryW, &mut s.entry_w),
        (Field::EntryH, &mut s.entry_h),
    ] {
        *v = e.form(f).into();
    }
    s.measure_dir = e.measure_dir as i32;
    s.settings_tab = e.set_tab as i32;
    let rule = &e.set.rule;
    let spot = |c: i32| e.color_choices().iter().position(|x| *x == c).unwrap_or(0) as i32;
    s.half = e.knife == Work::Half;
    [s.out_cut, s.out_half, s.out_pen] = e.set.works;
    s.rule_by = By::ALL.iter().position(|b| *b == rule.by).unwrap_or(0) as i32;
    [s.rule_color_cut, s.rule_color_half, s.rule_color_pen] = rule.colors.map(spot);
    s.rule_keep = rule.keep;
    s.rule_marks = rule.pen_marks;
    let name = |l: Layer| rule.name(l);
    let colors = rule.colors.map(color_name);
    s.rule_text = match rule.by {
        By::Layer => format!(
            "レイヤー名で分けます（{}・{}・{} など）。{}",
            name(Layer::Outer),
            name(Layer::Half),
            name(Layer::Pen),
            if rule.keep {
                "取り込んだ線は、元のレイヤー名のまま出します。"
            } else {
                ""
            }
        ),
        By::Color => format!("色で分けます（{}）。", colors.join("・")),
        By::Files => "ファイルを分けます（後ろに _CUT・_HALF・_PEN）。".into(),
    }
    .into();
    s.entry_picked = e.entry_pick.is_some();
    s.sheet_choice = e
        .set
        .sheets
        .iter()
        .position(|p| (p.w, p.h) == e.doc.sheet)
        .unwrap_or(e.set.sheets.len()) as i32;
    let (dxf_default, pdf_default) = e.default_words();
    s.dxf_default = dxf_default.into();
    s.pdf_default = pdf_default.into();
    s.pattern_path = e.pattern_dir.display().to_string().into();
    s.pattern_custom = !e.set.pattern_dir.as_os_str().is_empty();
    if e.pattern_gone {
        s.pattern_note = e.not_found().into();
    }
    s.pattern_picked = e.pattern_index().is_some();
    if e.patterns.dropped > 0 {
        s.pattern_note = format!(
            "一覧は {} 件までです。あと {} 件は出していません。",
            katagami_core::pattern::MAX_FILES,
            e.patterns.dropped
        )
        .into();
    }

    if e.step == Step::Correct {
        let used = if e.tool == Tool::Tilt {
            None
        } else {
            e.look_of_image().map(|l| l.1)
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
            s.silhouette = i.silhouette.is_some();
            let b = i.silhouette.as_ref().unwrap_or(&i.bin);
            binarize_state(&mut s, b, used);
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

    if e.recog.is_some() {
        recog_state(e, &mut s);
    }

    let text = e.text().and_then(|p| p.text.clone());
    s.text_selected = text.is_some();
    s.text_body = text
        .as_ref()
        .map_or_else(|| e.form(Field::TextBody), |t| t.body.clone())
        .into();
    s.text_height = match text {
        Some(t) => show(t.height),
        None => match e.form(Field::TextHeight) {
            h if h.is_empty() => show(katagami_core::text::DEFAULT_HEIGHT),
            h => h,
        },
    }
    .into();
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
        s.has_picture = d.picture(p).is_some();
        s.is_crop = !p.crop.is_empty();
        s.rot = show(p.rot).into();
        s.own = p.own.is_some();
        s.decided = d.decided(p);
        if let Some((w, h)) = d.frame_size(p) {
            s.width = show(w).into();
            s.height = show(h).into();
        }
        let size = if e.step == Step::Arrange {
            d.frame_size(p)
        } else {
            d.size(p)
        };
        if let Some((w, h)) = size {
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
        s.point_count = e.points.len() as i32;
        s.line_total = p.lines.len() as i32;
        let picked: Vec<_> = e.lines.iter().filter_map(|l| p.line(*l)).collect();
        s.line_open = !picked.is_empty() && picked.iter().all(|l| !l.path.closed);
        let mut works = picked.iter().map(|l| l.kind.work());
        let first = works.next();
        s.line_work = match first {
            Some(w) if works.all(|x| x == w) => {
                Work::ALL.iter().position(|x| *x == w).unwrap_or(0) as i32
            }
            _ => -1,
        };
        s.line_slit = s.line_open && picked.iter().all(|l| l.kind == LineKind::Slit);
        if let [l] = e.lines[..]
            && let Some(line) = p.line(l)
        {
            if let Some((w, h)) = d.line_size(p.id, l) {
                s.line_w = show(w).into();
                s.line_h = show(h).into();
            }
            let kind = match line.kind {
                LineKind::Outer => "外形",
                LineKind::Hole => "穴",
                LineKind::Slit => "切り込み",
                LineKind::Half => "ハーフカット",
                LineKind::Pen => "ペン線",
            };
            let used = match line.kind.work() {
                _ if !line.on => "・使わない線",
                Work::Cut => "・カット線",
                _ => "",
            };
            let shut = if line.kind == LineKind::Slit || line.kind.work() != Work::Cut {
                let long = line.path.transform(&d.to_local(p), 1e-3).length();
                format!("・長さ {} mm", show(long))
            } else if line.path.closed {
                String::new()
            } else {
                "・閉じていない".into()
            };
            let layer = line.layer.as_ref().filter(|_| e.set.rule.keep);
            let layer = layer.map_or(String::new(), |n| format!("・レイヤー {n}"));
            s.line_info = format!("{kind}{used}{shut}・点 {} 個{layer}", line.path.v.len()).into();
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
    s.measure_stage = e.measure_stage();
    s.scale_open = e.doc.parts.iter().any(|p| !p.origin && !e.doc.decided(p));
    if let [a, b] = e.measure[..] {
        s.measure_ready = true;
        s.measure_now = if e.part().is_none_or(|p| e.doc.decided(p)) {
            let v = b - a;
            let (x, y) = (show(v.x.abs()), show(v.y.abs()));
            format!("2 点の間 {} mm（横 {x}、縦 {y}）", show(a.dist(b)))
        } else if e.step == Step::Arrange {
            "縮尺がまだ決まっていません。実寸を入れてください。".into()
        } else {
            "縮尺がまだ決まっていません。「切り抜き・配置」で実寸を入れると、距離が出ます。".into()
        }
        .into();
    }

    let paper = e.split_paper();
    let choice = e.paper_choice();
    s.paper_choice = e
        .paper_choices()
        .iter()
        .position(|c| *c == choice)
        .unwrap_or_default() as i32;
    s.paper_auto = choice == "自動";
    s.size_registered = e.set.sizes.iter().any(|x| x.name == choice);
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
    if e.printing() {
        print_state(e, &mut s);
    } else if e.step == Step::Output && !e.dragging() {
        let job = e.job();
        s.blocked = job.blocked();
        let stop = job.issues.iter().filter(|i| i.level == Level::Stop).count();
        s.issue_title = issue_title(stop, job.issues.len() - stop).into();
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
                s.pdf_inner = e.pdf_inner;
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
        Dialog::DxfSort => {
            if let Some(x) = &e.sorting {
                s.sort_by = By::ALL.iter().position(|b| *b == x.by).unwrap_or(0) as i32;
                s.sort_learn = x.learn;
                s.dialog_text = format!(
                    "「{}」の線 {} 本を、どの道具の線にするか選んでください。",
                    x.name,
                    x.drawing.found.len()
                )
                .into();
            }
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
        Dialog::PatternOverwrite => {
            if let Some(Pending::Overwrite { name, .. }) = &e.pending {
                s.dialog_text = format!("「{name}」を、今の形で上書きしますか。").into();
            }
        }
        Dialog::Confirm => {
            // 何をする前の確かめかで、言葉を変える
            let (text, save, discard, stop) = if matches!(e.then, Some(Then::Quit)) {
                (
                    "保存していない作業があります。保存しないで閉じると、失われます。",
                    "保存して閉じる",
                    "保存しないで閉じる",
                    "閉じるのをやめる",
                )
            } else {
                (
                    "保存していない作業があります。保存しないで開くと、今の作業は失われます。",
                    "保存して開く",
                    "保存しないで開く",
                    "開くのをやめる",
                )
            };
            s.dialog_text = text.into();
            s.confirm_save = save.into();
            s.confirm_discard = discard.into();
            s.confirm_stop = stop.into();
        }
        Dialog::SettingsEntry => {
            if let Some(Pending::Entry { size, .. }) = &e.pending {
                s.dialog_text = format!(
                    "「{}」を、{} × {} mm で上書きしますか。",
                    size.name,
                    show(size.w),
                    show(size.h)
                )
                .into();
            }
        }
        Dialog::SizeOverwrite => {
            if let Some(Pending::Size(p)) = &e.pending {
                s.dialog_text = format!(
                    "大きさ「{}」を、{} × {} mm に上書きしますか。",
                    p.name,
                    show(p.w),
                    show(p.h)
                )
                .into();
            }
        }
        Dialog::PatternDelete => {
            if let Some(Pending::Delete(file)) = &e.pending {
                let name = file.file_stem().unwrap_or_default().to_string_lossy();
                s.dialog_text =
                    format!("「{name}」のファイルをごみ箱へ移します。元に戻すときは、ごみ箱から戻してください。").into();
            }
        }
        Dialog::Restore => {
            s.dialog_text = format!(
                "前に正しく終わらなかった作業が {} 件あります。いちばん新しいものを開きますか。",
                e.left_over.len()
            )
            .into();
        }
        Dialog::About => {
            s.update_text = e.update.text().into();
            s.update_busy = e.update == Check::Busy;
            s.update_newer = matches!(e.update, Check::Newer(_));
        }
        _ => {}
    }
    debug_assert!(e.square < SQUARES.len());
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use katagami_core::store::Settings;

    #[test]
    fn 案内は_縮尺を決めてから認識する順に出る() {
        let mut e = Editor::new(Settings::default());
        e.resize(1200, 800);
        let png = katagami_core::store::to_png(8, 8, &[255; 256]).unwrap();
        e.import_bytes("型紙.png", png).unwrap();
        e.go(Step::Arrange);
        assert!(hint(&e).contains("実寸を入れる"), "{}", hint(&e));
        for step in [Step::Shape, Step::Output] {
            e.go(step);
            assert_eq!(hint(&e), "「切り抜き・配置」で、縮尺を決める");
        }
        e.go(Step::Arrange);
        e.set(Field::Width, 0, "100");
        assert!(hint(&e).contains("「カット線」へ"), "{}", hint(&e));
        e.go(Step::Shape);
        assert_eq!(hint(&e), "「外形を認識…」を押す");
    }
}
