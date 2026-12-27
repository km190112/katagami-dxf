//! 編集の中身。画面の部品には触れないので、テストから直接動かせる。

use crate::{Cmd, Dialog, Field, Step, Tool};
use katagami_core::cut::{self, Joint, Split};
use katagami_core::doc::{Clip, CutLine, Doc, Finish, Id, Image, Label, LineKind, Part, ScaleBy};
use katagami_core::geom::{Affine, Path, Pt, Rect, pt};
use katagami_core::output::{self, Job, Options};
use katagami_core::photo::{Lens, Tilt, order_corners};
use katagami_core::raster::{Binarize, Field as Bits, Picture, Stroke};
use katagami_core::store::{self, Settings};
use katagami_core::view::View;
use katagami_core::{dxf, fit, input, pdf, photo};
use std::collections::HashMap;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    Measure(usize),
    Corner(usize),
    Brush,
    Joint {
        x: bool,
        i: usize,
        on: bool,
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

type MaskKey = (Id, usize, Binarize);
type CutKey = (usize, Finish, (f64, f64), Pt);

/// 部品ごとの、分割した結果
pub type Splits = Vec<(Id, Result<cut::Pieces, String>)>;

pub struct Editor {
    pub doc: Doc,
    pub set: Settings,
    /// 設定を変えたので、保存が要る
    pub set_dirty: bool,
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    merge: Option<(Field, Instant)>,
    /// 作業の中身を変えるたびに増える
    pub rev: u64,
    pub saved: u64,
    pub path: Option<PathBuf>,

    pub step: Step,
    pub tool: Tool,
    pub dialog: Dialog,
    pub then: Option<Then>,
    pub left_over: Vec<PathBuf>,
    pub pdf: Option<PdfOpen>,
    pub waiting_dxf: Option<(String, Vec<u8>)>,
    pub lens_result: Option<Result<Lens, String>>,

    pub source: Option<Id>,
    pub parts: Vec<Id>,
    pub lines: Vec<Id>,
    pub point: Option<usize>,
    pub draft: Vec<Pt>,
    pub measure: Vec<Pt>,
    pub corners: Vec<Pt>,
    pub hover: Pt,
    pub mask_on: bool,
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
    masks: Option<(MaskKey, Arc<Picture>, u8)>,
    cuts: HashMap<Id, (CutKey, Arc<Vec<CutLine>>)>,
    job: Option<Arc<Job>>,
    split: Option<Arc<Splits>>,
}

fn stem(name: &str) -> String {
    FilePath::new(name)
        .file_stem()
        .map_or(name.into(), |s| s.to_string_lossy().into_owned())
}

impl Editor {
    pub fn new(set: Settings) -> Editor {
        Editor {
            doc: Doc::new(set.sheet),
            set,
            set_dirty: false,
            undo: vec![],
            redo: vec![],
            merge: None,
            rev: 0,
            saved: 0,
            path: None,
            step: Step::Import,
            tool: Tool::Select,
            dialog: Dialog::None,
            then: None,
            left_over: vec![],
            pdf: None,
            waiting_dxf: None,
            lens_result: None,
            source: None,
            parts: vec![],
            lines: vec![],
            point: None,
            draft: vec![],
            measure: vec![],
            corners: vec![],
            hover: pt(0.0, 0.0),
            mask_on: true,
            only_selected: false,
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
            masks: None,
            cuts: HashMap::new(),
            job: None,
            split: None,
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
        let before = self.doc.clone();
        self.merge = None;
        match f(&mut self.doc) {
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
    /// スライダーのように続けて変わる物は、元に戻すときに 1 回にまとめる。
    fn edit_run(&mut self, key: Field, f: impl FnOnce(&mut Doc)) {
        let now = Instant::now();
        let same = self
            .merge
            .is_some_and(|(k, t)| k == key && now - t < Duration::from_secs(2));
        if same {
            f(&mut self.doc);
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
        let lines: Vec<Id> = self
            .parts
            .first()
            .and_then(|p| d.part(*p))
            .map(|p| p.lines.iter().map(|l| l.id).collect())
            .unwrap_or_default();
        self.lines.retain(|l| lines.contains(l));
        let points = self.line().map_or(0, |l| l.v.len());
        self.point = self.point.filter(|i| *i < points);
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
        self.point = None;
        if self.only_selected {
            self.stale();
        }
    }

    // ---- 見え方 ----

    /// 「補正」では、作業シートではなく画像 1 枚を表示する。
    pub fn in_image(&self) -> bool {
        self.step == Step::Correct && self.image().is_some()
    }
    pub fn view(&self) -> View {
        if self.in_image() {
            self.image_view
        } else {
            self.sheet_view
        }
    }
    fn view_mut(&mut self) -> &mut View {
        if self.in_image() {
            &mut self.image_view
        } else {
            &mut self.sheet_view
        }
    }
    /// 「補正」で見せる画像。四隅を選ぶ間は、傾きを直す前の画像。
    pub fn shown(&self) -> Option<&Arc<Picture>> {
        let i = self.image()?;
        if self.tool == Tool::Tilt {
            i.flat.as_ref()
        } else {
            i.pic.as_ref()
        }
    }
    fn whole(&self) -> Rect {
        if self.in_image()
            && let Some(p) = self.shown()
        {
            return p.bounds();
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
        let was = self.in_image();
        self.step = step;
        self.pick(Tool::Select);
        if was != self.in_image() {
            self.fit();
        }
    }
    pub fn pick(&mut self, tool: Tool) {
        let tilt = self.tool == Tool::Tilt || tool == Tool::Tilt;
        self.tool = tool;
        self.draft.clear();
        self.point = None;
        self.drag = Drag::None;
        if tool != Tool::Measure {
            self.measure.clear();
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
        if matches!(tool, Tool::Paint | Tool::Erase) {
            self.mask_on = true;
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
            );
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
        match dxf::read(&bytes, unit) {
            Ok(r) => {
                let up = Affine::scale(1.0, -1.0);
                let paths: Vec<(Path, bool)> = r
                    .paths
                    .iter()
                    .map(|p| (p.transform(&up, 0.005), p.closed))
                    .collect();
                let count = paths.len();
                let id = self.edit(|d| {
                    d.add_lines(&stem(name), paths, false)
                        .ok_or("使える線がありません。".into())
                });
                let Some(id) = id else {
                    return Err(std::mem::take(&mut self.message));
                };
                self.select(id, false);
                let mut text = format!("「{name}」から線を {count} 本取り込みました。");
                if !r.skipped.is_empty() {
                    let list: Vec<String> = r
                        .skipped
                        .iter()
                        .map(|(k, n)| format!("{k} {n} 個"))
                        .collect();
                    text += &format!("読めなかった図形: {}。", list.join("、"));
                }
                text += "いちばん外の線だけをカット線にしました。";
                self.message = text;
                self.alert = !r.skipped.is_empty();
                self.after_import();
                Ok(())
            }
            Err(dxf::DxfError::NoUnit) => {
                self.waiting_dxf = Some((name.into(), bytes));
                self.dialog = Dialog::DxfUnit;
                Ok(())
            }
            Err(dxf::DxfError::Broken(e)) => Err(e),
        }
    }

    fn add_picture(&mut self, name: &str, image: Image, mm: Option<f64>) {
        let added = self.edit(|d| {
            let new = d.add_image(name, image, mm);
            d.fits()?;
            Ok(new)
        });
        if let Some((source, part)) = added {
            self.select(part, false);
            self.source = Some(source);
        }
        self.after_import();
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
    /// 写し取った部品を、画像・カット線・寸法ごと置く。
    pub fn paste_parts(&mut self) -> Result<(), String> {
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
        );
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
                let (count, texts) = (r.paths.len(), r.texts);
                let k = Affine::scale(ratio, ratio);
                // 破線は中心線や折り線のことが多いので、初めはカット線にしない
                let paths = r
                    .paths
                    .into_iter()
                    .map(|(p, dashed)| (p.transform(&k, 0.005), p.closed && !dashed))
                    .collect();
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
                self.say(format!("線を {count} 本取り込みました。いちばん外の線だけをカット線にしました。{note}要る線は「外形・寸法」で選べます。"));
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
        );
        Ok(())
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
    /// 作業ファイルを開く。失敗したら、今の作業は変わらない。
    pub fn open_work(&mut self, path: &FilePath, restored: bool) -> Result<(), String> {
        let bytes = std::fs::read(path)
            .map_err(|_| "作業ファイルを読めませんでした。場所と名前を確かめてください。")?;
        let doc = store::unpack(&bytes)?;
        let (set, size) = (self.set.clone(), self.size);
        *self = Editor {
            doc,
            size,
            ..Editor::new(set)
        };
        self.step = if self.doc.parts.iter().any(|p| !p.lines.is_empty()) {
            Step::Shape
        } else {
            Step::Arrange
        };
        if restored {
            self.rev = 1;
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
            .find(|p| p.lines.iter().any(|l| l.on))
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
        if let Some((k, v)) = self.cuts.get(&id)
            && *k == key
        {
            return v.clone();
        }
        let v = Arc::new(self.doc.finished(p));
        self.cuts.insert(id, (key, v.clone()));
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
    /// 白黒にした画像と、使ったしきい値。
    pub fn mask(&mut self) -> Option<(Arc<Picture>, u8)> {
        let id = self.image_id()?;
        let i = self.doc.source(id)?.image.as_ref()?;
        let pic = i.pic.as_ref()?;
        let key = (id, Arc::as_ptr(pic) as usize, i.bin.clone());
        if self.masks.as_ref().is_none_or(|m| m.0 != key) {
            let f = Bits::new(pic, &i.bin, None)?;
            let shown = Arc::new(Picture::new(pic.w(), pic.h(), f.mask())?);
            self.masks = Some((key, shown, f.threshold));
        }
        self.masks.as_ref().map(|m| (m.1.clone(), m.2))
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
        match self.tool {
            Tool::Select if self.in_image() => self.drag = Drag::Pan,
            Tool::Select => self.down_select(q, near, mods),
            Tool::Lines => match self.line_at(q, near) {
                Some((part, line)) => self.pick_line(part, line, mods.ctrl || mods.shift),
                None => {
                    if !(mods.ctrl || mods.shift) {
                        self.lines.clear();
                    }
                    self.drag = Drag::Band {
                        from: q,
                        add: mods.ctrl || mods.shift,
                    };
                }
            },
            Tool::Points => self.down_points(q, near, double),
            Tool::CropRect | Tool::CropFree | Tool::Rect | Tool::Circle => {
                self.draft = vec![q];
                self.drag = Drag::Draw { from: q };
            }
            Tool::CropPoly | Tool::Poly | Tool::Polyline => {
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
                    self.measure.push(q);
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

    fn down_select(&mut self, q: Pt, near: f64, mods: Mods) {
        if self.step == Step::Output
            && let Some((x, i)) = self.joint_at(q, near)
        {
            self.drag = Drag::Joint { x, i, on: false };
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
            .filter(|p| self.doc.hit(p, q, near))
            .collect();
        let hit = hits
            .iter()
            .find(|p| !p.origin)
            .or(hits.first())
            .map(|p| p.id);
        match hit {
            Some(id) => {
                if mods.ctrl || mods.shift || !self.parts.contains(&id) {
                    self.select(id, mods.ctrl || mods.shift);
                }
                let start = self
                    .parts
                    .iter()
                    .filter_map(|p| Some((*p, self.doc.part(*p)?.pos)))
                    .collect();
                self.drag = Drag::Move {
                    from: q,
                    start,
                    on: false,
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

    fn down_points(&mut self, q: Pt, near: f64, double: bool) {
        let hit = self.vertex_at(q, near);
        if let Some(i) = hit {
            self.point = Some(i);
            let v = self.line().and_then(|l| l.v.get(i)).map(|v| v.p);
            if let (Some(m), Some(v)) = (self.part().map(|p| self.doc.to_sheet(p)), v) {
                self.drag = Drag::Vertex {
                    off: m.apply(v) - q,
                    on: false,
                };
            }
            return;
        }
        let Some((part, line)) = self.line_at(q, near) else {
            self.point = None;
            return;
        };
        if self.lines != [line] || self.parts.first() != Some(&part) {
            self.pick_line(part, line, false);
        } else if double && let Some(at) = self.back(part, q) {
            let i = self.edit(|d| {
                let mut new = None;
                d.change_line(part, line, |p| {
                    let mut p = p.clone();
                    new = p.insert_near(at);
                    p
                });
                new.ok_or("点を足せませんでした。".into())
            });
            self.point = i;
            self.say("点を足しました。そのまま動かせます。");
        }
    }

    pub fn moved(&mut self, at: Pt, shift: bool) {
        let step = at - self.last;
        self.last = at;
        let q = self.view().to_sheet(at);
        self.hover = q;
        // 選んだだけのつもりのクリックで、物を動かさない
        let still = at.dist(self.pressed) < 4.0;
        match self.drag.clone() {
            Drag::Move { on: false, .. }
            | Drag::Vertex { on: false, .. }
            | Drag::Rotate { on: false, .. }
            | Drag::Joint { on: false, .. }
                if still => {}
            Drag::None => {}
            Drag::Pan => {
                self.view_mut().pan(step);
                self.auto_fit = false;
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
            Drag::Vertex { off, on } => {
                let (Some(part), Some(line), Some(i)) = (
                    self.parts.first().copied(),
                    self.lines.first().copied(),
                    self.point,
                ) else {
                    return;
                };
                let Some(u) = self.back(part, q + off) else {
                    return;
                };
                self.begin(on);
                self.doc.change_line(part, line, |p| {
                    let mut p = p.clone();
                    p.v[i].p = u;
                    p
                });
                self.drag = Drag::Vertex { off, on: true };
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
                self.measure[i] = match other {
                    Some(o) if shift && (q.x - o.x).abs() > (q.y - o.y).abs() => pt(q.x, o.y),
                    Some(o) if shift => pt(o.x, q.y),
                    _ => q,
                };
            }
            Drag::Corner(i) => self.corners[i] = q,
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
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Band { from, add } => self.band(Rect::new(from, q), add),
            Drag::Draw { .. } => self.finish_draft(),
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
                if let Some(id) = self.image_id() {
                    self.edit(|d| {
                        let i = d
                            .source_mut(id)
                            .and_then(|s| s.image.as_mut())
                            .ok_or("画像がありません。")?;
                        i.bin.strokes.push(stroke);
                        Ok(())
                    });
                }
            }
            _ => {}
        }
    }

    pub fn band_rect(&self) -> Option<Rect> {
        match self.drag {
            Drag::Band { from, .. } => Some(Rect::new(from, self.hover)),
            _ => None,
        }
    }
    fn band(&mut self, r: Rect, add: bool) {
        let click = r.w().max(r.h()) * self.sheet_view.zoom < 4.0;
        if self.tool == Tool::Lines {
            // 囲みの中に全体が入った線を選ぶ
            let inside = |d: &Doc, p: &Part| -> Vec<Id> {
                let m = d.to_sheet(p);
                let ok = |b: Rect| r.contains_rect(&b);
                p.lines
                    .iter()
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
            if click {
                return;
            }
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
            let u = self.doc.to_sheet(p).inverse()?.apply(q);
            let (sx, sy) = self.doc.scale_of(p);
            let k = sx.min(sy);
            let reach = near / k.max(1e-12);
            let near = p
                .lines
                .iter()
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
        self.point = None;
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
        if self.tool != Tool::Select
            || self.parts.len() != 1
            || self.step == Step::Output
            || self.in_image()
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
        let d = &self.draft;
        match self.tool {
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
        let Some(at) = path.v.first().map(|v| v.p) else {
            return;
        };
        // 部品の上に書いた線は、その部品の線にする
        let own = self
            .part()
            .filter(|p| self.doc.hit(p, at, 0.0))
            .map(|p| p.id);
        let hit = own.or_else(|| {
            self.doc
                .parts
                .iter()
                .rev()
                .find(|p| self.doc.hit(p, at, 0.0))
                .map(|p| p.id)
        });
        match hit {
            Some(id) => {
                if let Some(line) =
                    self.edit(|d| d.add_line(id, &path).ok_or("線を足せませんでした。".into()))
                {
                    self.pick_line(id, line, false);
                    self.say("部品に線を足しました。大きさは右の欄で直せます。");
                }
            }
            None => self.new_shape(path, true),
        }
    }
    /// 書いた形を、新しい部品にする。長さは初めから mm で決まっている。
    fn new_shape(&mut self, path: Path, here: bool) {
        let n = self
            .doc
            .parts
            .iter()
            .filter(|p| p.name.starts_with("枠"))
            .count()
            + 1;
        let open = !path.closed;
        let id = self.edit(|d| {
            let id = d
                .add_lines(&format!("枠 {n}"), vec![(path, true)], here)
                .ok_or("形がありません。")?;
            // 開いた線も、自分で書いた物はカット線にする
            if let Some(p) = d.part_mut(id) {
                Arc::make_mut(&mut p.lines)
                    .iter_mut()
                    .for_each(|l| l.on = true);
            }
            Ok(id)
        });
        if let Some(id) = id {
            self.select(id, false);
            self.say(if open {
                "閉じていない線を置きました。型紙の外形には、閉じた線を使ってください。"
            } else {
                "枠を置きました。"
            });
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
    fn bin(&mut self, f: impl FnOnce(&mut Binarize)) {
        let Some(id) = self.image_id() else {
            return self.warn("先に画像を選んでください。");
        };
        self.edit(|d| {
            f(&mut d
                .source_mut(id)
                .and_then(|s| s.image.as_mut())
                .ok_or("画像がありません。")?
                .bin);
            Ok(())
        });
        self.keep_bin();
    }
    /// しきい値などを、次に開く画像でも使う。
    fn keep_bin(&mut self) {
        if let Some(b) = self.image().map(|i| Binarize {
            strokes: vec![],
            ..i.bin.clone()
        }) {
            self.set.bin = b;
            self.set_dirty = true;
        }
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
    }

    fn try_run(&mut self, cmd: Cmd, n: i32) -> Result<(), String> {
        let index = n.max(0) as usize;
        let id = n.max(0) as Id;
        match cmd {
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
            Cmd::SelectAll => {
                if matches!(self.tool, Tool::Lines | Tool::Points) {
                    self.lines = self
                        .part()
                        .map(|p| p.lines.iter().map(|l| l.id).collect())
                        .unwrap_or_default();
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
            Cmd::About => self.dialog = Dialog::About,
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
                let now = self.mask().map(|m| m.1);
                self.bin(|b| {
                    b.auto = !b.auto;
                    if let (false, Some(t)) = (b.auto, now) {
                        b.threshold = t;
                    }
                });
            }
            Cmd::Invert => self.bin(|b| b.invert = !b.invert),
            Cmd::Flatten => self.bin(|b| b.flatten = !b.flatten),
            Cmd::Mask => self.mask_on = !self.mask_on,
            Cmd::ClearStrokes => self.bin(|b| b.strokes.clear()),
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

            Cmd::Duplicate | Cmd::FlipCopy => {
                let ids = self.parts.clone();
                if ids.is_empty() {
                    return Err("先に部品を選んでください。".into());
                }
                let new = self.edit(|d| {
                    let copy = |id: &Id| {
                        let n = d.duplicate(*id)?;
                        if cmd == Cmd::FlipCopy
                            && let Some(p) = d.part_mut(n)
                        {
                            flip(p, true);
                            p.name += "（反転）";
                        }
                        Some(n)
                    };
                    Ok(ids.iter().filter_map(copy).collect::<Vec<_>>())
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
            Cmd::Holes => {
                self.each(|d, id| {
                    let p = d.part_mut(id).ok_or("部品がありません。")?;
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
                self.each(|d, id| {
                    d.follow_global(id);
                    Ok(())
                });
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
                        match cmd {
                            Cmd::LineOn => l.on = true,
                            Cmd::LineOff => l.on = false,
                            _ => {
                                l.kind = if l.kind == LineKind::Hole {
                                    LineKind::Outer
                                } else {
                                    LineKind::Hole
                                }
                            }
                        }
                    }
                    Ok(())
                });
            }
            Cmd::Smooth | Cmd::Tidy => self.tidy(cmd == Cmd::Smooth)?,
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
            Cmd::Label => {
                let height = self.set.label_height;
                self.each_part(|p| {
                    p.label = match p.label.take() {
                        Some(_) => None,
                        None => Some(Label {
                            text: p.name.clone(),
                            height,
                            at: pt(0.0, 0.0),
                            direction: true,
                            output: false,
                        }),
                    }
                });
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
                self.settings(|s| s.paper = paper);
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
            Cmd::GoIssue => {
                if let Some(at) = self.job().issues.get(index).and_then(|i| i.at) {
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
            Cmd::MachineDialog => self.dialog = Dialog::Machine,
            Cmd::ResetSettings => {
                // 測って作った補正は、初期値に戻しても消さない
                let sheet = Settings::default().sheet;
                self.settings(|s| {
                    *s = Settings {
                        materials: std::mem::take(&mut s.materials),
                        material: std::mem::take(&mut s.material),
                        lenses: std::mem::take(&mut s.lenses),
                        folder: std::mem::take(&mut s.folder),
                        ..Settings::default()
                    }
                });
                self.sheet(sheet);
                self.say("設定を初期値に戻しました。材料の補正とレンズの設定は残しています。");
            }
            // ファイルやクリップボードを使う命令は、main.rs で扱う
            Cmd::OpenFiles
            | Cmd::OpenWork
            | Cmd::Paste
            | Cmd::Save
            | Cmd::SaveAs
            | Cmd::LensPhotos
            | Cmd::LensSheet
            | Cmd::Export
            | Cmd::SquareSave
            | Cmd::ChecksSave
            | Cmd::AnswerSave
            | Cmd::AnswerDiscard
            | Cmd::Copy
            | Cmd::RestoreOpen
            | Cmd::RestoreDrop => {}
        }
        Ok(())
    }

    pub fn close_dialog(&mut self) {
        self.dialog = Dialog::None;
        self.then = None;
        self.pdf = None;
        self.waiting_dxf = None;
    }

    fn delete(&mut self) {
        if self.in_image() {
            return;
        }
        if self.tool == Tool::Points
            && let (Some(part), Some(line), Some(i)) = (
                self.parts.first().copied(),
                self.lines.first().copied(),
                self.point,
            )
        {
            self.edit(|d| {
                let mut ok = false;
                d.change_line(part, line, |p| {
                    let mut p = p.clone();
                    ok = p.remove(i);
                    p
                });
                ok.then_some(()).ok_or("これ以上点を消すと、形がなくなります。線ごと消すときは「線を選ぶ」を使ってください。".into())
            });
            self.point = None;
        } else if matches!(self.tool, Tool::Lines | Tool::Points) && !self.lines.is_empty() {
            let (Some(part), lines) = (self.parts.first().copied(), self.lines.clone()) else {
                return;
            };
            self.edit(|d| {
                let p = d.part_mut(part).ok_or("部品がありません。")?;
                Arc::make_mut(&mut p.lines).retain(|l| !lines.contains(&l.id));
                Ok(())
            });
            self.say(format!("線を {} 本消しました。", lines.len()));
        } else if self.tool == Tool::Points {
            self.warn("消す点か線を選んでください。");
        } else if !self.parts.is_empty() {
            let ids = self.parts.clone();
            self.edit(|d| {
                ids.iter().for_each(|id| d.remove_part(*id));
                Ok(())
            });
            self.say(format!(
                "部品を {} 個消しました。画像は一覧に残っています。",
                ids.len()
            ));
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
        let counts = self.edit(|d| {
            ids.iter()
                .map(|id| d.trace(*id))
                .collect::<Result<Vec<_>, _>>()
        });
        let Some(counts) = counts else { return Ok(()) };
        self.lines.clear();
        let none = ids.iter().zip(&counts).filter(|c| *c.1 == 0).count();
        let sum: usize = counts.iter().sum();
        if none > 0 {
            self.warn(format!("{none} 個の部品で、外形が見つかりませんでした。「補正」でしきい値か白黒反転を変えてください。"));
        } else if sum > ids.len() * 20 {
            self.warn(format!("外形が {sum} 個見つかりました。ごみが多いときは「補正」でごみ取りを強くしてください。"));
        } else {
            self.say(format!("外形を {sum} 個見つけました。"));
        }
        Ok(())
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
                let kept = self.edit(|d| Ok(d.scale_all(mm / now)));
                if let Some(kept) = kept {
                    let note = if kept > 0 {
                        format!(" 個別に決めた {kept} 個は変えていません。")
                    } else {
                        String::new()
                    };
                    self.say(format!("全体の縮尺を決めました。{note}"));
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
                self.edit(|d| d.scale_source(source, back.apply(a), back.apply(b), mm));
                self.measure.clear();
                self.recall_measure();
                self.say("この画像の縮尺を決めました。2 点を動かしてもう一度押すと、直せます。");
            }
            _ => {
                let part = part.ok_or("寸法を変える部品を選んでください。")?;
                self.edit(|d| d.resize_by_points(part, now, mm));
                self.measure.clear();
                self.say("選んだ部品だけの寸法を決めました。");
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
        if ids.is_empty() {
            return Err("先に部品か線を選んでください。".into());
        }
        let chosen = self.lines.clone();
        let most = self.edit(|d| {
            let mut most = 0.0f64;
            for id in &ids {
                let p = d.part(*id).ok_or("部品がありません。")?;
                let on = p.lines.iter().filter(|l| {
                    if chosen.is_empty() {
                        l.on
                    } else {
                        chosen.contains(&l.id)
                    }
                });
                let lines: Vec<Id> = on.map(|l| l.id).collect();
                if lines.is_empty() {
                    return Err("カット線がありません。先に外形を認識してください。".into());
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
        self.point = None;
        Ok(())
    }

    fn divide(&mut self, cmd: Cmd) -> Result<(), String> {
        let id = self.part_id()?;
        let p = self.doc.part(id).ok_or("部品がありません。")?;
        if !self.doc.decided(p) {
            return Err("先に縮尺を決めてください。".into());
        }
        let lines = output::final_lines(&self.doc, p);
        let region = cut::Region::new(lines.iter().map(|(l, p)| (p, *l == dxf::Layer::Hole)));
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
            Field::Threshold => {
                let v = input::number(text)?.round().clamp(1.0, 255.0) as u8;
                let id = self.image_id().ok_or("先に画像を選んでください。")?;
                self.edit_run(f, |d| {
                    if let Some(i) = d.source_mut(id).and_then(|s| s.image.as_mut()) {
                        i.bin.threshold = v;
                        i.bin.auto = false;
                    }
                });
                self.keep_bin();
            }
            Field::Spot | Field::Fill => {
                let v = input::number(text)?.round();
                if !(0.0..=1e7).contains(&v) {
                    return Err("0 以上の画素数にしてください。".into());
                }
                self.bin(|b| {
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
                let id = self.part_id()?;
                let name = text.trim().to_string();
                if name.is_empty() {
                    return Err("名前を入れてください。".into());
                }
                self.edit(|d| {
                    let p = d.part_mut(id).ok_or("部品がありません。")?;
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
                if self.each(|d, id| d.resize(id, w, h, lock)) {
                    self.say("選んだ部品だけの寸法を決めました。");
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
                    Field::PaperW => s.paper.0 = v,
                    Field::PaperH => s.paper.1 = v,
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
                self.put(f, text);
                self.size_of(f, "実寸")?;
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
        if !self.parts.is_empty() && !self.in_image() && self.tool == Tool::Select {
            let ids = self.parts.clone();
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
