//! 編集の中身。画面の部品には触れないので、テストから直接動かせる。

use crate::{Cmd, Dialog, Field, Out, Step, Tool, update};

mod config;
mod guide;
mod lines;

mod paper;
mod pattern;
mod recognize;
pub use recognize::{BUSY, Recog, recog_allows};
mod sizes;
mod texts;
mod works;
pub use guide::{Guide, is_guide, tips};
use katagami_core::cut::{self, Joint, Split};
use katagami_core::doc::{
    Clip, CutLine, Doc, Finish, Id, Image, Label, Line, LineKind, Part, ScaleBy,
};
use katagami_core::geom::{Affine, Path, Pt, Rect, pt};
use katagami_core::output::{self, Job, Options};
use katagami_core::photo::{Lens, Tilt, order_corners};
use katagami_core::raster::{Binarize, Field as Bits, Picture, Stroke};
use katagami_core::rule::Work;
use katagami_core::store::{self, Settings};
use katagami_core::text::{self, Text, TextKind};
use katagami_core::view::View;
use katagami_core::{dxf, fit, input, pdf, photo};
pub use paper::{PrintView, paper_name};
pub use pattern::Pending;
use std::collections::HashMap;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
pub use works::Sorting;

/// 出力の画面で、部品や線を変えようとしたときの知らせ
const FIXED: &str =
    "出力の画面では部品は変わりません。「切り抜き・配置」「ペン線」「カット線」で直してください。";

/// 画像・部品・線を変える命令。出力の画面では受け付けない。
fn changes_shapes(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Delete
            | Cmd::TextPut
            | Cmd::PlaceSource
            | Cmd::DeleteSource
            | Cmd::Auto
            | Cmd::Invert
            | Cmd::Flatten
            | Cmd::ClearStrokes
            | Cmd::Silhouette
            | Cmd::TiltApply
            | Cmd::TiltClear
            | Cmd::Duplicate
            | Cmd::FlipX
            | Cmd::FlipY
            | Cmd::FlipCopy
            | Cmd::TurnLeft
            | Cmd::TurnRight
            | Cmd::Arrange
            | Cmd::AlignLeft
            | Cmd::AlignCenter
            | Cmd::AlignRight
            | Cmd::AlignTop
            | Cmd::AlignMiddle
            | Cmd::AlignBottom
            | Cmd::FrameToLine
            | Cmd::Trace
            | Cmd::TraceAll
            | Cmd::Holes
            | Cmd::Round
            | Cmd::FollowGlobal
            | Cmd::MeasureAll
            | Cmd::MeasureSource
            | Cmd::MeasurePart
            | Cmd::LineOn
            | Cmd::LineOff
            | Cmd::LineKind
            | Cmd::LineWork
            | Cmd::Inset
            | Cmd::LinesClear
            | Cmd::Straighten
            | Cmd::PatternAdd
            | Cmd::PatternOverwrite
            | Cmd::PatternPlace
            | Cmd::PatternRemove
            | Cmd::PatternRemoveYes
            | Cmd::Smooth
            | Cmd::Tidy
            | Cmd::PutRect
            | Cmd::PutCircle
            | Cmd::PutLine
            | Cmd::Perforate
            | Cmd::Repeat
            | Cmd::LabelDirection
            | Cmd::LabelOutput
    )
}

fn erased_note(parts: usize) -> String {
    format!(
        "大きさを変えたので、{parts} 個の部品のカット線を消しました。「カット線」で作り直してください。"
    )
}

/// つかめる距離 (画面の画素)
const REACH: f64 = 9.0;
const UNDO_MAX: usize = 200;
pub const PAPERS: [(&str, f64, f64); 5] = [
    ("A4 横", 297.0, 210.0),
    ("A4 縦", 210.0, 297.0),
    ("A3 横", 420.0, 297.0),
    ("A3 縦", 297.0, 420.0),
    ("A2 横", 594.0, 420.0),
];
pub const SQUARES: [f64; 3] = [100.0, 500.0, 1000.0];
/// DXF に単位がないときに選んでもらう、1 単位の mm
pub const UNITS: [f64; 4] = [1.0, 10.0, 1000.0, 25.4];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Other,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Drag {
    None,
    Pan,
    /// 出力の画面で何もない場所を押した。動かせば画面の移動、動かさなければ選択を外す
    Blank,
    /// 部品の移動。始めの場所を覚えておく
    Move {
        from: Pt,
        start: Vec<(Id, Pt)>,
        on: bool,
    },
    Band {
        from: Pt,
        add: bool,
    },
    /// 点の移動。つかんだ場所とのずれを保つ
    Vertex {
        i: usize,
        off: Pt,
        on: bool,
    },
    Rotate {
        from: f64,
        rot: f64,
        on: bool,
    },
    Draw {
        from: Pt,
    },
    /// 直線と円弧の始点を押したところ。引いて離せば、そこが終点になる
    Span,
    Measure(usize),
    Corner(usize),
    Brush,
    Joint {
        x: bool,
        i: usize,
        on: bool,
    },
    /// 紙の移動。始めの場所を覚えておく
    Sheet {
        i: usize,
        from: Pt,
        start: Pt,
        on: bool,
    },
    /// 線の移動。`click` は、動かさずに離したときに 1 本だけ選ぶ線
    Lines {
        part: Id,
        from: Pt,
        start: lines::Held,
        click: Option<Id>,
        on: bool,
    },
    /// 線の大きさを、つまみで変える。`k` は今の横と縦の倍率
    Size {
        part: Id,
        hx: i8,
        hy: i8,
        rect: Rect,
        off: Pt,
        start: lines::Held,
        k: Pt,
        on: bool,
    },
    /// 文字の大きさを、角のつまみで変える
    Grow {
        part: Id,
        /// 動かさない角と、つかんだ角 (シートの上)
        anchor: Pt,
        corner: Pt,
        off: Pt,
        /// 始めの中心と高さ
        pos: Pt,
        height: f64,
        on: bool,
    },
    /// 「囲んで消す」の四角と、掛かっている線
    Sweep {
        from: Pt,
        hit: Arc<Vec<(Id, Id)>>,
    },
}

pub struct PdfOpen {
    pub name: String,
    pub bytes: Arc<Vec<u8>>,
    pub pages: Vec<pdf::PageInfo>,
    pub page: usize,
    /// 図面の縮尺を使って実寸にするか
    pub real: bool,
}

/// 確かめの小窓で「続ける」を選んだときにすること。
#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    Open(Option<PathBuf>),
    Quit,
}

/// シルエットにした画像。(画像の番号、元の画像、設定、白黒の絵、使ったしきい値)
type Look = (Id, Arc<Picture>, Binarize, Arc<Picture>, u8);
type CutKey = (usize, Finish, (f64, f64), Pt);
/// 鍵の番地が使い回されないように、もとの線の写しも持つ (paper::Contents と同じ理由)
type CutCache = (CutKey, Arc<Vec<Line>>, Arc<Vec<CutLine>>);

/// 部品ごとの、分割した結果
pub type Splits = Vec<(Id, Result<cut::Pieces, String>)>;

pub type Trash = std::rc::Rc<dyn Fn(&FilePath) -> Result<(), String>>;

fn default_trash() -> Trash {
    // テストでは、差し替え忘れても本物のごみ箱に触らない
    #[cfg(test)]
    return std::rc::Rc::new(|_: &FilePath| Err("テストでは、ごみ箱に移しません。".into()));
    #[cfg(not(test))]
    std::rc::Rc::new(|f: &FilePath| crate::trash::move_to_trash(f))
}

/// 測る線の向き
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dir {
    #[default]
    Free,
    Flat,
    Upright,
    Slant,
}

/// `o` から測るときの 2 点目。`dir` の向きの線の上で、`q` にいちばん近い所。
/// `dir` が自由で `shift` を押していれば、水平・垂直・45 度のいちばん近い向きにする。
fn aimed(o: Pt, q: Pt, dir: Dir, shift: bool) -> Pt {
    let d = q - o;
    let dir = match dir {
        Dir::Free if shift => {
            let angle = d.y.abs().atan2(d.x.abs()).to_degrees();
            match angle {
                a if a < 22.5 => Dir::Flat,
                a if a > 67.5 => Dir::Upright,
                _ => Dir::Slant,
            }
        }
        dir => dir,
    };
    match dir {
        Dir::Free => q,
        Dir::Flat => pt(q.x, o.y),
        Dir::Upright => pt(o.x, q.y),
        Dir::Slant => {
            let t = (d.x.abs() + d.y.abs()) / 2.0;
            o + pt(t.copysign(d.x), t.copysign(d.y))
        }
    }
}

pub struct Editor {
    /// 設定画面で開いている項目と、選んでいる登録
    pub set_tab: usize,
    pub entry_pick: Option<usize>,
    pub measure_dir: Dir,
    /// 2 点目の (向きをそろえた後、指した所)。向きを選び直すときは、指した所からそろえる
    measure_raw: Option<(Pt, Pt)>,
    /// 認識し直すと手直しが消えるので、確かめている部品
    trace_ask: Vec<Id>,
    /// ソフトと同じ場所の、パターンのフォルダ
    pub pattern_home: PathBuf,
    pub doc: Doc,
    pub set: Settings,
    /// 設定を変えたので、保存が要る
    pub set_dirty: bool,
    pub guide: Guide,
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    merge: Option<(Field, Instant)>,
    /// 作業の中身を変えるたびに増える
    pub rev: u64,
    pub saved: u64,
    pub path: Option<PathBuf>,

    pub step: Step,
    /// 「点検・出力」で出すもの
    pub out: Out,
    pub tool: Tool,
    pub dialog: Dialog,
    pub then: Option<Then>,
    /// 確かめの後で開く作業と一緒に選んだ、ほかのファイルの数
    pub others: usize,
    pub left_over: Vec<PathBuf>,
    pub pdf: Option<PdfOpen>,
    /// PDF の中の線も取り込むか。起動の間だけ覚える
    pub pdf_inner: bool,
    pub waiting_dxf: Option<(String, Vec<u8>)>,
    /// 線の振り分けを尋ねている DXF
    pub sorting: Option<Sorting>,
    /// カット線の画面で書く線の道具。カットかハーフカット
    pub knife: Work,
    pub lens_result: Option<Result<Lens, String>>,
    /// 最新版の確かめ
    pub update: update::Check,

    pub source: Option<Id>,
    pub parts: Vec<Id>,
    pub lines: Vec<Id>,
    pub points: Vec<usize>,
    /// パターンを置くフォルダ。空なら使えない
    pub pattern_dir: PathBuf,
    pub patterns: katagami_core::pattern::List,
    /// 一覧と同じ順の、見本の絵 (SVG の書き方。100×100 の枠)
    pub pattern_thumbs: Vec<String>,
    pattern_sel: Option<PathBuf>,
    patterns_listed: bool,
    /// 保存先がなくなっていた。画面を描くたびにフォルダを見に行くと、外れた共有フォルダで固まる
    pub pattern_gone: bool,
    pub pending: Option<pattern::Pending>,
    /// ファイルをごみ箱へ移す。テストでは差し替える
    pub trash: Trash,
    pub draft: Vec<Pt>,
    /// 直線・円弧・折れ線の、次に置く点。近くの線に吸い付けた後
    pub aim: Pt,
    pub measure: Vec<Pt>,
    /// 今の 2 点の実寸を欄に入れたか / その値で寸法を決めたか。案内の段階に使う
    measure_typed: bool,
    measure_done: bool,
    pub corners: Vec<Pt>,
    pub hover: Pt,
    pub only_selected: bool,
    pub square: usize,
    pub square_adjust: bool,
    form: Vec<(Field, String)>,

    pub sheet_view: View,
    pub image_view: View,
    pub size: (u32, u32),
    /// 使う人が動かすまでは、窓の大きさに合わせて全体を表示し続ける
    pub auto_fit: bool,
    drag: Drag,
    last: Pt,
    /// 写し取った部品
    clip: Option<Clip>,
    /// 押した場所 (画面)
    pressed: Pt,
    last_down: Option<(Instant, Pt)>,

    pub message: String,
    pub alert: bool,
    looks: Vec<Look>,
    /// 外形の認識の画面の下書き
    pub recog: Option<Box<Recog>>,
    cuts: HashMap<Id, CutCache>,
    job: Option<Arc<Job>>,
    split: Option<Arc<Splits>>,
    /// 選んでいる紙 (PDF の画面)
    pub sheet: Option<usize>,
    contents: Option<paper::Contents>,
    arranged: Option<paper::Arranged>,
    print_view: Option<Arc<PrintView>>,
}

fn stem(name: &str) -> String {
    FilePath::new(name)
        .file_stem()
        .map_or(name.into(), |s| s.to_string_lossy().into_owned())
}

impl Editor {
    /// 新しい作業。決めてある初期値から始める。
    pub fn new(mut set: Settings) -> Editor {
        set.start_new();
        Editor::keep(set)
    }
    /// 今の設定のまま作る。作業を開くときに使う。
    fn keep(set: Settings) -> Editor {
        let mut doc = Doc::new(set.sheet);
        doc.print = set.pdf_default.clone().unwrap_or_default();
        let only_selected = set.dxf_default.as_ref().is_some_and(|d| d.only_selected);
        let pattern_dir = set.pattern_dir.clone();
        Editor {
            set_tab: 0,
            entry_pick: None,
            measure_dir: Dir::Free,
            measure_raw: None,
            trace_ask: Vec::new(),
            pattern_home: PathBuf::new(),
            doc,
            set,
            set_dirty: false,
            guide: Guide::default(),
            undo: vec![],
            redo: vec![],
            merge: None,
            rev: 0,
            saved: 0,
            path: None,
            step: Step::Import,
            out: Out::Dxf,
            tool: Tool::Select,
            dialog: Dialog::None,
            then: None,
            others: 0,
            left_over: vec![],
            pdf: None,
            pdf_inner: false,
            waiting_dxf: None,
            sorting: None,
            knife: Work::Cut,
            lens_result: None,
            update: Default::default(),
            source: None,
            parts: vec![],
            lines: vec![],
            points: Vec::new(),
            pattern_dir,
            patterns: Default::default(),
            pattern_thumbs: Vec::new(),
            pattern_sel: None,
            patterns_listed: false,
            pattern_gone: false,
            pending: None,
            trash: default_trash(),
            draft: vec![],
            aim: pt(0.0, 0.0),
            measure: vec![],
            measure_typed: false,
            measure_done: false,
            corners: vec![],
            hover: pt(0.0, 0.0),
            only_selected,
            square: 0,
            square_adjust: false,
            form: [
                (Field::Brush, "20"),
                (Field::TiltW, "297"),
                (Field::TiltH, "210"),
                (Field::Smooth, "0.3"),
                (Field::Tidy, "0.3"),
                (Field::ShapeW, "100"),
                (Field::ShapeH, "100"),
                (Field::ShapeD, "50"),
                (Field::LineLen, "50"),
                (Field::LineAngle, "0"),
                (Field::DashCut, "5"),
                (Field::DashKeep, "2"),
                (Field::RepeatGap, "10"),
                (Field::InsetBy, "10"),
                (Field::RepeatCount, "10"),
                (Field::RepeatAngle, "0"),
                (Field::Cols, "2"),
                (Field::Rows, "1"),
                (Field::WantW, "100"),
                (Field::WantH, "100"),
                (Field::PdfRatio, "1:1"),
                (Field::PdfDpi, "300"),
            ]
            .map(|(f, v)| (f, v.to_string()))
            .to_vec(),
            sheet_view: View::default(),
            image_view: View::default(),
            size: (0, 0),
            auto_fit: true,
            drag: Drag::None,
            clip: None,
            last: pt(0.0, 0.0),
            pressed: pt(0.0, 0.0),
            last_down: None,
            message: String::new(),
            alert: false,
            looks: vec![],
            recog: None,
            cuts: HashMap::new(),
            job: None,
            split: None,
            sheet: None,
            contents: None,
            arranged: None,
            print_view: None,
        }
    }

    // ---- 知らせ ----

    pub fn say(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.alert = false;
    }
    pub fn warn(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.alert = true;
    }

    // ---- 元に戻す ----

    fn remember(&mut self, before: Doc) {
        self.undo.push(before);
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.touched();
    }
    fn touched(&mut self) {
        self.rev += 1;
        self.stale();
    }
    /// 点検と分割を計算し直す。
    fn stale(&mut self) {
        self.job = None;
        self.split = None;
    }
    /// 作業を書き換える。失敗したら元のままにして、理由を知らせる。
    fn edit<T>(&mut self, f: impl FnOnce(&mut Doc) -> Result<T, String>) -> Option<T> {
        self.let_go();
        let before = self.doc.clone();
        self.merge = None;
        // 保存できない作業になる操作は、その場で断る。後で保存のときに困らないようにする
        let done = f(&mut self.doc).and_then(|v| {
            // 文字の部品を合わせるのは、ここと、引いている間の `moved` だけ
            self.doc.follow(&before);
            self.doc.check().map(|_| v)
        });
        match done {
            Ok(v) => {
                self.remember(before);
                Some(v)
            }
            Err(e) => {
                self.doc = before;
                self.warn(e);
                None
            }
        }
    }
    /// 縮尺を変える操作。線を消したら、その線を選んだままにしない。
    fn rescale<T>(&mut self, f: impl FnOnce(&mut Doc) -> Result<T, String>) -> Option<(T, usize)> {
        let done = self.edit(|d| d.rescale(f))?;
        if done.1 > 0 {
            self.lines.clear();
            self.points.clear();
        }
        Some(done)
    }
    /// 線を消したときは、それを先に知らせる。下の欄は 1 行で、長いと後ろが切れる。
    fn say_sized(&mut self, erased: usize, done: &str) {
        if erased > 0 {
            self.say(erased_note(erased));
        } else {
            self.say(done);
        }
    }
    /// つかんでいる点・紙・つなぎ目を放す。引いている間にキーで番号がずれると、別の物が動く。
    fn let_go(&mut self) {
        self.settle();
        if matches!(
            self.drag,
            Drag::Vertex { .. }
                | Drag::Sheet { .. }
                | Drag::Joint { .. }
                | Drag::Lines { .. }
                | Drag::Size { .. }
                | Drag::Grow { .. }
                | Drag::Sweep { .. }
        ) {
            self.drag = Drag::None;
        }
    }
    /// 大きさを変えている途中の粗い形を、細かく作り直す。
    fn settle(&mut self) {
        if let Drag::Size {
            part,
            hx,
            hy,
            rect,
            start,
            k,
            on: true,
            ..
        } = self.drag.clone()
        {
            self.size_lines(part, (hx, hy), rect, &start, k, 1e-3);
            self.touched();
        }
    }
    /// スライダーのように続けて変わる物は、元に戻すときに 1 回にまとめる。
    fn edit_run(&mut self, key: Field, f: impl FnOnce(&mut Doc)) {
        let now = Instant::now();
        let same = self
            .merge
            .is_some_and(|(k, t)| k == key && now - t < Duration::from_secs(2));
        if same {
            let before = self.doc.clone();
            f(&mut self.doc);
            self.doc.follow(&before);
            if let Err(e) = self.doc.check() {
                self.doc = before;
                self.warn(e);
            }
            self.touched();
        } else {
            self.edit(|d| {
                f(d);
                Ok(())
            });
        }
        self.merge = Some((key, now));
    }
    fn swap_history(&mut self, back: bool) {
        let from = if back { &mut self.undo } else { &mut self.redo };
        let Some(d) = from.pop() else { return };
        self.points.clear();
        self.measure_done = false;
        let now = std::mem::replace(&mut self.doc, d);
        if back {
            self.redo.push(now)
        } else {
            self.undo.push(now)
        }
        self.merge = None;
        self.drag = Drag::None;
        self.draft.clear();
        self.touched();
        self.clean();
        self.say(if back {
            "元に戻しました。"
        } else {
            "やり直しました。"
        });
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    /// なくなった物を、選んだ状態から外す。
    fn clean(&mut self) {
        let d = &self.doc;
        self.parts.retain(|p| d.part(*p).is_some());
        self.source = self.source.filter(|s| d.source(*s).is_some());
        self.sheet = self.sheet.filter(|i| *i < d.print.sheets.len());
        let lines: Vec<Id> = self
            .parts
            .first()
            .and_then(|p| d.part(*p))
            .map(|p| p.lines.iter().map(|l| l.id).collect())
            .unwrap_or_default();
        self.lines.retain(|l| lines.contains(l));
        let points = self.line().map_or(0, |l| l.v.len());
        self.points.retain(|i| *i < points);
        self.cuts.retain(|k, _| d.part(*k).is_some());
    }

    // ---- 選んでいる物 ----

    pub fn part(&self) -> Option<&Part> {
        self.doc.part(*self.parts.first()?)
    }
    fn part_id(&self) -> Result<Id, String> {
        self.parts
            .first()
            .copied()
            .ok_or("先に部品を選んでください。".into())
    }
    /// 補正の対象にする画像。
    pub fn image_id(&self) -> Option<Id> {
        let ok = |id: &Id| self.doc.source(*id).is_some_and(|s| s.image.is_some());
        self.source
            .filter(ok)
            .or_else(|| self.part().map(|p| p.source).filter(ok))
    }
    pub fn image(&self) -> Option<&Image> {
        self.doc.source(self.image_id()?)?.image.as_ref()
    }
    fn line(&self) -> Option<&Path> {
        Some(&self.part()?.line(*self.lines.first()?)?.path)
    }
    pub fn select(&mut self, part: Id, add: bool) {
        if add {
            if self.parts.contains(&part) {
                self.parts.retain(|p| *p != part);
            } else {
                self.parts.push(part);
            }
        } else if self.parts != [part] {
            self.parts = vec![part];
        }
        self.source = self.doc.part(part).map(|p| p.source);
        self.lines.clear();
        self.points.clear();
        if self.only_selected {
            self.stale();
        }
        self.sync_print();
    }

    // ---- 見え方 ----

    /// 「補正」では、作業シートではなく画像 1 枚を表示する。
    pub fn in_image(&self) -> bool {
        self.step == Step::Correct && self.image().is_some()
    }
    pub fn view(&self) -> View {
        if let Some(r) = &self.recog {
            r.view
        } else if self.in_image() {
            self.image_view
        } else {
            self.sheet_view
        }
    }
    fn view_mut(&mut self) -> &mut View {
        let image = self.in_image();
        match &mut self.recog {
            Some(r) => &mut r.view,
            None if image => &mut self.image_view,
            None => &mut self.sheet_view,
        }
    }
    /// 「補正」で見せる画像。四隅を選ぶ間は、傾きを直す前の画像。
    pub fn shown(&mut self) -> Option<Arc<Picture>> {
        if self.tool == Tool::Tilt {
            self.image()?.flat.clone()
        } else {
            Some(self.look(self.image_id()?)?.0)
        }
    }
    fn whole(&self) -> Rect {
        if let Some(r) = self.recog_area() {
            return r.grow((r.w() + r.h()) * 0.02);
        }
        if self.in_image()
            && let Some(i) = self.image()
            && let Some(p) = if self.tool == Tool::Tilt {
                i.flat.as_ref()
            } else {
                i.pic.as_ref()
            }
        {
            return p.bounds();
        }
        // PDF の画面では、紙と部品が入る範囲
        if self.printing() {
            let papers = self.doc.print.sheets.iter();
            let parts = self.doc.parts.iter().filter(|p| !p.origin);
            if let Some(r) = papers
                .map(|s| self.paper_rect(s.rect()))
                .chain(parts.filter_map(|p| self.doc.bounds(p)))
                .reduce(Rect::union)
            {
                return r;
            }
        }
        let sheet = Rect::new(pt(0.0, 0.0), pt(self.doc.sheet.0, self.doc.sheet.1));
        self.doc
            .parts
            .iter()
            .filter_map(|p| self.doc.bounds(p))
            .fold(sheet, Rect::union)
    }
    pub fn fit(&mut self) {
        *self.view_mut() = View::fit(self.size, self.whole());
        self.auto_fit = true;
    }
    fn fit_selected(&mut self) {
        let line = self.lines.first().and_then(|l| {
            let p = self.part()?;
            p.line(*l)?
                .path
                .transform(&self.doc.to_sheet(p), 0.05)
                .bounds()
        });
        let all = self
            .parts
            .iter()
            .filter_map(|p| self.doc.bounds(self.doc.part(*p)?))
            .reduce(Rect::union);
        match line.or(all).filter(|_| !self.in_image()) {
            Some(r) => {
                self.sheet_view = View::fit(self.size, r.grow((r.w() + r.h()) * 0.02));
                self.auto_fit = false;
            }
            None => self.fit(),
        }
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        self.size = (w, h);
        if self.auto_fit {
            self.fit();
        }
    }
    pub fn wheel(&mut self, at: Pt, delta: f64) {
        self.view_mut().zoom_at(at, 1.0025f64.powf(delta));
        self.auto_fit = false;
    }
    pub fn go(&mut self, step: Step) {
        if self.recog.is_some() {
            return self.warn(BUSY);
        }
        let was = self.in_image();
        self.step = step;
        self.pick(first_tool(step));
        self.keep_touched();
        if was != self.in_image() {
            self.fit();
        }
        self.sync_print();
        self.sync_patterns();
    }
    pub fn pick(&mut self, tool: Tool) {
        if let Some(r) = &mut self.recog {
            if matches!(tool, Tool::Paint | Tool::Erase | Tool::Select) {
                // 塗った結果が分かるように、白黒で見せる
                r.mask |= tool != Tool::Select;
                self.tool = tool;
                self.draft.clear();
                self.drag = Drag::None;
            } else {
                self.warn(BUSY);
            }
            return;
        }
        let tilt = self.tool == Tool::Tilt || tool == Tool::Tilt;
        self.let_go();
        self.tool = tool;
        self.draft.clear();
        self.points.clear();
        self.drag = Drag::None;
        if tool == Tool::Sweep {
            self.lines.clear();
        }
        if tool != Tool::Measure {
            self.measure.clear();
            self.measure_typed = false;
            self.measure_done = false;
        } else if self.measure.is_empty() {
            self.recall_measure();
        }
        if tool == Tool::Tilt {
            let old = self.image().and_then(|i| i.tilt);
            self.corners = old.map(|t| t.corners.to_vec()).unwrap_or_default();
            if let Some(t) = old {
                self.put(Field::TiltW, input::show(t.w_mm));
                self.put(Field::TiltH, input::show(t.h_mm));
            }
        }
        if tilt && self.in_image() {
            self.fit();
        }
    }
    /// 前に 2 点で縮尺を決めた画像なら、その 2 点を出して動かせるようにする。
    fn recall_measure(&mut self) {
        let Some(p) = self.part() else { return };
        if let Some(ScaleBy::TwoPoints { a, b, mm }) =
            self.doc.source(p.source).map(|s| s.by.clone())
            && p.own.is_none()
        {
            let m = self.doc.to_sheet(p);
            self.measure = vec![m.apply(a), m.apply(b)];
            self.put(Field::Measure, input::show(mm));
            self.measure_done = true;
        }
    }

    /// 「切り抜き・配置」で 2 点を測るときの、次にすること。
    /// 0: 案内なし / 1: 2 点を選ぶ / 2: 実寸を入れる / 3: ボタンで合わせる / 4: 決まった。次の手順へ
    pub fn measure_stage(&self) -> i32 {
        if self.step != Step::Arrange || self.tool != Tool::Measure {
            0
        } else if self.measure_done {
            4
        } else if self.measure.len() < 2 {
            1
        } else if self.measure_typed {
            3
        } else {
            2
        }
    }

    // ---- 欄に入れた値 ----

    pub fn form(&self, f: Field) -> String {
        self.form
            .iter()
            .find(|x| x.0 == f)
            .map(|x| x.1.clone())
            .unwrap_or_default()
    }
    pub fn put(&mut self, f: Field, v: impl Into<String>) {
        self.form.retain(|x| x.0 != f);
        self.form.push((f, v.into()));
    }
    fn mm(&self, f: Field) -> Result<f64, String> {
        input::mm(&self.form(f))
    }
    /// 角度 (度)。0 は右向き、90 は上向き。
    fn angle(&self, f: Field) -> Result<f64, String> {
        input::number(&self.form(f))
    }
    /// 0 より大きい長さ。
    fn size_of(&self, f: Field, what: &str) -> Result<f64, String> {
        match self.mm(f)? {
            v if v > 0.0 => Ok(v),
            _ => Err(format!("{what}は、0 より大きい値にしてください。")),
        }
    }

    // ---- 読み込み ----

    /// ファイルを 1 つ取り込む。作業ファイルは呼び出し側で扱う。
    pub fn import(&mut self, path: &FilePath) -> Result<(), String> {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(path).map_err(|e| {
            let why = match e.kind() {
                std::io::ErrorKind::NotFound => "ファイルが見つかりません。",
                std::io::ErrorKind::PermissionDenied => {
                    "読む権限がないか、ほかのソフトで開いています。"
                }
                _ => "フォルダではなくファイルを選んでいるか、確かめてください。",
            };
            format!("「{name}」を開けませんでした。{why}")
        })?;
        self.import_bytes(&name, bytes)
            .map_err(|e| format!("「{name}」を開けませんでした。{e}"))
    }

    pub fn import_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        let ext = FilePath::new(name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if ext == "pdf" || bytes.starts_with(b"%PDF") {
            let pages = pdf::pages(&bytes)?;
            self.pdf = Some(PdfOpen {
                name: name.into(),
                bytes: Arc::new(bytes),
                pages,
                page: 0,
                real: true,
            });
            self.put(Field::PdfRatio, "1:1");
            self.dialog = Dialog::Pdf;
            Ok(())
        } else if ext == "dxf" {
            self.import_dxf(name, bytes, None)
        } else {
            let (pic, shot) = photo::open(&bytes)?;
            let known = shot.is_known();
            self.add_picture(
                &stem(name),
                Image::new(bytes, pic, shot, self.set.bin.clone()),
                None,
            )?;
            let more = if known && !self.set.lenses.is_empty() {
                "レンズ補正を使うときは「補正」で設定を選んでください。"
            } else {
                ""
            };
            self.say(format!("「{name}」を取り込みました。{more}"));
            Ok(())
        }
    }

    pub fn import_dxf(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
        unit: Option<f64>,
    ) -> Result<(), String> {
        match dxf::parse(&bytes, unit) {
            Ok(r) => self.sort_dxf(name, r),
            Err(dxf::DxfError::NoUnit) => {
                self.waiting_dxf = Some((name.into(), bytes));
                self.dialog = Dialog::DxfUnit;
                Ok(())
            }
            Err(dxf::DxfError::Broken(e)) => Err(e),
        }
    }

    fn add_picture(&mut self, name: &str, image: Image, mm: Option<f64>) -> Result<(), String> {
        let added = self.edit(|d| {
            let new = d.add_image(name, image, mm);
            d.fits()?;
            Ok(new)
        });
        // 足せなかった理由は edit が message に入れる。呼び出し側の「取り込みました」で消さない
        let Some((source, part)) = added else {
            return Err(std::mem::take(&mut self.message));
        };
        self.select(part, false);
        self.source = Some(source);
        self.after_import();
        Ok(())
    }
    fn after_import(&mut self) {
        if self.auto_fit {
            self.fit();
        }
    }

    /// 選んだ部品を写し取る。戻り値は、ほかのソフトへ貼るための画像 (形の外は透明)。
    pub fn copy(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
        let clip = self.doc.copy(&self.parts);
        if clip.is_empty() {
            return Err("先に、写したい部品を選んでください。".into());
        }
        let n = clip.len();
        self.clip = Some(clip);
        let image = self.parts.iter().find_map(|id| self.doc.cutout(*id));
        self.say(match (&image, n) {
            (None, _) => format!("部品を {n} 個コピーしました。Ctrl+V で貼り付けます。"),
            (_, 1) => "部品をコピーしました。Ctrl+V で貼り付けます。ほかのソフトへは、切り抜いた画像として貼れます。".into(),
            _ => format!("部品を {n} 個コピーしました。Ctrl+V で貼り付けます。ほかのソフトへは、最初の 1 個だけを画像として貼れます。"),
        });
        Ok(image)
    }
    pub fn has_clip(&self) -> bool {
        self.clip.is_some()
    }
    /// 出力の画面では、理由を返して部品を変えさせない。
    pub fn fixed(&self) -> Result<(), String> {
        if self.step == Step::Output {
            return Err(FIXED.into());
        }
        Ok(())
    }
    /// 写し取った部品を、画像・カット線・寸法ごと置く。
    pub fn paste_parts(&mut self) -> Result<(), String> {
        self.fixed()?;
        let clip = self.clip.clone().ok_or("先に部品をコピーしてください。")?;
        if matches!(self.step, Step::Import | Step::Correct) {
            self.go(Step::Arrange);
        }
        if let Some(new) = self.edit(|d| d.paste(&clip)) {
            self.say(format!("部品を {} 個貼り付けました。", new.len()));
            self.source = new
                .first()
                .and_then(|id| self.doc.part(*id))
                .map(|p| p.source)
                .filter(|s| self.doc.source(*s).is_some_and(|s| s.image.is_some()));
            self.parts = new;
            self.lines.clear();
            self.after_import();
        }
        Ok(())
    }

    pub fn paste(&mut self, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
        self.fixed()?;
        let pic =
            Picture::from_bytes(w, h, rgba).ok_or("貼り付けた画像の大きさが正しくありません。")?;
        let file = store::to_png(w, h, rgba)?;
        let n = self
            .doc
            .sources
            .iter()
            .filter(|s| s.name.starts_with("貼り付け"))
            .count()
            + 1;
        self.add_picture(
            &format!("貼り付け {n}"),
            Image::new(file, pic, Default::default(), self.set.bin.clone()),
            None,
        )?;
        self.say("貼り付けた画像を取り込みました。");
        Ok(())
    }

    /// PDF のページを取り込む。
    fn take_pdf(&mut self, cmd: Cmd) -> Result<(), String> {
        let ratio = input::ratio(&self.form(Field::PdfRatio))?;
        let p = self.pdf.as_ref().ok_or("PDF を開いていません。")?;
        let (bytes, page, real) = (p.bytes.clone(), p.page, p.real);
        let name = if p.pages.len() > 1 {
            format!("{} {}ページ", stem(&p.name), page + 1)
        } else {
            stem(&p.name)
        };
        match cmd {
            Cmd::PdfLines => {
                let r = pdf::lines(&bytes, page)?;
                let (all, texts) = (r.paths.len(), r.texts);
                let k = Affine::scale(ratio, ratio);
                // 破線は中心線や折り線のことが多いので、初めはカット線にしない
                let mut paths: Vec<(Path, bool)> = r
                    .paths
                    .into_iter()
                    .map(|(p, dashed)| (p.transform(&k, 0.005), p.closed && !dashed))
                    .collect();
                // 閉じた外形が 1 つもなければ、何も残らないので全部取り込む
                let mut none_closed = false;
                if !self.pdf_inner {
                    let shut: Vec<Path> =
                        paths.iter().filter(|p| p.1).map(|p| p.0.clone()).collect();
                    none_closed = shut.is_empty();
                    if !none_closed {
                        let inside = katagami_core::doc::inside_others(&shut);
                        paths = shut
                            .into_iter()
                            .zip(inside)
                            .filter(|p| !p.1)
                            .map(|p| (p.0, true))
                            .collect();
                    }
                }
                let count = paths.len();
                let id = self.edit(|d| {
                    d.add_lines(&name, paths, false)
                        .ok_or("このページには線がありません。".into())
                });
                let Some(id) = id else {
                    return Err(std::mem::take(&mut self.message));
                };
                self.select(id, false);
                let note = if texts > 0 {
                    "文字は取り込みません。"
                } else {
                    ""
                };
                if none_closed {
                    self.say(format!(
                        "閉じた外形がないので、線を全部（{count} 本）取り込みました。"
                    ));
                } else if count < all {
                    self.say(format!("中の線など {} 本は取り込みませんでした。要るときは「中の線も取り込む」を付けて開き直してください。", all - count));
                } else {
                    self.say(format!("線を {count} 本取り込みました。いちばん外の線だけをカット線にしました。{note}要る線は「カット線」で選べます。"));
                }
            }
            Cmd::PdfImages => {
                let list = pdf::images(&bytes, page)?;
                if list.is_empty() {
                    return Err("このページには、取り出せる画像がありません。「ページ全体を画像にする」を使ってください。".into());
                }
                let n = list.len();
                for (i, (pic, mm)) in list.into_iter().enumerate() {
                    let name = if n > 1 {
                        format!("{name} 画像{}", i + 1)
                    } else {
                        name.clone()
                    };
                    self.take_picture(&name, pic, real.then_some(mm * ratio))?;
                }
                self.say(format!("画像を {n} 枚取り込みました。"));
            }
            _ => {
                let dpi = input::number(&self.form(Field::PdfDpi))?;
                if !(50.0..=1200.0).contains(&dpi) {
                    return Err("細かさは 50〜1200 dpi の間にしてください。".into());
                }
                let (pic, mm) = pdf::render(&bytes, page, dpi)?;
                self.take_picture(&name, pic, real.then_some(mm * ratio))?;
                self.say("ページ全体を画像にして取り込みました。");
            }
        }
        self.dialog = Dialog::None;
        self.pdf = None;
        self.after_import();
        Ok(())
    }
    fn take_picture(&mut self, name: &str, pic: Picture, mm: Option<f64>) -> Result<(), String> {
        let file = store::to_png(pic.w(), pic.h(), pic.px().as_flattened())?;
        self.add_picture(
            name,
            Image::new(file, pic, Default::default(), self.set.bin.clone()),
            mm,
        )
    }

    // ---- 作業ファイル ----

    pub fn dirty(&self) -> bool {
        self.rev != self.saved
    }
    pub fn save_to(&mut self, path: &FilePath) -> Result<(), String> {
        store::write_file(path, &store::pack(&self.doc)?)?;
        self.path = Some(path.into());
        self.saved = self.rev;
        self.say(format!(
            "「{}」に保存しました。",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
        Ok(())
    }
    /// 作業ファイルを開く。一緒に選んだ `others` 個のファイルは開かないので、知らせる。
    pub fn open_work_with(&mut self, path: &FilePath, others: usize) -> Result<(), String> {
        self.open_work(path, false)?;
        if others > 0 {
            let opened = std::mem::take(&mut self.message);
            self.warn(format!(
                "{opened}一緒に選んだ {others} 個のファイルは開いていません。作業を開いた後で、もう一度追加してください。"
            ));
        }
        Ok(())
    }
    /// 作業ファイルを開く。失敗したら、今の作業は変わらない。
    pub fn open_work(&mut self, path: &FilePath, restored: bool) -> Result<(), String> {
        let bytes = std::fs::read(path)
            .map_err(|_| "作業ファイルを読めませんでした。場所と名前を確かめてください。")?;
        let doc = store::unpack(&bytes)?;
        let (set, size) = (self.set.clone(), self.size);
        let (pattern_dir, trash) = (self.pattern_dir.clone(), self.trash.clone());
        // コピーした部品は、開いた別の作業にも貼れる
        let clip = self.clip.take().map(Clip::detached);
        // 変更の番号は戻さない。戻すと、前の作業と同じ番号の変更が自動保存されない
        let rev = self.rev + 1;
        let (home, measure_dir) = (self.pattern_home.clone(), self.measure_dir);
        let pdf_inner = self.pdf_inner;
        *self = Editor {
            pdf_inner,
            pattern_home: home,
            measure_dir,
            rev,
            saved: rev,
            doc,
            size,
            clip,
            pattern_dir,
            trash,
            ..Editor::keep(set)
        };
        let parts = &self.doc.parts;
        let open = parts.iter().any(|p| !p.origin && !self.doc.decided(p));
        let mut lines = parts.iter().flat_map(|p| p.lines.iter()).peekable();
        self.step = if open || lines.peek().is_none() {
            Step::Arrange
        } else if lines.all(|l| l.kind == LineKind::Pen) {
            Step::Pen
        } else {
            Step::Shape
        };
        self.tool = first_tool(self.step);
        self.sync_patterns();
        if restored {
            // まだどのファイルにも保存していない扱いにする
            self.rev += 1;
            self.say("前に終わったときの作業を戻しました。名前を付けて保存してください。");
        } else {
            self.path = Some(path.into());
            self.say(format!(
                "「{}」を開きました。",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
        self.fit();
        Ok(())
    }
    pub fn base_name(&self) -> String {
        if let Some(p) = &self.path {
            return stem(&p.to_string_lossy());
        }
        let first = self
            .doc
            .parts
            .iter()
            .find(|p| p.text.is_none() && p.lines.iter().any(|l| l.on))
            .or(self.doc.parts.iter().find(|p| p.text.is_none()))
            .or(self.doc.parts.first());
        first
            .and_then(|p| self.doc.source(p.source))
            .map_or("型紙".into(), |s| output::safe_name(&s.name))
    }

    // ---- 計算した結果 (変わったときだけ計算し直す) ----

    pub fn cuts(&mut self, id: Id) -> Arc<Vec<CutLine>> {
        let Some(p) = self.doc.part(id) else {
            return Arc::default();
        };
        let key = (
            Arc::as_ptr(&p.lines) as usize,
            p.finish.clone(),
            self.doc.scale_of(p),
            p.pivot,
        );
        if let Some((k, _, v)) = self.cuts.get(&id)
            && *k == key
        {
            return v.clone();
        }
        let v = Arc::new(self.doc.finished(p));
        self.cuts.insert(id, (key, p.lines.clone(), v.clone()));
        v
    }
    /// 広げた後の外形の幅と高さ (mm)。広げていなければ None。
    pub fn cut_size(&mut self, id: Id) -> Option<(f64, f64)> {
        let p = self.doc.part(id)?;
        if p.finish.outer == 0.0 {
            return None;
        }
        let side = p.on_side();
        let cuts = self.cuts(id);
        let outer = cuts.iter().filter(|c| c.kind == LineKind::Outer);
        let b = outer.filter_map(|c| c.path.bounds()).reduce(Rect::union)?;
        Some(if side { (b.h(), b.w()) } else { (b.w(), b.h()) })
    }
    /// カット線の範囲 (シートの上)。
    pub fn cut_bounds(&mut self, id: Id) -> Option<Rect> {
        let m = self.doc.part(id)?.placement();
        self.cuts(id)
            .iter()
            .filter_map(|c| c.path.transform(&m, 0.01).bounds())
            .reduce(Rect::union)
    }
    fn options(&self) -> Options {
        Options {
            parts: if self.only_selected {
                self.parts.clone()
            } else {
                vec![]
            },
            range: self.set.range,
            min_len: self.set.min_len,
            material: self.set.material(),
            works: self.set.works,
            rule: self.set.rule.clone(),
        }
    }
    pub fn job(&mut self) -> Arc<Job> {
        if let Some(j) = &self.job {
            return j.clone();
        }
        let j = if self.only_selected && self.parts.is_empty() {
            let text = "出力する部品を選んでください。".into();
            Job {
                issues: vec![output::Issue {
                    level: output::Level::Stop,
                    text,
                    at: None,
                }],
                ..Job::default()
            }
        } else {
            output::prepare(&self.doc, &self.options())
        };
        let j = Arc::new(j);
        self.job = Some(j.clone());
        j
    }
    pub fn pieces(&mut self) -> Arc<Splits> {
        if let Some(s) = &self.split {
            return s.clone();
        }
        let m = self.set.material();
        let list = self.doc.parts.iter().filter_map(|p| {
            Some((
                p.id,
                output::pieces(&self.doc, p, self.set.range, (m.x, m.y))?,
            ))
        });
        let s = Arc::new(list.collect::<Vec<_>>());
        self.split = Some(s.clone());
        s
    }
    /// 画像の見た目と、シルエットのしきい値。同じ設定なら作り直さない。
    pub fn look(&mut self, id: Id) -> Option<(Arc<Picture>, Option<u8>)> {
        let i = self.doc.source(id)?.image.as_ref()?;
        let pic = i.pic.clone()?;
        let Some(set) = i.silhouette.clone() else {
            self.looks.retain(|l| l.0 != id);
            return Some((pic, None));
        };
        let same = |l: &Look| l.0 == id && Arc::ptr_eq(&l.1, &pic) && l.2 == set;
        if !self.looks.iter().any(same) {
            let f = Bits::new(&pic, &set, None)?;
            let shown = Arc::new(Picture::new(pic.w(), pic.h(), f.mask())?);
            self.looks.retain(|l| l.0 != id);
            self.looks
                .push((id, pic.clone(), set.clone(), shown, f.threshold));
        }
        let l = self.looks.iter().find(|l| same(l))?;
        Some((l.3.clone(), Some(l.4)))
    }
    /// 「補正」で見ている画像の、シルエットの絵としきい値。
    pub fn look_of_image(&mut self) -> Option<(Arc<Picture>, u8)> {
        let (pic, t) = self.look(self.image_id()?)?;
        Some((pic, t?))
    }

    // ---- マウス ----

    pub fn down(&mut self, at: Pt, button: Button, mods: Mods) {
        self.last = at;
        self.pressed = at;
        let now = Instant::now();
        let double = button == Button::Left
            && self
                .last_down
                .is_some_and(|(t, p)| now - t < Duration::from_millis(450) && p.dist(at) < 6.0);
        self.last_down = (button == Button::Left && !double).then_some((now, at));
        if button != Button::Left {
            self.drag = Drag::Pan;
            return;
        }
        let q = self.view().to_sheet(at);
        self.hover = q;
        let near = REACH / self.view().zoom;
        self.drag = Drag::None;
        if self.recog.is_some() {
            if matches!(self.tool, Tool::Paint | Tool::Erase) {
                self.draft = vec![q];
                self.drag = Drag::Brush;
            } else {
                self.drag = Drag::Pan;
            }
            return;
        }
        match self.tool {
            Tool::Select if self.printing() => self.down_paper(q),
            Tool::Select if self.in_image() => self.drag = Drag::Pan,
            Tool::Select => self.down_select(q, near, mods),
            Tool::Lines => self.down_lines(q, near, mods),
            Tool::Sweep => {
                self.drag = Drag::Sweep {
                    from: q,
                    hit: Arc::default(),
                }
            }
            Tool::Points => self.down_points(q, near, double, mods.ctrl || mods.shift),
            Tool::AddPoint => self.down_add_point(q, near),
            Tool::CropRect | Tool::CropFree | Tool::Rect | Tool::Circle => {
                self.draft = vec![q];
                self.drag = Drag::Draw { from: q };
            }
            Tool::Line | Tool::Arc => {
                // 二度押しで、長さのない線にしない
                if double && !self.draft.is_empty() {
                    return;
                }
                self.aim = self.next_point(q, near, mods.shift);
                self.draft.push(self.aim);
                let full = if self.tool == Tool::Line { 2 } else { 3 };
                if self.draft.len() == full {
                    self.finish_draft();
                } else if self.draft.len() == 1 {
                    self.drag = Drag::Span;
                }
            }
            Tool::CropPoly | Tool::Poly | Tool::Polyline => {
                let q = if self.tool == Tool::Polyline {
                    self.aim = self.next_point(q, near, mods.shift);
                    self.aim
                } else {
                    q
                };
                let closes = self.tool != Tool::Polyline
                    && self.draft.len() > 2
                    && self.draft[0].dist(q) <= near;
                if double || closes {
                    self.finish_draft();
                } else {
                    self.draft.push(q);
                }
            }
            Tool::Measure => {
                if let Some(i) = self.measure.iter().position(|p| p.dist(q) <= near) {
                    self.drag = Drag::Measure(i);
                } else {
                    if self.measure.len() >= 2 {
                        self.measure.clear();
                    }
                    let q = match self.measure.first() {
                        Some(o) => {
                            let got = aimed(*o, q, self.measure_dir, mods.shift);
                            self.measure_raw = Some((got, q));
                            got
                        }
                        None => q,
                    };
                    self.measure.push(q);
                    self.measure_done = false;
                    // 前の 2 点の実寸を残すと、そのまま押し間違える
                    if self.measure.len() == 2 {
                        self.measure_typed = false;
                        self.put(Field::Measure, String::new());
                    }
                    self.drag = Drag::Measure(self.measure.len() - 1);
                }
            }
            Tool::Tilt => {
                if let Some(i) = self.corners.iter().position(|p| p.dist(q) <= near * 1.5) {
                    self.drag = Drag::Corner(i);
                } else if self.corners.len() < 4 {
                    self.corners.push(q);
                    self.drag = Drag::Corner(self.corners.len() - 1);
                }
            }
            Tool::Paint | Tool::Erase => {
                self.draft = vec![q];
                self.drag = Drag::Brush;
            }
        }
    }

    /// カット線とペン線の画面では、画像のある部品は動かさない。大きさと配置は前の手順で決める。
    fn pinned(&self, id: Id) -> bool {
        self.lines_step()
            && self
                .doc
                .part(id)
                .is_some_and(|p| self.doc.picture(p).is_some())
    }

    fn down_select(&mut self, q: Pt, near: f64, mods: Mods) {
        // 出力の画面で動かせるのは、DXF の分ける線だけ
        let fixed = self.step == Step::Output;
        if fixed
            && self.out == Out::Dxf
            && let Some((x, i)) = self.joint_at(q, near)
        {
            self.drag = Drag::Joint { x, i, on: false };
            return;
        }
        if !fixed && self.grab_corner(q, near) {
            return;
        }
        if let Some(h) = self.handle()
            && h.dist(q) <= near * 1.3
            && let Some(p) = self.part()
        {
            self.drag = Drag::Rotate {
                from: (q - p.pos).angle(),
                rot: p.rot,
                on: false,
            };
            return;
        }
        // 切り抜き済みの元の画像は後ろにある物として扱う
        let hits: Vec<&Part> = self
            .doc
            .parts
            .iter()
            .rev()
            .filter(|p| !self.other_text(p) && self.doc.hit(p, q, near))
            .collect();
        // 文字は手前にある物として扱う
        let hit = hits
            .iter()
            .find(|p| p.text.is_some())
            .or_else(|| hits.iter().find(|p| !p.origin))
            .or(hits.first())
            .map(|p| p.id);
        match hit {
            Some(id) => {
                if mods.ctrl || mods.shift || !self.parts.contains(&id) {
                    self.select(id, mods.ctrl || mods.shift);
                }
                if fixed {
                    self.drag = Drag::Pan;
                    return;
                }
                let start: Vec<(Id, Pt)> = self
                    .parts
                    .iter()
                    .filter(|p| !self.pinned(**p))
                    .filter_map(|p| Some((*p, self.doc.part(*p)?.pos)))
                    .collect();
                self.drag = if start.is_empty() {
                    Drag::Pan
                } else {
                    Drag::Move {
                        from: q,
                        start,
                        on: false,
                    }
                };
            }
            None if fixed => {
                self.drag = if mods.ctrl || mods.shift {
                    Drag::Pan
                } else {
                    Drag::Blank
                };
            }
            None => {
                self.drag = Drag::Band {
                    from: q,
                    add: mods.ctrl || mods.shift,
                }
            }
        }
    }

    fn down_points(&mut self, q: Pt, near: f64, double: bool, add: bool) {
        if let Some(i) = self.vertex_at(q, near) {
            if add {
                // Ctrl か Shift は、足す・外す
                match self.points.iter().position(|p| *p == i) {
                    Some(k) => drop(self.points.remove(k)),
                    None => self.points.push(i),
                }
                return;
            }
            if !self.points.contains(&i) {
                self.points = vec![i];
            }
            self.grab(i, q, false);
            return;
        }
        let Some((part, line)) = self.line_at(q, near) else {
            if !add {
                self.points.clear();
            }
            if !self.lines.is_empty() {
                self.drag = Drag::Band { from: q, add };
            }
            return;
        };
        if self.lines != [line] || self.parts.first() != Some(&part) {
            self.pick_line(part, line, false);
        } else if double && let Some(i) = self.insert_point(part, line, q) {
            self.points = vec![i];
            self.say("点を足しました。そのまま動かせます。");
        }
    }

    /// 「角を足す」。線の上を押すと点が増え、そのまま引くと動く。
    fn down_add_point(&mut self, q: Pt, near: f64) {
        if let Some(i) = self.vertex_at(q, near) {
            self.points = vec![i];
            self.grab(i, q, false);
            return;
        }
        let Some((part, line)) = self.line_at(q, near) else {
            self.warn("線の上をクリックしてください。");
            return;
        };
        if self.lines != [line] || self.parts.first() != Some(&part) {
            self.pick_line(part, line, false);
        }
        if let Some(i) = self.insert_point(part, line, q) {
            self.points = vec![i];
            // 足すのと動かすのは、1 回で元に戻せる
            self.grab(i, q, true);
            self.say("点を足しました。そのままドラッグで動かせます。");
        }
    }

    fn grab(&mut self, i: usize, q: Pt, on: bool) {
        let v = self.line().and_then(|l| l.v.get(i)).map(|v| v.p);
        if let (Some(m), Some(v)) = (self.part().map(|p| self.doc.to_sheet(p)), v) {
            let off = m.apply(v) - q;
            self.drag = Drag::Vertex { i, off, on };
        }
    }

    fn insert_point(&mut self, part: Id, line: Id, q: Pt) -> Option<usize> {
        let at = self.back(part, q)?;
        self.edit(|d| {
            let mut new = None;
            d.change_line(part, line, |p| {
                let mut p = p.clone();
                new = p.insert_near(at);
                p
            });
            new.ok_or("点を足せませんでした。".into())
        })
    }

    /// 選んでいる線の点のうち、囲みの中の物を選ぶ
    fn band_points(&mut self, r: Rect) {
        let Some(p) = self.part() else { return };
        let m = self.doc.to_sheet(p);
        let Some(l) = self.line() else { return };
        let hits: Vec<usize> =
            l.v.iter()
                .enumerate()
                .filter(|(i, v)| r.contains(m.apply(v.p)) && !self.points.contains(i))
                .map(|(i, _)| i)
                .collect();
        self.points.extend(hits);
    }

    fn straighten(&mut self) {
        let (Some(part), Some(line), Some(path)) = (
            self.parts.first().copied(),
            self.lines.first().copied(),
            self.line(),
        ) else {
            self.warn("直す線をクリックしてから、点を囲んで選んでください。");
            return;
        };
        if self.points.is_empty() {
            self.warn("直線にする点を、囲んで選んでください。");
            return;
        }
        let Some(new) = path.straighten(&self.points) else {
            let ends = !path.closed
                && self
                    .points
                    .iter()
                    .all(|i| *i == 0 || *i + 1 == path.v.len());
            self.warn(if path.closed && path.v.len() == 2 {
                "円は直線にできません。"
            } else if ends {
                "開いた線の両端は残します。間の点を選んでください。"
            } else {
                "これ以上点を消すと、形がなくなります。閉じた線は 3 点、開いた線は 2 点が必要です。"
            });
            return;
        };
        self.edit(|d| {
            d.change_line(part, line, |_| new);
            Ok(())
        });
        self.points.clear();
        self.say("角を消して直線にしました。");
    }

    pub fn moved(&mut self, at: Pt, shift: bool) {
        let step = at - self.last;
        self.last = at;
        let q = self.view().to_sheet(at);
        self.hover = q;
        if self.recog.is_none() && matches!(self.tool, Tool::Line | Tool::Arc | Tool::Polyline) {
            self.aim = self.next_point(q, REACH / self.view().zoom, shift);
        }
        // 選んだだけのつもりのクリックで、物を動かさない
        let still = at.dist(self.pressed) < 4.0;
        match self.drag.clone() {
            Drag::Move { on: false, .. }
            | Drag::Vertex { on: false, .. }
            | Drag::Rotate { on: false, .. }
            | Drag::Joint { on: false, .. }
            | Drag::Sheet { on: false, .. }
            | Drag::Lines { on: false, .. }
            | Drag::Size { on: false, .. }
            | Drag::Grow { on: false, .. }
            | Drag::Blank
                if still => {}
            Drag::None | Drag::Span => {}
            Drag::Pan | Drag::Blank => {
                self.drag = Drag::Pan;
                self.view_mut().pan(step);
                self.auto_fit = false;
            }
            Drag::Sheet { i, from, start, on } => {
                self.drag = Drag::Sheet {
                    i,
                    from,
                    start,
                    on: true,
                };
                self.drag_paper(i, from, start, q, shift, on);
            }
            Drag::Move { from, start, on } => {
                let mut d = q - from;
                if shift {
                    d = if d.x.abs() > d.y.abs() {
                        pt(d.x, 0.0)
                    } else {
                        pt(0.0, d.y)
                    };
                }
                self.begin(on);
                for (id, p0) in &start {
                    if let Some(p) = self.doc.part_mut(*id) {
                        p.pos = *p0 + d;
                    }
                }
                self.drag = Drag::Move {
                    from,
                    start,
                    on: true,
                };
            }
            Drag::Vertex { i, off, on } => {
                let (Some(part), Some(line)) =
                    (self.parts.first().copied(), self.lines.first().copied())
                else {
                    return;
                };
                let Some(u) = self.back(part, q + off) else {
                    return;
                };
                self.begin(on);
                self.doc.change_line(part, line, |p| {
                    let mut p = p.clone();
                    if let Some(v) = p.v.get_mut(i) {
                        v.p = u;
                    }
                    p
                });
                self.drag = Drag::Vertex { i, off, on: true };
            }
            Drag::Rotate { from, rot, on } => {
                let Some(id) = self.parts.first().copied() else {
                    return;
                };
                let Some(pos) = self.doc.part(id).map(|p| p.pos) else {
                    return;
                };
                let turn = rot + ((q - pos).angle() - from).to_degrees();
                let unit = if shift { 15.0 } else { 0.5 };
                self.begin(on);
                if let Some(p) = self.doc.part_mut(id) {
                    p.rot = tidy_angle((turn / unit).round() * unit);
                }
                self.drag = Drag::Rotate {
                    from,
                    rot,
                    on: true,
                };
            }
            Drag::Draw { from } => {
                if self.tool == Tool::CropFree {
                    if self
                        .draft
                        .last()
                        .is_none_or(|l| l.dist(q) * self.view().zoom > 2.0)
                    {
                        self.draft.push(q);
                    }
                } else {
                    self.draft = self.stretched(from, q, shift);
                }
            }
            Drag::Measure(i) => {
                let other = self.measure.get(1 - i.min(1)).copied();
                let dir = self.measure_dir;
                // 引いている間にキーで消えることがある
                if let Some(m) = self.measure.get_mut(i) {
                    let new = other.map_or(q, |o| aimed(o, q, dir, shift));
                    self.measure_done &= new == *m;
                    *m = new;
                    if i == 1 {
                        self.measure_raw = Some((*m, q));
                    }
                }
            }
            Drag::Corner(i) => {
                if let Some(c) = self.corners.get_mut(i) {
                    *c = q;
                }
            }
            Drag::Brush => self.draft.push(q),
            Drag::Joint { x, i, on } => {
                let Some(id) = self.parts.first().copied() else {
                    return;
                };
                let Some(b) = self.cut_bounds(id) else { return };
                let (v, max) = if x {
                    (q.x - b.min.x, b.w())
                } else {
                    (b.max.y - q.y, b.h())
                };
                self.begin(on);
                if let Some(s) = self.doc.part_mut(id).and_then(|p| p.split.as_mut()) {
                    let list = if x { &mut s.x } else { &mut s.y };
                    // 隣のつなぎ目を追い越さない
                    let gap = list.iter().map(|j| j.overlap).fold(0.0, f64::max) + 1.0;
                    let low = i
                        .checked_sub(1)
                        .and_then(|k| list.get(k))
                        .map_or(gap, |j| j.at + gap);
                    let high = list.get(i + 1).map_or(max - gap, |j| j.at - gap);
                    if let Some(j) = list.get_mut(i).filter(|_| low <= high) {
                        j.at = v.round().clamp(low, high);
                    }
                }
                self.drag = Drag::Joint { x, i, on: true };
            }
            Drag::Band { .. } => {}
            Drag::Lines {
                part,
                from,
                start,
                click,
                on,
            } => {
                self.begin(on);
                self.move_lines(part, &start, q - from);
                self.drag = Drag::Lines {
                    part,
                    from,
                    start,
                    click,
                    on: true,
                };
            }
            Drag::Size {
                part,
                hx,
                hy,
                rect,
                off,
                start,
                on,
                ..
            } => {
                let Some(k) = self.ratio_to(part, (hx, hy), rect, q + off, shift) else {
                    return;
                };
                self.begin(on);
                self.size_lines(part, (hx, hy), rect, &start, k, self.rough(part));
                self.drag = Drag::Size {
                    part,
                    hx,
                    hy,
                    rect,
                    off,
                    start,
                    k,
                    on: true,
                };
            }
            Drag::Grow {
                part,
                anchor,
                corner,
                off,
                pos,
                height,
                on,
            } => {
                self.begin(on);
                self.grow(part, (anchor, corner), q + off, pos, height);
                self.drag = Drag::Grow {
                    part,
                    anchor,
                    corner,
                    off,
                    pos,
                    height,
                    on: true,
                };
            }
            Drag::Sweep { from, .. } => {
                let hit = Arc::new(self.lines_in(Rect::new(from, q)));
                self.drag = Drag::Sweep { from, hit };
            }
        }
        if matches!(
            self.drag,
            Drag::Move { on: true, .. }
                | Drag::Vertex { on: true, .. }
                | Drag::Rotate { on: true, .. }
                | Drag::Lines { on: true, .. }
                | Drag::Size { on: true, .. }
        ) && let Some(before) = self.undo.last()
        {
            // 引き始める前と比べる
            self.doc.follow(before);
        }
    }

    /// つかんで動かし始めたときに、元に戻せるよう覚える。
    fn begin(&mut self, on: bool) {
        if on {
            self.touched();
        } else {
            self.merge = None;
            self.remember(self.doc.clone());
        }
    }

    /// 四角と円。Shift で縦横を同じにする。円は四角に収まる大きさ。
    fn stretched(&self, from: Pt, q: Pt, shift: bool) -> Vec<Pt> {
        let mut d = q - from;
        if shift {
            let s = d.x.abs().max(d.y.abs());
            d = pt(s.copysign(d.x), s.copysign(d.y));
        }
        vec![from, from + d]
    }

    pub fn up(&mut self, at: Pt) {
        let q = self.view().to_sheet(at);
        self.settle();
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Sweep { from, .. } => self.sweep(Rect::new(from, q)),
            Drag::Lines {
                click: Some(line),
                on: false,
                ..
            } => self.lines = vec![line],
            Drag::Band { from, add } => self.band(Rect::new(from, q), add),
            Drag::Draw { .. } => self.finish_draft(),
            Drag::Span if at.dist(self.pressed) >= 4.0 => {
                self.draft.push(self.aim);
                if self.tool == Tool::Line {
                    self.finish_draft();
                }
            }
            Drag::Blank if self.printing() => self.sheet = None,
            Drag::Blank => {
                self.parts.clear();
                self.lines.clear();
                self.stale();
            }
            Drag::Brush => {
                let r = input::number(&self.form(Field::Brush))
                    .unwrap_or(20.0)
                    .clamp(1.0, 2000.0)
                    / 2.0;
                let stroke = Stroke {
                    points: std::mem::take(&mut self.draft),
                    radius: r,
                    paint: self.tool == Tool::Paint,
                };
                self.recog_stroke(stroke);
            }
            _ => {}
        }
    }

    pub fn band_rect(&self) -> Option<Rect> {
        match self.drag {
            Drag::Band { from, .. } | Drag::Sweep { from, .. } => Some(Rect::new(from, self.hover)),
            _ => None,
        }
    }
    fn band(&mut self, r: Rect, add: bool) {
        let click = r.w().max(r.h()) * self.sheet_view.zoom < 4.0;
        if self.tool == Tool::Points {
            if !click {
                self.band_points(r);
            }
            return;
        }
        if self.tool == Tool::Lines {
            if click {
                if !add {
                    self.click_blank(r.min);
                }
                return;
            }
            // 囲みの中に全体が入った線を選ぶ
            let inside = |d: &Doc, p: &Part| -> Vec<Id> {
                let m = d.to_sheet(p);
                let ok = |b: Rect| r.contains_rect(&b);
                p.lines
                    .iter()
                    .filter(|l| p.text.is_none() && self.touches(l.kind))
                    .filter(|l| l.path.transform(&m, 0.05).bounds().is_some_and(ok))
                    .map(|l| l.id)
                    .collect()
            };
            let order = self
                .parts
                .first()
                .copied()
                .into_iter()
                .chain(self.doc.parts.iter().map(|p| p.id));
            let found = order
                .filter_map(|id| Some((id, inside(&self.doc, self.doc.part(id)?))))
                .find(|f| !f.1.is_empty());
            if let Some((part, ids)) = found {
                let keep = if add && self.parts.first() == Some(&part) {
                    self.lines.clone()
                } else {
                    vec![]
                };
                self.select(part, false);
                self.lines = keep;
                self.lines.extend(
                    ids.into_iter()
                        .filter(|i| !self.lines.contains(i))
                        .collect::<Vec<_>>(),
                );
            }
            return;
        }
        if !add {
            self.parts.clear();
            self.lines.clear();
        }
        if !click {
            let hits = self
                .doc
                .parts
                .iter()
                .filter(|p| self.doc.bounds(p).is_some_and(|b| r.contains_rect(&b)));
            let hits: Vec<Id> = hits
                .map(|p| p.id)
                .filter(|p| !self.parts.contains(p))
                .collect();
            self.parts.extend(hits);
        }
        if self.only_selected {
            self.stale();
        }
    }

    fn back(&self, part: Id, q: Pt) -> Option<Pt> {
        Some(self.doc.to_sheet(self.doc.part(part)?).inverse()?.apply(q))
    }
    /// いちばん近い線。選んでいる部品を先に見る。
    fn line_at(&self, q: Pt, near: f64) -> Option<(Id, Id)> {
        let find = |p: &Part| {
            // 印字の文字の線は直さない。「線を選ぶ」では、文字は丸ごと扱う
            if p.is_print_text() || self.tool == Tool::Lines && p.text.is_some() {
                return None;
            }
            let u = self.doc.to_sheet(p).inverse()?.apply(q);
            let (sx, sy) = self.doc.scale_of(p);
            let k = sx.min(sy);
            let reach = near / k.max(1e-12);
            let near = p
                .lines
                .iter()
                .filter(|l| self.touches(l.kind))
                .filter(|l| l.path.bounds().is_some_and(|b| b.grow(reach).contains(u)));
            near.map(|l| (l.path.dist(u) * k, p.id, l.id))
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let own = self.part().and_then(find).filter(|f| f.0 <= near);
        let any = || {
            self.doc
                .parts
                .iter()
                .filter_map(find)
                .filter(|f| f.0 <= near)
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        own.or_else(any).map(|f| (f.1, f.2))
    }
    fn pick_line(&mut self, part: Id, line: Id, add: bool) {
        if self.parts != [part] {
            self.select(part, false);
        }
        self.points.clear();
        if !add {
            self.lines = vec![line];
        } else if self.lines.contains(&line) {
            self.lines.retain(|l| *l != line);
        } else {
            self.lines.push(line);
        }
    }
    /// 点の印を出すか。込み合っているときは出さない。
    pub fn dots_shown(&self) -> bool {
        let (Some(p), Some(l)) = (self.part(), self.line()) else {
            return false;
        };
        let (sx, sy) = self.doc.scale_of(p);
        l.length() * sx.max(sy) * self.sheet_view.zoom / l.v.len().max(1) as f64 >= 7.0
    }
    fn vertex_at(&self, q: Pt, near: f64) -> Option<usize> {
        if !self.dots_shown() {
            return None;
        }
        let m = self.doc.to_sheet(self.part()?);
        let d = self
            .line()?
            .v
            .iter()
            .enumerate()
            .map(|(i, v)| (m.apply(v.p).dist(q), i));
        d.min_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|d| d.0 <= near)
            .map(|d| d.1)
    }
    /// 回転のつまみの場所 (シートの上)。
    pub fn handle(&self) -> Option<Pt> {
        let tool = self.tool == Tool::Select || self.tool == Tool::Lines && self.text().is_some();
        if !tool
            || self.parts.len() != 1
            || self.step == Step::Output
            || self.in_image()
            || self.pinned(self.part()?.id)
        {
            return None;
        }
        let b = self.doc.bounds(self.part()?)?;
        Some(pt(b.center().x, b.min.y - 26.0 / self.sheet_view.zoom))
    }
    /// 分ける線の場所 (シートの上)。
    pub fn joint_lines(&mut self) -> Vec<(bool, usize, f64)> {
        let Some(id) = self.parts.first().copied() else {
            return vec![];
        };
        let Some(s) = self.doc.part(id).and_then(|p| p.split.clone()) else {
            return vec![];
        };
        let Some(b) = self.cut_bounds(id) else {
            return vec![];
        };
        let x =
            s.x.iter()
                .enumerate()
                .map(|(i, j)| (true, i, b.min.x + j.at));
        x.chain(
            s.y.iter()
                .enumerate()
                .map(|(i, j)| (false, i, b.max.y - j.at)),
        )
        .collect()
    }
    fn joint_at(&mut self, q: Pt, near: f64) -> Option<(bool, usize)> {
        let b = self.cut_bounds(*self.parts.first()?)?.grow(near * 4.0);
        let d = |x: bool, v: f64| if x { (q.x - v).abs() } else { (q.y - v).abs() };
        let list = self.joint_lines();
        list.into_iter()
            .filter(|(x, _, v)| d(*x, *v) <= near && b.contains(q))
            .map(|j| (j.0, j.1))
            .next()
    }

    // ---- 作図 ----

    /// 書いている途中の形 (シートの座標)。
    pub fn draft_path(&self) -> Option<Path> {
        self.shape_of(&self.draft)
    }
    /// 直線と円弧の、次の点を今の場所に置いたときの形。
    pub fn preview(&self) -> Option<Path> {
        let mut d = self.draft.clone();
        d.push(self.aim);
        match (self.tool, &d[..]) {
            (Tool::Arc, [a, b]) => Some(Path::poly([*a, *b], false)),
            (Tool::Line | Tool::Arc, _) => self.shape_of(&d),
            _ => None,
        }
    }

    /// 直線・円弧・折れ線の次の点。Shift なら前の点から水平・垂直・45 度、ほかは近くの線に吸い付ける。
    fn next_point(&mut self, q: Pt, near: f64, shift: bool) -> Pt {
        // 円弧のふくらみは、指した所をそのまま通す
        if self.tool == Tool::Arc && self.draft.len() == 2 {
            return q;
        }
        match self.draft.last() {
            Some(o) if shift => aimed(*o, q, Dir::Free, true),
            _ => self.stick(q, near).unwrap_or(q),
        }
    }

    /// `q` の近くの、広げた後のカット線の上の点。角や端があれば、そちらを先に選ぶ。
    fn stick(&mut self, q: Pt, near: f64) -> Option<Pt> {
        let ids: Vec<Id> = self.doc.parts.iter().map(|p| p.id).collect();
        let (mut corner, mut edge) = ((near, None), (near, None));
        for id in ids {
            let cuts = self.cuts(id);
            let Some(p) = self
                .doc
                .part(id)
                .filter(|p| !p.origin && !p.is_print_text())
            else {
                continue;
            };
            let m = p.placement();
            let Some(u) = m.inverse().map(|b| b.apply(q)) else {
                continue;
            };
            for c in cuts.iter() {
                if !c.path.bounds().is_some_and(|b| b.grow(near).contains(u)) {
                    continue;
                }
                let keep = |best: &mut (f64, Option<Pt>), at: Pt| {
                    let d = at.dist(u);
                    if d <= best.0 {
                        *best = (d, Some(m.apply(at)));
                    }
                };
                // 円の点は計算のための物で、角ではない
                if c.path.as_circle(1e-3).is_none() {
                    c.path.v.iter().for_each(|v| keep(&mut corner, v.p));
                }
                c.path.segs().for_each(|s| keep(&mut edge, s.nearest(u)));
            }
        }
        corner.1.or(edge.1)
    }

    fn shape_of(&self, d: &[Pt]) -> Option<Path> {
        match self.tool {
            Tool::Line if d.len() == 2 => Some(Path::poly(d.iter().copied(), false)),
            Tool::Arc if d.len() == 3 => Some(Path::arc_through(d[0], d[2], d[1])),
            Tool::CropRect | Tool::Rect if d.len() == 2 => Some(Path::rect(Rect::new(d[0], d[1]))),
            Tool::Circle if d.len() == 2 => {
                let r = Rect::new(d[0], d[1]);
                Some(Path::circle(r.center(), r.w().min(r.h()) / 2.0))
            }
            Tool::CropFree | Tool::CropPoly | Tool::Poly | Tool::Polyline if d.len() > 1 => {
                Some(Path::poly(d.iter().copied(), self.tool != Tool::Polyline))
            }
            _ => None,
        }
    }

    fn finish_draft(&mut self) {
        let path = self.draft_path();
        let big = |p: &Path| {
            p.bounds()
                .is_some_and(|b| b.w().max(b.h()) * self.sheet_view.zoom >= 4.0)
        };
        let least = if self.tool == Tool::Polyline { 2 } else { 3 };
        let short = matches!(
            self.tool,
            Tool::CropPoly | Tool::Poly | Tool::Polyline | Tool::CropFree
        ) && self.draft.len() < least;
        let points = std::mem::take(&mut self.draft);
        let Some(path) = path.filter(|p| big(p) && !short) else {
            if points.len() > 1 {
                self.warn("形が小さすぎます。もう一度書いてください。");
            }
            return;
        };
        if matches!(self.tool, Tool::CropRect | Tool::CropPoly | Tool::CropFree) {
            self.crop(&path);
        } else {
            self.draw(path);
        }
    }

    fn crop(&mut self, path: &Path) {
        let region = path.flatten(0.1);
        let c = path.bounds().map_or(pt(0.0, 0.0), |b| b.center());
        // 囲みの真ん中か、囲みの点が画像の上にある部品を切り抜く
        let on = |p: &Part| {
            self.doc.picture(p).is_some()
                && std::iter::once(&c)
                    .chain(&region)
                    .any(|q| self.doc.hit(p, *q, 0.0))
        };
        let own = self.part().filter(|p| on(p)).map(|p| p.id);
        let Some(id) = own.or_else(|| self.doc.parts.iter().rev().find(|p| on(p)).map(|p| p.id))
        else {
            self.warn("画像の上を囲んでください。");
            return;
        };
        if let Some(new) = self.edit(|d| d.crop(id, &region)) {
            self.select(new, false);
            self.say("切り抜いて、空いている所に部品を置きました。続けて切り抜けます。");
            self.after_import();
        }
    }

    fn draw(&mut self, path: Path) {
        let Some(first) = path.v.first().map(|v| v.p) else {
            return;
        };
        // 部品の上に書いた線は、その部品の線にする。切り込みは縁や外から書き始めることがあるので、途中も見る
        let at: Vec<Pt> = if path.closed {
            vec![first]
        } else {
            let segs = path.segs();
            segs.flat_map(|s| [0.1, 0.3, 0.5, 0.7, 0.9].map(|t| s.at(t)))
                .collect()
        };
        let on = |p: &Part| p.text.is_none() && at.iter().any(|q| self.doc.hit(p, *q, 0.0));
        let own = self.part().filter(|p| on(p)).map(|p| p.id);
        let hit = own.or_else(|| self.doc.parts.iter().rev().find(|p| on(p)).map(|p| p.id));
        match hit {
            Some(id) => self.put_line(id, path),
            None => self.new_shape(path, true),
        }
    }
    fn put_line(&mut self, id: Id, path: Path) {
        let work = self.work();
        if let Some(line) = self.edit(|d| {
            d.add_line_for(id, &path, work)
                .ok_or("線を足せませんでした。".into())
        }) {
            self.pick_line(id, line, false);
            self.edit_drawn(vec![line]);
            self.say(match work {
                Work::Half => "ハーフカットの線を足しました。ドラッグで動かせます。",
                Work::Pen => "ペン線を足しました。ドラッグで動かせます。",
                Work::Cut if path.closed => "部品に線を足しました。大きさは右の欄で直せます。",
                Work::Cut => "切り込みを足しました。ドラッグで動かせます。",
            });
        }
    }
    /// 書いた形を、新しい部品にする。長さは初めから mm で決まっている。
    fn new_shape(&mut self, path: Path, here: bool) {
        let work = self.work();
        let what = match work {
            Work::Cut => "枠",
            Work::Half => "ハーフカット",
            Work::Pen => "ペン線",
        };
        let same = |p: &&Part| p.name.starts_with(what);
        let n = self.doc.parts.iter().filter(same).count() + 1;
        let open = !path.closed;
        let id = self.edit(|d| {
            let id = d
                .add_lines(&format!("{what} {n}"), vec![(path, true)], here)
                .ok_or("形がありません。")?;
            // 開いた線も、自分で書いた物はカット線にする
            if let Some(p) = d.part_mut(id) {
                Arc::make_mut(&mut p.lines).iter_mut().for_each(|l| {
                    l.on = true;
                    match work {
                        Work::Half => l.kind = LineKind::Half,
                        Work::Pen => l.kind = LineKind::Pen,
                        Work::Cut if open => l.kind = LineKind::Slit,
                        Work::Cut => {}
                    }
                });
            }
            Ok(id)
        });
        if let Some(id) = id {
            self.select(id, false);
            let new = self.part().map(|p| p.lines.iter().map(|l| l.id).collect());
            self.edit_drawn(new.unwrap_or_default());
            self.say(match work {
                Work::Half => "ハーフカットの線を、新しい部品として置きました。",
                Work::Pen => "ペン線を、新しい部品として置きました。",
                Work::Cut if open => {
                    "線を置きました。型紙の切り込みにするときは、型紙の線の上から書いてください。"
                }
                Work::Cut => "枠を置きました。",
            });
        }
    }

    /// 書いた線は、選んだ状態にしてすぐ動かせるようにする。
    fn edit_drawn(&mut self, lines: Vec<Id>) {
        if self.lines_step() {
            self.pick(Tool::Lines);
            self.lines = lines;
        }
    }

    // ---- 命令 ----

    /// 選んだ部品に同じ操作をする。
    fn each(&mut self, f: impl Fn(&mut Doc, Id) -> Result<(), String>) -> bool {
        let ids = self.parts.clone();
        if ids.is_empty() {
            self.warn("先に部品を選んでください。");
            return false;
        }
        self.edit(|d| ids.iter().try_for_each(|id| f(d, *id)))
            .is_some()
    }
    fn each_part(&mut self, f: impl Fn(&mut Part)) {
        self.each(|d, id| {
            f(d.part_mut(id).ok_or("部品がありません。")?);
            Ok(())
        });
    }
    /// 名札を付ける・外す。出力の画面でも効く。
    fn set_labels(&mut self, ids: &[Id], on: bool) {
        let height = self.set.label_height;
        let wrong = |p: &&Part| ids.contains(&p.id) && p.label.is_some() != on;
        if !self.doc.parts.iter().any(|p| wrong(&p)) {
            return;
        }
        self.edit(|d| {
            for p in d.parts.iter_mut().filter(|p| ids.contains(&p.id)) {
                if !on {
                    p.label = None;
                } else if p.label.is_none() {
                    p.label = Some(Label {
                        text: p.name.clone(),
                        height,
                        at: pt(0.0, 0.0),
                        direction: true,
                        output: false,
                    });
                }
            }
            Ok(())
        });
    }
    /// シルエットの設定を変える。画像の見た目だけが変わる。
    fn silhouette_edit(&mut self, f: impl FnOnce(&mut Binarize)) {
        let Some(id) = self.image_id() else {
            return self.warn("先に画像を選んでください。");
        };
        self.edit(|d| {
            let i = d.source_mut(id).and_then(|s| s.image.as_mut());
            if let Some(b) = i.ok_or("画像がありません。")?.silhouette.as_mut() {
                f(b);
            }
            Ok(())
        });
    }
    fn silhouette_toggle(&mut self) {
        let Some(id) = self.image_id() else {
            return self.warn("先に画像を選んでください。");
        };
        self.edit(|d| {
            let i = d.source_mut(id).and_then(|s| s.image.as_mut());
            let i = i.ok_or("画像がありません。")?;
            i.silhouette = match i.silhouette {
                Some(_) => None,
                None => Some(Binarize {
                    strokes: vec![],
                    ..i.bin.clone()
                }),
            };
            // シルエットの絵も、画素の上限に数える
            d.fits()?;
            Ok(())
        });
    }
    fn settings(&mut self, f: impl FnOnce(&mut Settings)) {
        f(&mut self.set);
        self.set_dirty = true;
        self.stale();
    }
    fn split_edit(&mut self, f: impl FnOnce(&mut Split) -> Result<(), String>) {
        let id = match self.part_id() {
            Ok(id) => id,
            Err(e) => return self.warn(e),
        };
        self.edit(|d| {
            f(d.part_mut(id)
                .and_then(|p| p.split.as_mut())
                .ok_or("この部品は分割していません。")?)
        });
    }

    /// 画像を直した結果、座標が合わなくなるので、部品を置き直す。
    fn correct(&mut self, f: impl FnOnce(&mut Image)) -> bool {
        let Some(id) = self.image_id() else {
            self.warn("先に画像を選んでください。");
            return false;
        };
        let had = self
            .doc
            .parts
            .iter()
            .any(|p| p.source == id && (!p.lines.is_empty() || !p.crop.is_empty()));
        let ok = self.edit(|d| {
            let global = d.global_mm;
            let s = d.source_mut(id).ok_or("画像がありません。")?;
            let i = s.image.as_mut().ok_or("画像がありません。")?;
            f(i);
            i.bin.strokes.clear();
            match i.correct()? {
                Some(mm) => (s.mm, s.by) = (mm, ScaleBy::Known),
                None => (s.mm, s.by) = (global, ScaleBy::Global),
            }
            d.fits()?;
            d.reset_source(id);
            Ok(())
        });
        if ok.is_none() {
            return false;
        }
        self.clean();
        self.source = Some(id);
        self.parts = self
            .doc
            .parts
            .iter()
            .filter(|p| p.source == id)
            .map(|p| p.id)
            .collect();
        self.tool = Tool::Select;
        self.fit();
        self.say(if had { "画像を直しました。前の切り抜きと外形は使えないので、やり直してください（元に戻せます）。" } else { "画像を直しました。" });
        true
    }

    pub fn run(&mut self, cmd: Cmd, n: i32) {
        if let Err(e) = self.try_run(cmd, n) {
            self.warn(e);
        }
        self.clean();
        self.sync_print();
        self.sync_patterns();
    }

    fn try_run(&mut self, cmd: Cmd, n: i32) -> Result<(), String> {
        let index = n.max(0) as usize;
        let id = n.max(0) as Id;
        if is_guide(cmd) {
            self.guide_command(cmd);
            return Ok(());
        }
        // Tab キーで後ろのボタンへ移っても、案内の間は動かさない
        if self.tip().is_some() {
            return Ok(());
        }
        if self.recog.is_some() || cmd == Cmd::Recognize {
            return self.recog_command(cmd, index);
        }
        // PDF の画面の Delete と Esc は、紙に効く
        if self.printing() && self.dialog == Dialog::None {
            if cmd == Cmd::Delete {
                return self.delete_sheet();
            }
            if cmd == Cmd::Cancel {
                self.sheet = None;
                return Ok(());
            }
        }
        // Tab キーで後ろのボタンへ移ると、小窓が開いていても押せる。形を変える操作は効かせない
        if self.dialog != Dialog::None
            && (matches!(
                cmd,
                Cmd::Undo | Cmd::Redo | Cmd::Label | Cmd::LabelAll | Cmd::LabelNone
            ) || changes_shapes(cmd)
                && !matches!(cmd, Cmd::PatternOverwrite | Cmd::PatternRemoveYes))
        {
            return Ok(());
        }
        if changes_shapes(cmd) {
            self.fixed()?;
        }
        match cmd {
            Cmd::OutDxf | Cmd::OutPdf => {
                self.out = if cmd == Cmd::OutPdf {
                    Out::Pdf
                } else {
                    Out::Dxf
                };
                // 切り替える前の知らせは、切り替えた先には当てはまらない
                self.say("");
                if cmd == Cmd::OutPdf {
                    self.sync_print();
                    if self.step == Step::Output {
                        self.fit();
                    }
                }
            }

            Cmd::Undo => self.swap_history(true),
            Cmd::Redo => self.swap_history(false),
            Cmd::Fit => self.fit(),
            Cmd::FitSelected => self.fit_selected(),
            Cmd::ZoomIn | Cmd::ZoomOut => {
                let c = pt(self.size.0 as f64 / 2.0, self.size.1 as f64 / 2.0);
                self.view_mut()
                    .zoom_at(c, if cmd == Cmd::ZoomIn { 1.25 } else { 0.8 });
                self.auto_fit = false;
            }
            Cmd::Delete => self.delete(),
            Cmd::Straighten => self.straighten(),
            Cmd::PaperChoice
            | Cmd::SizeAuto
            | Cmd::SizeAdd
            | Cmd::SizeOverwrite
            | Cmd::SizeRemove
            | Cmd::SplitBest => self.size_command(cmd, index)?,
            Cmd::PatternAdd
            | Cmd::PatternOverwrite
            | Cmd::PatternPick
            | Cmd::PatternPlace
            | Cmd::PatternRemove
            | Cmd::PatternRemoveYes
            | Cmd::PatternReload => self.pattern_command(cmd, n)?,
            Cmd::SelectAll => {
                self.let_go();
                if matches!(self.tool, Tool::Lines | Tool::Points | Tool::AddPoint)
                    && !(self.tool == Tool::Lines && self.text().is_some())
                {
                    self.points.clear();
                    self.lines = self
                        .part()
                        .map(|p| p.lines.iter().map(|l| l.id).collect())
                        .unwrap_or_default();
                    self.keep_touched();
                } else {
                    self.parts = self
                        .doc
                        .parts
                        .iter()
                        .filter(|p| !p.origin)
                        .map(|p| p.id)
                        .collect();
                    self.lines.clear();
                    self.stale();
                }
            }
            Cmd::Cancel => {
                if self.dialog != Dialog::None {
                    self.close_dialog();
                } else if !self.draft.is_empty() || !self.measure.is_empty() {
                    self.draft.clear();
                    self.measure.clear();
                    self.drag = Drag::None;
                } else if self.tool != Tool::Select {
                    self.pick(Tool::Select);
                } else {
                    self.parts.clear();
                    self.lines.clear();
                    self.stale();
                }
            }
            Cmd::Enter => {
                if matches!(self.tool, Tool::CropPoly | Tool::Poly | Tool::Polyline) {
                    self.finish_draft();
                }
            }
            Cmd::CloseDialog => self.close_dialog(),
            Cmd::About => {
                self.dialog = Dialog::About;
                self.update.reopen();
            }
            Cmd::SelectSource => {
                let was = (self.in_image(), self.image_id());
                self.source = Some(id);
                self.parts = self
                    .doc
                    .parts
                    .iter()
                    .filter(|p| p.source == id)
                    .map(|p| p.id)
                    .take(1)
                    .collect();
                self.lines.clear();
                self.corners.clear();
                if self.tool == Tool::Tilt {
                    self.pick(Tool::Select);
                }
                if self.in_image() && was != (true, Some(id)) {
                    self.fit();
                }
            }
            Cmd::SelectPart => {
                self.select(id, false);
            }
            Cmd::PlaceSource => {
                if let Some(p) = self.edit(|d| Ok(d.place_whole(id))) {
                    self.select(p, false);
                    self.after_import();
                }
            }
            Cmd::DeleteSource => {
                self.edit(|d| {
                    d.remove_source(id);
                    Ok(())
                });
                self.say("画像と、その部品を消しました。元に戻せます。");
            }

            Cmd::PdfPage => {
                if let Some(p) = &mut self.pdf {
                    p.page = index.min(p.pages.len().saturating_sub(1));
                }
            }
            Cmd::PdfInner => self.pdf_inner = !self.pdf_inner,
            Cmd::PdfReal => {
                if let Some(p) = &mut self.pdf {
                    p.real = !p.real;
                }
            }
            Cmd::PdfLines | Cmd::PdfImages | Cmd::PdfWhole => self.take_pdf(cmd)?,
            Cmd::DxfUnit => {
                if let Some((name, bytes)) = self.waiting_dxf.take() {
                    self.dialog = Dialog::None;
                    self.import_dxf(&name, bytes, UNITS.get(index).copied())?;
                }
            }

            Cmd::Auto => {
                // 自動をやめるときは、自動で決めた値から始める
                let now = self.look_of_image().map(|l| l.1);
                self.silhouette_edit(|b| {
                    b.auto = !b.auto;
                    if let (false, Some(t)) = (b.auto, now) {
                        b.threshold = t;
                    }
                });
            }
            Cmd::Invert => self.silhouette_edit(|b| b.invert = !b.invert),
            Cmd::Flatten => self.silhouette_edit(|b| b.flatten = !b.flatten),
            Cmd::Silhouette => self.silhouette_toggle(),
            Cmd::TiltPaper => {
                if let Some((_, w, h)) = PAPERS.get(index) {
                    self.put(Field::TiltW, input::show(*w));
                    self.put(Field::TiltH, input::show(*h));
                }
            }
            Cmd::TiltApply => {
                let c: [Pt; 4] = self
                    .corners
                    .clone()
                    .try_into()
                    .map_err(|_| "基準にする四角の、四隅を選んでください。")?;
                let (w, h) = (
                    self.size_of(Field::TiltW, "幅")?,
                    self.size_of(Field::TiltH, "高さ")?,
                );
                let t = Tilt {
                    corners: order_corners(c),
                    w_mm: w,
                    h_mm: h,
                };
                if self.correct(|i| i.tilt = Some(t)) {
                    self.message += " 縮尺も決まりました。";
                }
            }
            Cmd::TiltClear => {
                self.corners.clear();
                if self.image().is_some_and(|i| i.tilt.is_some()) {
                    self.correct(|i| i.tilt = None);
                }
            }
            Cmd::LensChoose => {
                let lens = index
                    .checked_sub(1)
                    .and_then(|i| self.set.lenses.get(i))
                    .cloned();
                let note = match (&lens, self.image()) {
                    (Some(l), Some(i)) => i
                        .raw
                        .as_ref()
                        .and_then(|p| l.mismatch(p.w(), p.h(), &i.shot)),
                    _ => None,
                };
                if self.correct(|i| i.lens = lens)
                    && let Some(n) = note
                {
                    self.warn(format!("{n}補正の結果を確かめてください。"));
                }
            }
            Cmd::LensDialog => {
                self.lens_result = None;
                self.dialog = Dialog::Lens;
            }
            Cmd::LensDelete => {
                if index < self.set.lenses.len() {
                    self.settings(|s| {
                        s.lenses.remove(index);
                    });
                }
            }

            Cmd::TextPut => self.put_new_text()?,
            Cmd::TextNext => self.next_text(),
            Cmd::Duplicate | Cmd::FlipCopy => {
                let ids = self.parts.clone();
                if ids.is_empty() {
                    return Err("先に部品を選んでください。".into());
                }
                let new = self.edit(|d| {
                    // 一緒に選んだ部品に載せた文字は、その部品と一緒に写る
                    let carried = |id: &&Id| {
                        let host = d.part(**id).and_then(Part::host);
                        !host.is_some_and(|h| ids.contains(&h))
                    };
                    let own: Vec<Id> = ids.iter().filter(carried).copied().collect();
                    let mut new: Vec<Id> = own.iter().filter_map(|id| d.duplicate(*id)).collect();
                    if cmd == Cmd::FlipCopy {
                        let placed = d.clone();
                        for n in &new {
                            if let Some(p) = d.part_mut(*n) {
                                flip(p, true);
                                p.name += "（反転）";
                            }
                        }
                        d.follow(&placed);
                    }
                    new.retain(|n| d.part(*n).is_some());
                    Ok(new)
                });
                if let Some(new) = new {
                    self.parts = new;
                    self.lines.clear();
                    self.after_import();
                }
            }
            Cmd::FlipX => self.each_part(|p| flip(p, true)),
            Cmd::FlipY => self.each_part(|p| flip(p, false)),
            Cmd::TurnLeft => self.each_part(|p| p.rot = tidy_angle(p.rot - 90.0)),
            Cmd::TurnRight => self.each_part(|p| p.rot = tidy_angle(p.rot + 90.0)),
            Cmd::Arrange => {
                self.edit(|d| {
                    d.arrange();
                    Ok(())
                });
            }
            Cmd::AlignLeft
            | Cmd::AlignCenter
            | Cmd::AlignRight
            | Cmd::AlignTop
            | Cmd::AlignMiddle
            | Cmd::AlignBottom => self.align(cmd)?,
            Cmd::FrameToLine => {
                let id = self.part_id()?;
                if let Some(l) = self.edit(|d| d.crop_to_line(id)) {
                    self.lines = vec![l];
                    self.say("切り抜いた枠を、カット線にしました。");
                }
            }

            Cmd::Trace | Cmd::TraceAll => self.trace(cmd == Cmd::TraceAll)?,
            Cmd::RecogReplace | Cmd::RecogKeep => {
                if self.dialog == Dialog::TraceReplace {
                    self.dialog = Dialog::None;
                    let ids = std::mem::take(&mut self.trace_ask);
                    self.trace_parts(&ids, cmd == Cmd::RecogKeep);
                }
            }
            Cmd::Holes => {
                self.each(|d, id| {
                    let p = d.part_mut(id).ok_or("部品がありません。")?;
                    // 文字の内側の線は、いつも切る
                    if p.text.is_some() {
                        return Ok(());
                    }
                    p.finish.holes = !p.finish.holes;
                    let on = p.finish.holes;
                    Arc::make_mut(&mut p.lines)
                        .iter_mut()
                        .filter(|l| l.kind == LineKind::Hole)
                        .for_each(|l| l.on = on);
                    Ok(())
                });
            }
            Cmd::Round => self.each_part(|p| p.finish.round = !p.finish.round),
            Cmd::Lock => self.settings(|s| s.lock_ratio = !s.lock_ratio),
            Cmd::Dims => self.settings(|s| s.show_dims = !s.show_dims),
            Cmd::FollowGlobal => {
                let ids = self.parts.clone();
                if ids.is_empty() {
                    return Err("先に部品を選んでください。".into());
                }
                if let Some((_, erased)) = self.rescale(|d| {
                    ids.iter().for_each(|id| d.follow_global(*id));
                    Ok(())
                }) && erased > 0
                {
                    self.say(erased_note(erased));
                }
            }
            Cmd::MeasureAll | Cmd::MeasureSource | Cmd::MeasurePart => self.scale(cmd)?,
            Cmd::LineOn | Cmd::LineOff | Cmd::LineKind => {
                let (id, lines) = (self.part_id()?, self.lines.clone());
                if lines.is_empty() {
                    return Err("先に「線を選ぶ」で線を選んでください。".into());
                }
                self.edit(|d| {
                    let p = d.part_mut(id).ok_or("部品がありません。")?;
                    for l in Arc::make_mut(&mut p.lines)
                        .iter_mut()
                        .filter(|l| lines.contains(&l.id))
                    {
                        let was = (l.on, l.kind);
                        match cmd {
                            Cmd::LineOn => l.on = true,
                            Cmd::LineOff => l.on = false,
                            // 閉じていない線は、切り込みにしかできない
                            // ハーフカットとペンは、外形や穴にはならない
                            _ if l.kind.work() != Work::Cut => {}
                            _ if !l.path.closed => l.kind = LineKind::Slit,
                            _ => {
                                l.kind = if l.kind == LineKind::Hole {
                                    LineKind::Outer
                                } else {
                                    LineKind::Hole
                                }
                            }
                        }
                        // 認識した線の使い方を変えたのも、手直しに数える
                        l.edited |= l.traced && was != (l.on, l.kind);
                    }
                    Ok(())
                });
            }
            Cmd::Smooth | Cmd::Tidy => self.tidy(cmd == Cmd::Smooth)?,
            Cmd::LinesClear => self.clear_lines(),
            Cmd::PutRect => {
                let (w, h) = (
                    self.size_of(Field::ShapeW, "幅")?,
                    self.size_of(Field::ShapeH, "高さ")?,
                );
                self.new_shape(Path::rect(Rect::new(pt(0.0, 0.0), pt(w, h))), false);
            }
            Cmd::PutCircle => {
                let d = self.size_of(Field::ShapeD, "直径")?;
                self.new_shape(Path::circle(pt(0.0, 0.0), d / 2.0), false);
            }
            Cmd::PutLine => {
                let len = self.size_of(Field::LineLen, "長さ")?;
                let half = turned_by(self.angle(Field::LineAngle)?) * (len / 2.0);
                let on = self.part().filter(|p| p.text.is_none() && !p.origin);
                let middle = on.and_then(|p| {
                    let b = self.doc.outline_box(p).or_else(|| self.doc.extent(p))?;
                    Some((p.id, self.doc.to_sheet(p).apply(b.center())))
                });
                let line = |c: Pt| Path::poly([c - half, c + half], false);
                match middle {
                    Some((id, c)) => self.put_line(id, line(c)),
                    None => self.new_shape(line(pt(0.0, 0.0)), false),
                }
            }
            Cmd::Perforate => {
                let (id, lines) = (self.part_id()?, self.lines.clone());
                let cut = self.size_of(Field::DashCut, "切る長さ")?;
                let keep = self.size_of(Field::DashKeep, "残す長さ")?;
                if let Some(new) = self.edit(|d| d.perforate(id, &lines, cut, keep)) {
                    let what = if self.step == Step::Pen { "破線" } else { "ミシン目" };
                    self.say(format!("{what}にしました（{} 本）。", new.len()));
                    self.lines = new;
                }
            }
            Cmd::Repeat => {
                let (id, lines) = (self.part_id()?, self.lines.clone());
                let gap = self.size_of(Field::RepeatGap, "間隔")?;
                let step = turned_by(self.angle(Field::RepeatAngle)?) * gap;
                let count = input::number(&self.form(Field::RepeatCount))?.round() as usize;
                if let Some(all) = self.edit(|d| d.repeat_lines(id, &lines, step, count)) {
                    self.say(format!("{count} 組に並べました。"));
                    self.lines = all;
                }
            }
            Cmd::Knife
            | Cmd::LineWork
            | Cmd::Inset
            | Cmd::OutWork
            | Cmd::RuleBy
            | Cmd::RuleAnswer
            | Cmd::RuleColorCut
            | Cmd::RuleColorHalf
            | Cmd::RuleColorPen
            | Cmd::RuleKeep
            | Cmd::RuleMarks
            | Cmd::RuleReset
            | Cmd::SortBy
            | Cmd::SortRow
            | Cmd::SortLearn
            | Cmd::SortDo => self.work_command(cmd, index)?,
            Cmd::Theme => self.settings(|s| s.light = index == 1),
            // 番号は押した行の部品。選んでいる中の 1 つなら、選んでいる全部を同じにする
            Cmd::Label => {
                let row = if id == 0 { self.part_id()? } else { id };
                let part = self.doc.part(row).ok_or("部品がありません。")?;
                let on = part.label.is_none();
                let ids = if self.parts.contains(&row) {
                    self.parts.clone()
                } else {
                    vec![row]
                };
                self.set_labels(&ids, on);
            }
            Cmd::LabelAll | Cmd::LabelNone => {
                // 名札は文字の部品には付けない。外すときは全部
                let on = cmd == Cmd::LabelAll;
                let parts = self.doc.parts.iter();
                let ids: Vec<Id> = parts
                    .filter(|p| !on || p.text.is_none())
                    .map(|p| p.id)
                    .collect();
                self.set_labels(&ids, on);
            }
            Cmd::LabelDirection => self.each_part(|p| {
                if let Some(l) = &mut p.label {
                    l.direction = !l.direction;
                }
            }),
            Cmd::LabelOutput => self.each_part(|p| {
                if let Some(l) = &mut p.label {
                    l.output = !l.output;
                }
            }),

            Cmd::SplitOn | Cmd::Suggest | Cmd::Equal => self.divide(cmd)?,
            Cmd::SplitOff => self.each_part(|p| p.split = None),
            Cmd::Paper => {
                let range = self.set.range;
                let paper = index
                    .checked_sub(1)
                    .and_then(|i| PAPERS.get(i))
                    .map_or(range, |p| (p.1, p.2));
                self.settings(|s| {
                    s.paper = paper;
                    s.paper_choice.clear();
                });
                if self.part().is_some_and(|p| p.split.is_some()) {
                    self.split_edit(|s| {
                        s.paper = paper;
                        Ok(())
                    });
                }
            }
            Cmd::JointX | Cmd::JointY => {
                let id = self.part_id()?;
                let b = self.cut_bounds(id).ok_or("カット線がありません。")?;
                let (x, overlap) = (cmd == Cmd::JointX, self.set.overlap);
                self.split_edit(|s| {
                    let len = if x { b.w() } else { b.h() };
                    let list = if x { &mut s.x } else { &mut s.y };
                    // いちばん広い所の真ん中に足す
                    let mut at: Vec<f64> = list.iter().map(|j| j.at).chain([0.0, len]).collect();
                    at.sort_by(f64::total_cmp);
                    let gap = at
                        .windows(2)
                        .max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])));
                    let mid = gap.map_or(len / 2.0, |g| (g[0] + g[1]) / 2.0);
                    list.push(Joint {
                        at: mid.round().max(1.0),
                        overlap,
                        marks: vec![],
                    });
                    list.sort_by(|a, b| a.at.total_cmp(&b.at));
                    cut::validate(s, (b.w(), b.h()))
                });
            }
            Cmd::JointDelete => self.split_edit(|s| {
                if index < s.x.len() {
                    s.x.remove(index);
                } else if index - s.x.len() < s.y.len() {
                    s.y.remove(index - s.x.len());
                }
                Ok(())
            }),
            Cmd::PrintKind
            | Cmd::PrintFacing
            | Cmd::PrintPreset
            | Cmd::PrintArrange
            | Cmd::PrintTarget
            | Cmd::PrintPicture
            | Cmd::PrintOutline
            | Cmd::PrintCut
            | Cmd::PrintLabel
            | Cmd::PrintText
            | Cmd::PrintNumber
            | Cmd::PrintFrame
            | Cmd::PrintCross
            | Cmd::PrintRuler
            | Cmd::PrintMaterial
            | Cmd::SheetTurn
            | Cmd::SheetA4
            | Cmd::SheetA3
            | Cmd::SheetDelete
            | Cmd::SheetAdd
            | Cmd::SheetRenumber => self.print_command(cmd, index)?,
            Cmd::GoIssue => {
                let found = if self.out == Out::Pdf {
                    self.print_view().issues.get(index).and_then(|i| i.at)
                } else {
                    self.job().issues.get(index).and_then(|i| i.at)
                };
                if let Some(at) = found {
                    let r = Rect::new(at, at).grow(40.0);
                    self.sheet_view = View::fit(self.size, r);
                    self.auto_fit = false;
                }
            }
            Cmd::OnlySelected => {
                self.only_selected = !self.only_selected;
                self.stale();
            }
            Cmd::SquareSize => self.square = index.min(SQUARES.len() - 1),
            Cmd::SquareAdjust => self.square_adjust = !self.square_adjust,
            Cmd::MaterialChoose => {
                let name = index
                    .checked_sub(1)
                    .and_then(|i| self.set.materials.get(i))
                    .map(|m| m.name.clone());
                self.settings(|s| s.material = name.unwrap_or_default());
            }
            Cmd::MaterialDialog => {
                let name = self.set.material.clone();
                self.put(Field::MaterialName, name);
                self.put(Field::GotW, "");
                self.put(Field::GotH, "");
                self.dialog = Dialog::Material;
            }
            Cmd::MaterialSave => {
                let v = |f| self.mm(f);
                let (want, got) = (
                    (v(Field::WantW)?, v(Field::WantH)?),
                    (v(Field::GotW)?, v(Field::GotH)?),
                );
                let m = self
                    .set
                    .material()
                    .measured(&self.form(Field::MaterialName), want, got)?;
                self.say(format!(
                    "「{}」の補正を保存しました。横 {:.3}%、縦 {:.3}%。",
                    m.name,
                    m.x * 100.0,
                    m.y * 100.0
                ));
                self.settings(|s| s.put_material(m));
                self.dialog = Dialog::None;
            }
            Cmd::MaterialDelete => self.settings(|s| {
                s.materials.retain(|m| m.name != s.material);
                s.material.clear();
            }),
            Cmd::MachineDialog
            | Cmd::SettingsOpen
            | Cmd::SettingsTab
            | Cmd::EntryPick
            | Cmd::EntryAdd
            | Cmd::EntrySave
            | Cmd::EntryRemove
            | Cmd::EntryDefault
            | Cmd::EntryUse
            | Cmd::EntryOverwrite
            | Cmd::SheetChoose
            | Cmd::KeepDxf
            | Cmd::KeepPdf
            | Cmd::PdirDefault
            | Cmd::ResetAsk => self.config_command(cmd, index)?,
            Cmd::MeasureDir => {
                self.measure_dir = [Dir::Free, Dir::Flat, Dir::Upright, Dir::Slant][index.min(3)];
                if let [a, b] = self.measure[..] {
                    let raw = match self.measure_raw {
                        Some((got, raw)) if got == b => raw,
                        _ => b,
                    };
                    let got = aimed(a, raw, self.measure_dir, false);
                    self.measure_raw = Some((got, raw));
                    self.measure[1] = got;
                }
            }
            Cmd::ResetSettings => {
                // 測って作った補正は、初期値に戻しても消さない
                self.settings(|s| {
                    *s = Settings {
                        materials: std::mem::take(&mut s.materials),
                        material: std::mem::take(&mut s.material),
                        lenses: std::mem::take(&mut s.lenses),
                        sizes: std::mem::take(&mut s.sizes),
                        folder: std::mem::take(&mut s.folder),
                        ranges: std::mem::take(&mut s.ranges),
                        range_default: std::mem::take(&mut s.range_default),
                        sheets: std::mem::take(&mut s.sheets),
                        sheet_default: std::mem::take(&mut s.sheet_default),
                        pattern_dir: std::mem::take(&mut s.pattern_dir),
                        guide_seen: std::mem::take(&mut s.guide_seen),
                        ..Settings::default()
                    };
                    // 大きさは、登録の初期値へ戻す
                    s.start_new();
                });
                let sheet = self.set.sheet;
                if self.dialog == Dialog::SettingsReset {
                    self.dialog = Dialog::Settings;
                }
                self.sheet(sheet);
                self.say("設定を初期値に戻しました。材料の補正・レンズ・登録した大きさ・パターンの保存先は残しています。");
            }
            // ファイルやクリップボードを使う命令は、main.rs で扱う
            Cmd::OpenFiles
            | Cmd::GuideNext
            | Cmd::GuideBack
            | Cmd::GuideQuit
            | Cmd::GuideAgain
            | Cmd::OpenWork
            | Cmd::Paste
            | Cmd::Save
            | Cmd::SaveAs
            | Cmd::LensPhotos
            | Cmd::LensSheet
            | Cmd::Export
            | Cmd::PrintSave
            | Cmd::PrintNow
            | Cmd::SquareSave
            | Cmd::RuleProbe
            | Cmd::OffsetSave
            | Cmd::ChecksSave
            | Cmd::AnswerSave
            | Cmd::AnswerDiscard
            | Cmd::Copy
            | Cmd::RestoreOpen
            | Cmd::RestoreDrop
            | Cmd::PatternFolder
            | Cmd::PdirChange
            | Cmd::SettingsFolder
            // 外形の認識の画面の命令は、先に recognize.rs で扱っている
            | Cmd::Mask
            | Cmd::ClearStrokes
            | Cmd::Recognize
            | Cmd::RecogPrev
            | Cmd::RecogNext
            | Cmd::RecogApply
            | Cmd::RecogQuit
            | Cmd::RecogDiscard
            | Cmd::Github
            | Cmd::UpdateCheck
            | Cmd::UpdatePage => {}
        }
        Ok(())
    }

    pub fn close_dialog(&mut self) {
        // 設定画面の上に出した確かめは、設定画面へ戻る
        self.dialog = match self.dialog {
            Dialog::SettingsEntry | Dialog::SettingsReset => Dialog::Settings,
            _ => Dialog::None,
        };
        self.then = None;
        self.pending = None;
        self.pdf = None;
        self.waiting_dxf = None;
        self.sorting = None;
    }

    fn delete(&mut self) {
        if self.in_image() {
            return;
        }
        if matches!(self.tool, Tool::Points | Tool::AddPoint)
            && !self.points.is_empty()
            && let (Some(part), Some(line)) =
                (self.parts.first().copied(), self.lines.first().copied())
        {
            let picked = std::mem::take(&mut self.points);
            self.edit(|d| {
                let mut ok = false;
                d.change_line(part, line, |p| {
                    let new = p.remove_all(&picked);
                    ok = new.is_some();
                    new.unwrap_or_else(|| p.clone())
                });
                ok.then_some(()).ok_or("これ以上点を消すと、形がなくなります。線ごと消すときは「線を選ぶ」を使ってください。".into())
            });
        } else if (matches!(self.tool, Tool::Lines | Tool::Points | Tool::AddPoint)
            || self.parts.first().is_some_and(|p| self.pinned(*p)))
            && !self.lines.is_empty()
        {
            let Some(part) = self.parts.first().copied() else {
                return;
            };
            let list: Vec<(Id, Id)> = self.lines.iter().map(|l| (part, *l)).collect();
            if let Some(n) = self.erase(&list) {
                self.say(format!("線を {n} 本消しました。"));
            }
        } else if self.tool == Tool::Points {
            self.warn("消す点か線を選んでください。");
        } else if !self.parts.is_empty() {
            let mut ids = self.parts.clone();
            ids.retain(|id| !self.pinned(*id));
            let pinned = ids.len() < self.parts.len();
            const LATER: &str = "部品を消すのは「切り抜き・配置」でできます。";
            if ids.is_empty() {
                self.say(LATER);
            } else {
                self.edit(|d| {
                    ids.iter().for_each(|id| d.remove_part(*id));
                    Ok(())
                });
                let note = if pinned { LATER } else { "" };
                self.say(format!(
                    "部品を {} 個消しました。画像は一覧に残っています。{note}",
                    ids.len()
                ));
            }
        }
        self.clean();
    }

    fn align(&mut self, cmd: Cmd) -> Result<(), String> {
        let ids = self.parts.clone();
        let mut list = Vec::new();
        for id in &ids {
            if let Some(b) = self
                .cut_bounds(*id)
                .or_else(|| self.doc.bounds(self.doc.part(*id)?))
            {
                list.push((*id, b));
            }
        }
        // 1 つだけなら、カット範囲に合わせる
        let range = Rect::new(
            pt(0.0, self.doc.sheet.1 - self.set.range.1),
            pt(self.set.range.0, self.doc.sheet.1),
        );
        let all = match list.len() {
            0 => return Err("先に部品を選んでください。".into()),
            1 => range,
            _ => list
                .iter()
                .map(|l| l.1)
                .reduce(Rect::union)
                .unwrap_or(range),
        };
        self.edit(|d| {
            for (id, b) in &list {
                let by = match cmd {
                    Cmd::AlignLeft => pt(all.min.x - b.min.x, 0.0),
                    Cmd::AlignCenter => pt(all.center().x - b.center().x, 0.0),
                    Cmd::AlignRight => pt(all.max.x - b.max.x, 0.0),
                    Cmd::AlignTop => pt(0.0, all.min.y - b.min.y),
                    Cmd::AlignMiddle => pt(0.0, all.center().y - b.center().y),
                    _ => pt(0.0, all.max.y - b.max.y),
                };
                if let Some(p) = d.part_mut(*id) {
                    p.pos = p.pos + by;
                }
            }
            Ok(())
        });
        Ok(())
    }

    fn trace(&mut self, all: bool) -> Result<(), String> {
        let can = |p: &&Part| self.doc.picture(p).is_some();
        let ids: Vec<Id> = if all {
            self.doc
                .parts
                .iter()
                .filter(can)
                .filter(|p| !p.origin)
                .map(|p| p.id)
                .collect()
        } else {
            self.parts
                .iter()
                .filter_map(|id| self.doc.part(*id))
                .filter(can)
                .map(|p| p.id)
                .collect()
        };
        if ids.is_empty() {
            return Err(if all {
                "外形を認識する画像がありません。"
            } else {
                "画像の部品を選んでください。図面の線は、認識しなくても使えます。"
            }
            .into());
        }
        let edited = ids.iter().filter_map(|id| self.doc.part(*id));
        if edited
            .flat_map(|p| p.lines.iter())
            .any(|l| l.traced && l.edited)
        {
            self.trace_ask = ids;
            self.dialog = Dialog::TraceReplace;
            return Ok(());
        }
        self.trace_parts(&ids, false);
        Ok(())
    }

    /// `keep` なら、手で直した認識線を残す。
    fn trace_parts(&mut self, ids: &[Id], keep: bool) {
        let counts = self.edit(|d| d.trace_all(ids, keep));
        let Some(counts) = counts else { return };
        self.lines.clear();
        let none = ids.iter().zip(&counts).filter(|c| *c.1 == 0).count();
        let sum: usize = counts.iter().sum();
        if none > 0 {
            self.warn(format!("{none} 個の部品で、外形が見つかりませんでした。「外形を認識…」で、しきい値か白黒の入れ替えを変えてください。"));
        } else if sum > ids.len() * 20 {
            self.warn(format!("外形が {sum} 個見つかりました。ごみが多いときは「外形を認識…」で、ごみ取りを強くしてください。"));
        } else {
            self.say(format!("外形を {sum} 個見つけました。"));
        }
    }

    fn scale(&mut self, cmd: Cmd) -> Result<(), String> {
        let (Some(a), Some(b)) = (self.measure.first().copied(), self.measure.get(1).copied())
        else {
            return Err("「2 点を測る」で、長さの分かる 2 点を選んでください。".into());
        };
        let (now, mm) = (a.dist(b), self.size_of(Field::Measure, "実寸")?);
        if now * self.sheet_view.zoom < 1.0 {
            return Err("2 点が近すぎます。離れた 2 点を選んでください。".into());
        }
        let part = self.parts.first().copied();
        match cmd {
            Cmd::MeasureAll => {
                let done = self.rescale(|d| Ok(d.scale_all(mm / now)));
                self.measure_done = done.is_some();
                if let Some((kept, erased)) = done {
                    let note = if kept > 0 {
                        format!(" 個別に決めた {kept} 個は変えていません。")
                    } else {
                        String::new()
                    };
                    if erased > 0 {
                        self.say(format!("{}{note}", erased_note(erased)));
                    } else {
                        self.say(format!("全体の縮尺を決めました。{note}"));
                    }
                }
                self.measure.clear();
            }
            Cmd::MeasureSource => {
                let part = part.ok_or("縮尺を決める画像の部品を選んでください。")?;
                let p = self.doc.part(part).ok_or("部品がありません。")?;
                let source = p.source;
                if self.doc.source(source).is_none_or(|s| s.image.is_none()) {
                    return Err("画像の部品を選んでください。".into());
                }
                if p.own.is_some() {
                    return Err("この部品は個別に寸法を決めています。先に「全体の縮尺に戻す」を押してください。".into());
                }
                let back = self
                    .doc
                    .to_sheet(p)
                    .inverse()
                    .ok_or("部品の大きさが 0 です。")?;
                let done =
                    self.rescale(|d| d.scale_source(source, back.apply(a), back.apply(b), mm));
                self.measure.clear();
                self.recall_measure();
                self.measure_done = done.is_some();
                if let Some((_, erased)) = done {
                    self.say_sized(
                        erased,
                        "この画像の縮尺を決めました。2 点を動かしてもう一度押すと、直せます。",
                    );
                }
            }
            _ => {
                let part = part.ok_or("寸法を変える部品を選んでください。")?;
                let done = self.rescale(|d| d.resize_by_points(part, now, mm));
                self.measure_done = done.is_some();
                self.measure.clear();
                if let Some((_, erased)) = done {
                    self.say_sized(erased, "選んだ部品だけの寸法を決めました。");
                }
            }
        }
        self.after_import();
        Ok(())
    }

    fn tidy(&mut self, smooth: bool) -> Result<(), String> {
        let tol = self.size_of(
            if smooth { Field::Smooth } else { Field::Tidy },
            "動いてよい幅",
        )?;
        let ids = if self.lines.is_empty() {
            self.parts.clone()
        } else {
            vec![self.part_id()?]
        };
        let cut = |id: &Id| !self.doc.part(*id).is_some_and(Part::is_print_text);
        let ids: Vec<Id> = ids.into_iter().filter(cut).collect();
        if ids.is_empty() {
            return Err("先に部品か線を選んでください。".into());
        }
        let chosen = self.lines.clone();
        let pen = self.step == Step::Pen;
        let touches = |k: LineKind| pen == (k == LineKind::Pen);
        let most = self.edit(|d| {
            let mut most = 0.0f64;
            for id in &ids {
                let p = d.part(*id).ok_or("部品がありません。")?;
                let on = p.lines.iter().filter(|l| {
                    if chosen.is_empty() {
                        l.on && touches(l.kind)
                    } else {
                        chosen.contains(&l.id)
                    }
                });
                let lines: Vec<Id> = on.map(|l| l.id).collect();
                if lines.is_empty() {
                    return Err(if pen {
                        "ペン線がありません。先に線を書いてください。"
                    } else {
                        "カット線がありません。先に外形を認識してください。"
                    }
                    .into());
                }
                most = most.max(d.tidy(*id, &lines, |l| {
                    if smooth {
                        fit::smooth(l, tol)
                    } else {
                        fit::regularize(l, tol)
                    }
                })?);
            }
            Ok(most)
        });
        if let Some(m) = most {
            self.say(format!(
                "{}ました。動いた最大の幅は {m:.2} mm です。",
                if smooth {
                    "滑らかにし"
                } else {
                    "形を整え"
                }
            ));
        }
        self.points.clear();
        Ok(())
    }

    fn divide(&mut self, cmd: Cmd) -> Result<(), String> {
        let id = self.part_id()?;
        let p = self.doc.part(id).ok_or("部品がありません。")?;
        if !self.doc.decided(p) {
            return Err("先に縮尺を「切り抜き・配置」で決めてください。".into());
        }
        let lines = output::final_lines(&self.doc, p);
        let region = output::region_of(&lines);
        let b = region
            .bounds()
            .ok_or("カット線がありません。先に外形を認識してください。")?;
        let s = &self.set;
        let paper = s.paper;
        let mut new = p.split.clone().unwrap_or(Split {
            x: vec![],
            y: vec![],
            paper,
            mark_len: s.mark_len,
            mark_count: s.mark_count,
            mark_inset: s.mark_inset,
        });
        if cmd == Cmd::Equal {
            let n = |f| -> Result<usize, String> {
                match input::number(&self.form(f))? {
                    v if (1.0..=50.0).contains(&v) && v.fract() == 0.0 => Ok(v as usize),
                    _ => Err("枚数は、1〜50 の整数にしてください。".into()),
                }
            };
            new.x = cut::equal(b.w(), n(Field::Cols)?, s.overlap);
            new.y = cut::equal(b.h(), n(Field::Rows)?, s.overlap);
        } else {
            // 紙とカット範囲の小さいほうに、補正を掛けた後でも収める
            let m = s.material();
            let limit = (paper.0.min(s.range.0) / m.x, paper.1.min(s.range.1) / m.y);
            (new.x, new.y) = cut::suggest(&region, limit, s.overlap)?;
        }
        cut::validate(&new, (b.w(), b.h()))?;
        let n = (new.x.len() + 1) * (new.y.len() + 1);
        self.edit(|d| {
            d.part_mut(id).ok_or("部品がありません。")?.split = Some(new);
            Ok(())
        });
        self.say(if n == 1 {
            "紙に収まるので、分けなくても切れます。分けるときは「等分」か「線を足す」を使ってください。".to_string()
        } else {
            format!("{n} 枚に分けました。青い線を動かすと、分ける位置を変えられます。")
        });
        Ok(())
    }

    fn sheet(&mut self, s: (f64, f64)) {
        let h = self.doc.sheet.1;
        self.edit(|d| {
            d.sheet = s;
            // 左下を動かさない
            d.parts.iter_mut().for_each(|p| p.pos.y += s.1 - h);
            Ok(())
        });
        self.settings(|x| x.sheet = s);
        if !self.in_image() {
            self.fit();
        }
    }

    pub fn set(&mut self, f: Field, n: i32, text: &str) {
        if let Err(e) = self.try_set(f, n.max(0) as usize, text) {
            self.warn(e);
        }
        self.clean();
        self.sync_print();
        self.sync_patterns();
    }

    fn try_set(&mut self, f: Field, n: usize, text: &str) -> Result<(), String> {
        let positive = |v: f64| {
            if v > 0.0 {
                Ok(v)
            } else {
                Err("0 より大きい値にしてください。".to_string())
            }
        };
        match f {
            Field::PrintOverlap
            | Field::PrintMargin
            | Field::CustomW
            | Field::CustomH
            | Field::PaperX
            | Field::PaperY => self.print_field(f, text)?,
            Field::Threshold if self.recog.is_some() => {
                let v = input::number(text)?.round().clamp(1.0, 255.0) as u8;
                self.recog_edit(Some(f), |i| {
                    i.bin.threshold = v;
                    i.bin.auto = false;
                });
            }
            Field::Spot | Field::Fill if self.recog.is_some() => {
                let v = input::number(text)?.round();
                if !(0.0..=1e7).contains(&v) {
                    return Err("0 以上の画素数にしてください。".into());
                }
                self.recog_edit(None, |i| {
                    if f == Field::Spot {
                        i.bin.min_spot = v as u32
                    } else {
                        i.bin.min_hole = v as u32
                    }
                });
            }
            Field::Brush if self.recog.is_some() => {
                positive(input::number(text)?)?;
                self.put(f, text);
            }
            _ if self.recog.is_some() => return Err(BUSY.into()),
            Field::TextBody | Field::TextHeight => self.set_text_field(f, text)?,
            Field::Threshold => {
                let v = input::number(text)?.round().clamp(1.0, 255.0) as u8;
                let id = self.image_id().ok_or("先に画像を選んでください。")?;
                self.edit_run(f, |d| {
                    let image = d.source_mut(id).and_then(|s| s.image.as_mut());
                    if let Some(b) = image.and_then(|i| i.silhouette.as_mut()) {
                        b.threshold = v;
                        b.auto = false;
                    }
                });
            }
            Field::Spot | Field::Fill => {
                let v = input::number(text)?.round();
                if !(0.0..=1e7).contains(&v) {
                    return Err("0 以上の画素数にしてください。".into());
                }
                self.silhouette_edit(|b| {
                    if f == Field::Spot {
                        b.min_spot = v as u32
                    } else {
                        b.min_hole = v as u32
                    }
                });
            }
            Field::Brush => {
                positive(input::number(text)?)?;
                self.put(f, text);
            }
            Field::PosX | Field::PosY => {
                let v = input::mm(text)?;
                let id = self.part_id()?;
                let b = self.place_of(id).ok_or("部品がありません。")?;
                let by = if f == Field::PosX {
                    pt(v - b.0, 0.0)
                } else {
                    pt(0.0, b.1 - v)
                };
                self.each_part(|p| p.pos = p.pos + by);
            }
            Field::Rot => {
                let v = input::number(text)?;
                self.each_part(|p| p.rot = tidy_angle(v));
            }
            Field::Name => {
                // 番号は一覧の行の部品。0 なら選んでいる部品
                let id = match n {
                    0 => self.part_id()?,
                    n => n as Id,
                };
                let name = text.trim().to_string();
                let old = &self.doc.part(id).ok_or("部品がありません。")?.name;
                // 空にしたら、元の名前のまま
                if name.is_empty() || name == *old {
                    return Ok(());
                }
                self.edit(|d| {
                    let p = d.part_mut(id).ok_or("部品がありません。")?;
                    // 空の名札は名前を使うので、そのままでよい
                    if let Some(l) = p.label.as_mut().filter(|l| l.text == p.name) {
                        l.text = name.clone();
                    }
                    p.name = name;
                    Ok(())
                });
            }
            Field::Width | Field::Height => {
                let v = Some(input::mm(text)?);
                let lock = self.set.lock_ratio;
                let (w, h) = if f == Field::Width {
                    (v, None)
                } else {
                    (None, v)
                };
                let ids = self.parts.clone();
                if ids.is_empty() {
                    return Err("先に部品を選んでください。".into());
                }
                let done =
                    self.rescale(|d| ids.iter().try_for_each(|id| d.resize(*id, w, h, lock)));
                if let Some((_, erased)) = done {
                    self.say_sized(erased, "選んだ部品だけの寸法を決めました。");
                }
            }
            Field::LineW | Field::LineH => {
                let v = Some(input::mm(text)?);
                let id = self.part_id()?;
                let line = *self.lines.first().ok_or("線を選んでください。")?;
                let lock = self.set.lock_ratio;
                let (w, h) = if f == Field::LineW {
                    (v, None)
                } else {
                    (None, v)
                };
                self.edit(|d| d.resize_line(id, line, w, h, lock));
            }
            Field::Outer | Field::Hole => {
                let v = input::mm(text)?;
                if v.abs() > 500.0 {
                    return Err("広げる幅は、500 mm までにしてください。".into());
                }
                self.each_part(|p| {
                    if f == Field::Outer {
                        p.finish.outer = v
                    } else {
                        p.finish.hole = v
                    }
                });
            }
            Field::RuleLayer => self.set_rule_name(n, text)?,
            Field::LabelText | Field::LabelHeight | Field::LabelX | Field::LabelY => {
                let v = if f == Field::LabelText {
                    0.0
                } else {
                    input::mm(text)?
                };
                if f == Field::LabelHeight {
                    positive(v)?;
                    self.settings(|s| s.label_height = v);
                }
                self.each_part(|p| {
                    let Some(l) = &mut p.label else { return };
                    match f {
                        Field::LabelText => l.text = text.trim().into(),
                        Field::LabelHeight => l.height = v,
                        Field::LabelX => l.at.x = v,
                        _ => l.at.y = -v,
                    }
                });
            }
            Field::PaperW
            | Field::PaperH
            | Field::MarkLen
            | Field::MarkCount
            | Field::MarkInset => {
                let v = if f == Field::MarkCount {
                    input::number(text)?
                } else {
                    input::mm(text)?
                };
                match f {
                    Field::MarkLen if v < 0.5 => {
                        return Err("合わせ印の長さは、0.5 mm 以上にしてください。".into());
                    }
                    Field::MarkCount if !(2.0..=20.0).contains(&v) || v.fract() != 0.0 => {
                        return Err(
                            "合わせ印は、1 つのつなぎ目に 2〜20 か所にしてください。".into()
                        );
                    }
                    Field::MarkInset if v < 0.0 => return Err("0 以上にしてください。".into()),
                    Field::PaperW | Field::PaperH => {
                        positive(v)?;
                    }
                    _ => {}
                }
                self.settings(|s| match f {
                    Field::PaperW | Field::PaperH => {
                        if f == Field::PaperW {
                            s.paper.0 = v;
                        } else {
                            s.paper.1 = v;
                        }
                        // 数を入れたら、名前の付いた紙ではなくなる
                        s.paper_choice = sizes::FREE.into();
                    }
                    Field::MarkLen => s.mark_len = v,
                    Field::MarkCount => s.mark_count = v as usize,
                    _ => s.mark_inset = v,
                });
                if self.part().is_some_and(|p| p.split.is_some()) {
                    self.split_edit(|s| {
                        match f {
                            Field::PaperW => s.paper.0 = v,
                            Field::PaperH => s.paper.1 = v,
                            Field::MarkLen => s.mark_len = v,
                            Field::MarkCount => s.mark_count = v as usize,
                            _ => s.mark_inset = v,
                        }
                        Ok(())
                    });
                }
            }
            Field::Overlap => {
                let v = input::mm(text)?;
                if v < 0.0 {
                    return Err(
                        "重ね幅は、0 以上にしてください。0 にすると、端どうしを合わせます。".into(),
                    );
                }
                // 分割していれば、全部のつなぎ目を変える
                if self.part().is_some_and(|p| p.split.is_some()) {
                    let b = self
                        .part_id()
                        .ok()
                        .and_then(|id| self.cut_bounds(id))
                        .ok_or("カット線がありません。")?;
                    let rev = self.rev;
                    self.split_edit(|s| {
                        s.x.iter_mut().chain(&mut s.y).for_each(|j| j.overlap = v);
                        cut::validate(s, (b.w(), b.h()))
                    });
                    if rev == self.rev {
                        return Ok(());
                    }
                }
                self.settings(|s| s.overlap = v);
            }
            Field::JointAt | Field::JointOverlap | Field::JointMarks => {
                let list = if f == Field::JointMarks {
                    let parts = text
                        .split(['、', ',', '，', ' ', '　'])
                        .filter(|t| !t.trim().is_empty());
                    parts.map(input::mm).collect::<Result<Vec<_>, _>>()?
                } else {
                    vec![input::mm(text)?]
                };
                if f == Field::JointMarks && list.len() == 1 {
                    return Err(
                        "合わせ印は 2 か所以上にしてください。空にすると自動で決めます。".into(),
                    );
                }
                let id = self.part_id()?;
                let b = self.cut_bounds(id).ok_or("カット線がありません。")?;
                self.split_edit(|s| {
                    let nx = s.x.len();
                    let j = if n < nx {
                        s.x.get_mut(n)
                    } else {
                        s.y.get_mut(n - nx)
                    }
                    .ok_or("つなぎ目がありません。")?;
                    match f {
                        Field::JointAt => j.at = list[0],
                        Field::JointOverlap => j.overlap = list[0],
                        _ => j.marks = list,
                    }
                    s.x.sort_by(|a, b| a.at.total_cmp(&b.at));
                    s.y.sort_by(|a, b| a.at.total_cmp(&b.at));
                    cut::validate(s, (b.w(), b.h()))
                });
            }
            Field::RangeW | Field::RangeH | Field::MinLen => {
                let v = positive(input::mm(text)?)?;
                self.settings(|s| match f {
                    Field::RangeW => s.range.0 = v,
                    Field::RangeH => s.range.1 = v,
                    _ => s.min_len = v,
                });
            }
            Field::SheetW | Field::SheetH => {
                let v = positive(input::mm(text)?)?;
                if !(50.0..=20000.0).contains(&v) {
                    return Err("作業シートは 50〜20000 mm にしてください。".into());
                }
                let s = self.doc.sheet;
                self.sheet(if f == Field::SheetW {
                    (v, s.1)
                } else {
                    (s.0, v)
                });
            }
            Field::Measure => {
                let changed = self.form(f) != text;
                self.put(f, text);
                self.measure_typed = false;
                self.size_of(f, "実寸")?;
                self.measure_typed = true;
                self.measure_done &= !changed;
            }
            Field::PdfRatio => {
                self.put(f, text);
                input::ratio(text)?;
            }
            _ => self.put(f, text),
        }
        Ok(())
    }

    /// 部品の左端と下端 (シートの左下からの mm)。
    pub fn place_of(&mut self, id: Id) -> Option<(f64, f64)> {
        let b = self
            .cut_bounds(id)
            .or_else(|| self.doc.bounds(self.doc.part(id)?))?;
        Some((b.min.x, self.doc.sheet.1 - b.max.y))
    }

    /// 矢印キーで動かす。
    pub fn nudge(&mut self, by: Pt) {
        if self.recog.is_some() {
            return self.warn(BUSY);
        }
        if self.printing() {
            self.nudge_sheet(by);
            return;
        }
        if let Err(e) = self.fixed() {
            self.warn(e);
            return;
        }
        if self.tool == Tool::Lines && !self.lines.is_empty() && !self.in_image() {
            return self.nudge_lines(by);
        }
        let mut ids = self.parts.clone();
        ids.retain(|id| !self.pinned(*id));
        let tool = self.tool == Tool::Select || self.tool == Tool::Lines && self.text().is_some();
        if !ids.is_empty() && !self.in_image() && tool {
            self.edit_run(Field::PosX, |d| {
                for id in &ids {
                    if let Some(p) = d.part_mut(*id) {
                        p.pos = p.pos + by;
                    }
                }
            });
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag != Drag::None
    }

    pub fn export_to(&mut self, file: &FilePath) -> Result<Vec<PathBuf>, String> {
        let job = self.job();
        let dir = file.parent().ok_or("保存先のフォルダがありません。")?;
        let files = output::save(&job, dir, &stem(&file.to_string_lossy()))?;
        self.settings(|s| s.folder = dir.into());
        let first = files[0]
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let more = if files.len() > 1 {
            format!(" ほか {} 個", files.len() - 1)
        } else {
            String::new()
        };
        self.say(format!("「{first}」{more}を保存しました。"));
        Ok(files)
    }
}

/// `angle` 度の向きの、長さ 1 の矢印。0 は右、90 は上 (シートは下が y の正)。
fn turned_by(angle: f64) -> Pt {
    let a = angle.to_radians();
    pt(a.cos(), -a.sin())
}

/// その手順に入ったときの道具。「ペン線」と「カット線」では、線をすぐ動かせるようにする。
fn first_tool(step: Step) -> Tool {
    if matches!(step, Step::Shape | Step::Pen) {
        Tool::Lines
    } else {
        Tool::Select
    }
}

fn tidy_angle(a: f64) -> f64 {
    let a = (a * 1000.0).round() / 1000.0;
    let a = a.rem_euclid(360.0);
    if a > 180.0 { a - 360.0 } else { a }
}

/// 見えている向きで左右 (上下) を入れ替える。回してある部品でも、位置と角度はそのまま。
fn flip(p: &mut Part, x: bool) {
    // 鏡に映すと、回転の向きも逆になる
    p.rot = tidy_angle(-p.rot);
    if x {
        p.flip_x = !p.flip_x
    } else {
        p.flip_y = !p.flip_y
    }
}

#[cfg(test)]
mod tests;
