//! 写真・PDF・DXF から、実寸の型紙 DXF を作る。
//!
//! `katatori [ファイル…]`        開いて始める
//! `katatori --shots <フォルダ> [--light]`  全部の画面を自分で操作して撮る (開発用)
//! `katatori --speed`            大きい写真での速さを測る (開発用)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod draw;
mod editor;
mod printer;
mod shots;
mod state;
mod trash;
mod update;

use editor::{BUSY, Button, Editor, Mods, SQUARES, Then, is_guide, recog_allows};
use katagami_core::geom::pt;
use katagami_core::photo::{self, Lens, Shot};
use katagami_core::store::{self, AutoSave, Settings};
use katagami_core::{dxf, output, pdf, rule};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{
    ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode,
    VecModel,
};
use std::cell::{Cell, RefCell};
use std::ffi::{OsStr, OsString};
use std::os::windows::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Poll, Waker};
use std::time::Duration;

slint::include_modules!();

const IMAGES: [&str; 6] = ["jpg", "jpeg", "png", "bmp", "tif", "tiff"];
/// 自動保存の間隔
const AUTOSAVE: Duration = Duration::from_secs(30);

/// 別のスレッドで行う計算の結果。
enum Done {
    Lens(Box<Result<Lens, String>>),
    AutoSave(u64, Result<(), String>),
    Update(Option<update::Version>),
}

/// 別のスレッドに頼んだ仕事の種類。途中で止まったときの知らせを、種類ごとに分ける。
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Lens,
    AutoSave(u64),
    Update,
}

impl Kind {
    /// 答えを返さずに止まったときの結果。
    fn lost(self) -> Done {
        match self {
            Kind::Lens => Done::Lens(Box::new(Err(
                "計算が途中で止まりました。写真を減らして、もう一度試してください。".into(),
            ))),
            Kind::AutoSave(rev) => Done::AutoSave(rev, Err("途中で止まりました。".into())),
            Kind::Update => Done::Update(None),
        }
    }
}

/// Ctrl と一緒に押した文字の働き。Caps Lock で大文字になっても同じで、違いは Shift だけで決める。
fn ctrl_key(text: &str, shift: bool) -> Option<Cmd> {
    Some(match text.to_ascii_lowercase().as_str() {
        "s" if shift => Cmd::SaveAs,
        "s" => Cmd::Save,
        "o" => Cmd::OpenFiles,
        "c" => Cmd::Copy,
        "z" if shift => Cmd::Redo,
        "z" => Cmd::Undo,
        "y" => Cmd::Redo,
        "a" => Cmd::SelectAll,
        "d" => Cmd::Duplicate,
        "0" => Cmd::Fit,
        _ => return None,
    })
}

/// クリップボードの中身が変わるたびに増える番号。
fn clipboard_number() -> u32 {
    #[link(name = "user32")]
    unsafe extern "system" {
        safe fn GetClipboardSequenceNumber() -> u32;
    }
    GetClipboardSequenceNumber()
}

/// Windows の SYSTEMTIME と同じ並び。
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Now {
    year: u16,
    month: u16,
    weekday: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milli: u16,
}

/// この PC の時刻。
fn local_time() -> Now {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        safe fn GetLocalTime(time: &mut Now);
    }
    let mut now = Now::default();
    GetLocalTime(&mut now);
    now
}

/// `name` が使われていれば、拡張子の前に日時を付ける。それも使われていれば秒、さらに連番。
fn free_name(name: &str, now: Now, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.into();
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let dot = if ext.is_empty() { "" } else { "." };
    let with = |tail: String| format!("{stem}_{tail}{dot}{ext}");
    let minute = format!(
        "{:04}{:02}{:02}-{:02}{:02}",
        now.year, now.month, now.day, now.hour, now.minute
    );
    let second = format!("{minute}{:02}", now.second);
    [with(minute), with(second.clone())]
        .into_iter()
        .chain((2..).map(|n| with(format!("{second}_{n}"))))
        .find(|c| !taken(c))
        .expect("番号は尽きない")
}

/// 上書きの確認で、進めると答えたか。自分で付けたボタンの名前が出ない作りでは `Ok` が返る。
fn agreed(answer: &rfd::MessageDialogResult) -> bool {
    match answer {
        rfd::MessageDialogResult::Ok => true,
        rfd::MessageDialogResult::Custom(t) => t == OVERWRITE,
        _ => false,
    }
}

const OVERWRITE: &str = "上書きする";

/// 小窓を出している間の目印。やめても失敗しても、落とすと戻る。
struct Hold(Shared);
impl Drop for Hold {
    fn drop(&mut self) {
        self.0.modal.set(false);
    }
}

struct Main {
    ui: slint::Weak<MainWindow>,
    ed: RefCell<Editor>,
    queued: Cell<bool>,
    /// 見せている PDF のページ
    page: Cell<Option<(usize, usize)>>,
    busy: RefCell<String>,
    jobs: RefCell<Vec<(Kind, Receiver<Done>)>>,
    auto: RefCell<AutoSave>,
    /// 部品をコピーしたときの、クリップボードの番号
    copied: Cell<Option<u32>>,
    auto_rev: Cell<u64>,
    auto_busy: Cell<bool>,
    settings: PathBuf,
    /// 画面の撮影中は、設定と自動保存に触らない
    quiet: bool,
    /// 保存などの小窓を出している間は、ほかの操作を受け付けない
    modal: Cell<bool>,
}

type Shared = Rc<Main>;

fn put<T: Clone + PartialEq + 'static>(old: ModelRc<T>, new: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if old.row_count() != new.len() {
        set(ModelRc::new(VecModel::from(new)));
        return;
    }
    // 行を作り直すと、入力中の欄が消える。変わった行だけ差し替える
    for (i, v) in new.into_iter().enumerate() {
        if old.row_data(i).as_ref() != Some(&v) {
            old.set_row_data(i, v);
        }
    }
}

impl Main {
    /// 続けて届いた操作を、1 回の描画にまとめる。
    fn refresh(self: &Rc<Self>) {
        if self.queued.replace(true) {
            return;
        }
        let app = self.clone();
        Timer::single_shot(Duration::ZERO, move || app.show());
    }

    fn show(&self) {
        self.queued.set(false);
        let Some(ui) = self.ui.upgrade() else { return };
        let mut e = self.ed.borrow_mut();
        let g = ui.global::<App>();
        let l = state::lists(&mut e);
        put(g.get_patterns(), l.patterns, |m| g.set_patterns(m));
        put(g.get_paper_choices(), l.paper_choices, |m| {
            g.set_paper_choices(m)
        });
        put(g.get_print_kinds(), l.print_kinds, |m| g.set_print_kinds(m));
        put(g.get_auto_papers(), l.auto_papers, |m| g.set_auto_papers(m));
        put(g.get_entries(), l.entries, |m| g.set_entries(m));
        put(g.get_sheet_choices(), l.sheet_choices, |m| {
            g.set_sheet_choices(m)
        });
        put(g.get_sources(), l.sources, |m| g.set_sources(m));
        put(g.get_parts(), l.parts, |m| g.set_parts(m));
        put(g.get_issues(), l.issues, |m| g.set_issues(m));
        put(g.get_pages(), l.pages, |m| g.set_pages(m));
        put(g.get_checks(), l.checks, |m| g.set_checks(m));
        put(g.get_joints(), l.joints, |m| g.set_joints(m));
        put(g.get_sort_rows(), l.sort_rows, |m| g.set_sort_rows(m));
        put(g.get_colors(), l.colors, |m| g.set_colors(m));
        put(g.get_layers(), l.layers, |m| g.set_layers(m));
        put(g.get_saved_lenses(), l.lenses[1..].to_vec(), |m| {
            g.set_saved_lenses(m)
        });
        put(g.get_lenses(), l.lenses, |m| g.set_lenses(m));
        put(g.get_materials(), l.materials, |m| g.set_materials(m));
        let mut s = state::state(&mut e);
        s.busy = self.busy.borrow().as_str().into();
        g.set_s(s);

        let page = e
            .pdf
            .as_ref()
            .map(|p| (std::sync::Arc::as_ptr(&p.bytes) as usize, p.page));
        if page != self.page.replace(page)
            && let Some(p) = &e.pdf
        {
            // 一覧の横に出す見本。長い辺が 700 画素くらい
            let long = p.pages.get(p.page).map_or(300.0, |x| x.w_mm.max(x.h_mm));
            let image = pdf::render(&p.bytes, p.page, (700.0 / long * 25.4).clamp(5.0, 300.0));
            g.set_page(image.map_or_else(
                |_| Image::default(),
                |(pic, _)| {
                    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
                        pic.px().as_flattened(),
                        pic.w(),
                        pic.h(),
                    ))
                },
            ));
        }

        let (w, h) = e.size;
        if w > 0 && h > 0 {
            let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
            draw::draw(
                &mut e,
                buf.make_mut_bytes(),
                w,
                h,
                ui.window().scale_factor() as f64,
            );
            g.set_canvas(Image::from_rgba8_premultiplied(buf));
        }
        if e.set_dirty {
            e.set_dirty = false;
            if !self.quiet
                && let Err(t) = e.set.save(&self.settings)
            {
                e.warn(t);
            }
        }
    }

    /// 打っている途中の値を渡してから、操作に移る。
    fn flush(&self) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<App>().invoke_flush();
        }
    }
    fn focus(&self) {
        if let Some(ui) = self.ui.upgrade() {
            ui.invoke_focus_canvas();
            ui.global::<App>().set_typing(0);
            ui.global::<App>().set_renaming(0);
        }
    }

    fn dialog(&self, title: &str) -> rfd::AsyncFileDialog {
        let mut d = rfd::AsyncFileDialog::new().set_title(title);
        let folder = self.ed.borrow().set.folder.clone();
        if folder.is_dir() {
            d = d.set_directory(folder);
        }
        match self.ui.upgrade() {
            Some(ui) => d.set_parent(&ui.window().window_handle()),
            None => d,
        }
    }
    fn keep_folder(&self, file: &Path) {
        if let Some(dir) = file.parent() {
            let mut e = self.ed.borrow_mut();
            e.set.folder = dir.into();
            e.set_dirty = true;
        }
    }

    fn run(self: &Rc<Self>, cmd: Cmd, n: i32) {
        if self.modal.get() {
            return;
        }
        self.flush();
        self.focus();
        {
            // 外形の認識の画面では、ほかの操作は効かせない
            let mut e = self.ed.borrow_mut();
            if e.tip().is_some() && !is_guide(cmd) {
                return;
            }
            if e.recog.is_some() && !recog_allows(cmd) {
                e.warn(BUSY);
                drop(e);
                return self.refresh();
            }
        }
        let result = match cmd {
            Cmd::OpenFiles
            | Cmd::OpenWork
            | Cmd::Save
            | Cmd::SaveAs
            | Cmd::Export
            | Cmd::PrintSave
            | Cmd::PrintNow
            | Cmd::PdirChange
            | Cmd::ChecksSave
            | Cmd::SquareSave
            | Cmd::RuleProbe
            | Cmd::OffsetSave
            | Cmd::LensSheet
            | Cmd::LensPhotos
            | Cmd::AnswerSave => return self.ask(cmd, n),
            Cmd::Copy => self.copy(),
            Cmd::Paste => self.paste(),
            Cmd::PatternFolder => self.open_patterns(),
            Cmd::SettingsFolder => self.open_settings_folder(),
            Cmd::Github => self.open_page(update::REPO),
            Cmd::UpdatePage => self.open_update_page(),
            Cmd::UpdateCheck => {
                self.check_update();
                Ok(())
            }
            Cmd::AnswerDiscard => self.go_on(),
            Cmd::RestoreOpen => self.restore(),
            Cmd::RestoreDrop => {
                let mut e = self.ed.borrow_mut();
                // このソフトが自分で作った自動保存だけを消す
                for f in std::mem::take(&mut e.left_over) {
                    let _ = std::fs::remove_file(f);
                }
                e.close_dialog();
                Ok(())
            }
            _ => {
                self.ed.borrow_mut().run(cmd, n);
                Ok(())
            }
        };
        self.report(result);
    }
    /// 小窓を出す操作。クリックの処理の中で開くと固まるので、後で、待ちながら開く。
    fn ask(self: &Rc<Self>, cmd: Cmd, n: i32) {
        self.modal.set(true);
        let hold = Hold(self.clone());
        let task = slint::spawn_local(async move {
            let app = &hold.0;
            let result = app.asked(cmd, n).await;
            app.report(result);
        });
        if task.is_err() {
            self.report(Err("小窓を開けませんでした。".into()));
        }
    }
    async fn asked(self: &Rc<Self>, cmd: Cmd, n: i32) -> Result<(), String> {
        match cmd {
            Cmd::OpenFiles => {
                let all: Vec<&str> = IMAGES
                    .into_iter()
                    .chain(["pdf", "dxf", store::EXT])
                    .collect();
                let d = self
                    .dialog("写真・PDF・DXF を開く")
                    .add_filter("使えるファイル", &all)
                    .add_filter("すべてのファイル", &["*"]);
                match d.pick_files().await {
                    Some(f) => self.open(&paths(&f)),
                    None => Ok(()),
                }
            }
            Cmd::OpenWork => {
                let d = self
                    .dialog("保存した作業を開く")
                    .add_filter("カタトリの作業", &[store::EXT]);
                match d.pick_file().await {
                    Some(f) => self.open(&[f.path().into()]),
                    None => Ok(()),
                }
            }
            Cmd::Save => self.save(false).await.map(|_| ()),
            Cmd::SaveAs => self.save(true).await.map(|_| ()),
            Cmd::Export => self.export().await,
            Cmd::PrintSave => self.export_pdf().await,
            Cmd::PrintNow => self.print_now().await,
            Cmd::PdirChange => self.pick_pattern_dir().await,
            Cmd::ChecksSave => self.save_checks().await,
            Cmd::SquareSave => self.save_square().await,
            Cmd::RuleProbe => self.save_probe().await,
            Cmd::OffsetSave => self.save_offset().await,
            Cmd::LensSheet => self.save_sheet(n).await,
            Cmd::LensPhotos => self.lens().await,
            // 保存できたときだけ、続きをする
            Cmd::AnswerSave => match self.save(false).await {
                Ok(true) => self.go_on(),
                Ok(false) => Ok(()),
                Err(e) => Err(e),
            },
            _ => Ok(()),
        }
    }
    fn report(self: &Rc<Self>, r: Result<(), String>) {
        if let Err(t) = r {
            self.ed.borrow_mut().warn(t);
        }
        self.refresh();
    }

    fn open(self: &Rc<Self>, files: &[PathBuf]) -> Result<(), String> {
        let is_work = |f: &&PathBuf| {
            f.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case(store::EXT))
        };
        self.ed.borrow().openable()?;
        if let Some(work) = files.iter().find(is_work) {
            let mut e = self.ed.borrow_mut();
            let others = files.len() - 1;
            if e.dirty() {
                e.then = Some(Then::Open(Some(work.clone())));
                e.others = others;
                e.dialog = Dialog::Confirm;
                return Ok(());
            }
            return e.open_work_with(work, others);
        }
        if let Some(f) = files.first() {
            self.keep_folder(f);
        }
        let mut e = self.ed.borrow_mut();
        let mut bad = Vec::new();
        for f in files {
            // PDF はページを選ぶ小窓が出るので、1 つずつ
            if e.dialog != Dialog::None {
                bad.push(format!(
                    "「{}」は、小窓を閉じてから開いてください。",
                    f.file_name().unwrap_or_default().to_string_lossy()
                ));
            } else if let Err(t) = e.import(f) {
                bad.push(t);
            }
        }
        if bad.is_empty() {
            Ok(())
        } else {
            Err(bad.join(" "))
        }
    }

    fn copy(&self) -> Result<(), String> {
        let image = self.ed.borrow_mut().copy()?;
        let mut failed = false;
        if let Some((w, h, px)) = image {
            let data = arboard::ImageData {
                width: w as usize,
                height: h as usize,
                bytes: px.into(),
            };
            let set = arboard::Clipboard::new().and_then(|mut c| c.set_image(data));
            failed = set.is_err();
        }
        self.copied.set(Some(clipboard_number()));
        if failed {
            return Err(
                "部品はコピーしましたが、ほかのソフトへ渡す画像は作れませんでした。".into(),
            );
        }
        Ok(())
    }

    /// 最後にコピーした物が、このソフトの部品か。後からほかのソフトでコピーした物があれば、そちらを貼る。
    fn own_copy(&self) -> bool {
        self.ed.borrow().has_clip() && self.copied.get() == Some(clipboard_number())
    }

    fn paste(self: &Rc<Self>) -> Result<(), String> {
        // ファイルの貼り付けも含めて、出力の画面では取り込まない
        self.ed.borrow().fixed()?;
        if self.own_copy() {
            return self.ed.borrow_mut().paste_parts();
        }
        let mut cb = arboard::Clipboard::new()
            .map_err(|_| "クリップボードを使えませんでした。もう一度試してください。")?;
        if let Ok(img) = cb.get_image() {
            return self
                .ed
                .borrow_mut()
                .paste(img.width as u32, img.height as u32, &img.bytes);
        }
        // エクスプローラーでコピーしたファイル
        match cb.get().file_list() {
            Ok(f) if !f.is_empty() => self.open(&f),
            _ => Err(
                "クリップボードに画像がありません。画面を切り取ってから貼り付けてください。".into(),
            ),
        }
    }

    /// 保存したら true。やめたら false。
    async fn save(&self, other: bool) -> Result<bool, String> {
        let old = self.ed.borrow().path.clone().filter(|_| !other);
        let file = match old {
            Some(f) => f,
            None => {
                let name = format!("{}.{}", self.ed.borrow().base_name(), store::EXT);
                let d = self
                    .dialog("作業を保存")
                    .add_filter("カタトリの作業", &[store::EXT])
                    .set_file_name(name);
                match d.save_file().await {
                    Some(chosen) => {
                        let chosen = chosen.path();
                        let file = chosen.with_extension(store::EXT);
                        if !self
                            .may_overwrite(chosen, std::slice::from_ref(&file))
                            .await
                        {
                            return Ok(false);
                        }
                        file
                    }
                    None => return Ok(false),
                }
            }
        };
        self.ed.borrow_mut().save_to(&file)?;
        self.keep_folder(&file);
        Ok(true)
    }
    /// 確かめの小窓の後に、続きをする。
    fn go_on(self: &Rc<Self>) -> Result<(), String> {
        let then = {
            let mut e = self.ed.borrow_mut();
            e.dialog = Dialog::None;
            e.then.take()
        };
        match then {
            Some(Then::Open(Some(f))) => {
                let mut e = self.ed.borrow_mut();
                let others = e.others;
                e.open_work_with(&f, others)
            }
            Some(Then::Open(None)) => self.restore(),
            Some(Then::Quit) => {
                self.finish();
                slint::quit_event_loop().map_err(|e| e.to_string())
            }
            None => Ok(()),
        }
    }
    fn restore(&self) -> Result<(), String> {
        let mut e = self.ed.borrow_mut();
        let Some(f) = e.left_over.last().cloned() else {
            e.close_dialog();
            return Ok(());
        };
        if e.dirty() {
            e.then = Some(Then::Open(None));
            e.dialog = Dialog::Confirm;
            return Ok(());
        }
        let left = std::mem::take(&mut e.left_over);
        let r = e.open_work(&f, true);
        // 開けたものは、これからこの窓が自動保存する。残りは次に起動したときにまた訊く
        if r.is_ok() {
            drop(e);
            if self.save_backup(true) {
                let _ = std::fs::remove_file(&f);
            } else {
                // 控えを書けないうちは、元の自動保存を消さない
                self.ed.borrow_mut().warn(
                    "作業は戻しましたが、自動保存の控えを書けませんでした。すぐに名前を付けて保存してください。",
                );
            }
        } else {
            e.left_over = left;
            e.close_dialog();
        }
        r
    }
    fn finish(&self) {
        if !self.quiet {
            // 書いている途中で消すと、後から書き上がって、次の起動で復元を訊いてしまう
            for (kind, rx) in self.jobs.borrow().iter() {
                if matches!(kind, Kind::AutoSave(_)) {
                    let _ = rx.recv();
                }
            }
            self.auto.borrow_mut().finish();
        }
    }

    /// 保存の小窓に最初に入れる名前。保存先に同じ名前があれば、日時を付ける。
    /// `files` は、その名前で保存するときに書くファイル。
    fn fresh(&self, name: &str, files: impl Fn(&str) -> Vec<String>) -> String {
        let folder = self.ed.borrow().set.folder.clone();
        if !folder.is_dir() {
            return name.into();
        }
        free_name(name, local_time(), |n| {
            files(n).iter().any(|f| folder.join(f).exists())
        })
    }

    async fn export(&self) -> Result<(), String> {
        let (name, job) = {
            let mut e = self.ed.borrow_mut();
            if e.job().blocked() {
                return Err("直していない問題があります。点検の結果を確かめてください。".into());
            }
            (format!("{}.dxf", e.base_name()), e.job())
        };
        // 分割して書くファイルと、小窓に出す名前の両方を見る
        let name = self.fresh(&name, |n| {
            let mut files = output::file_names(&job, n.strip_suffix(".dxf").unwrap_or(n));
            files.push(n.into());
            files
        });
        let d = self
            .dialog("DXF を保存")
            .add_filter("DXF", &["dxf"])
            .set_file_name(name);
        let Some(chosen) = d.save_file().await else {
            return Ok(());
        };
        let file = chosen.path().to_path_buf();
        // 分割すると、選んだ名前とは別の名前で、いくつものファイルになる
        let targets: Vec<PathBuf> = {
            let e = &mut self.ed.borrow_mut();
            let base = file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let dir = file.parent().unwrap_or(Path::new("")).to_path_buf();
            let names = output::file_names(&e.job(), &base);
            names.into_iter().map(|n| dir.join(n)).collect()
        };
        if !self.may_overwrite(&file, &targets).await {
            return Ok(());
        }
        self.ed.borrow_mut().export_to(&file).map(|_| ())
    }

    /// 保存の小窓で確かめていない名前の上書きがあれば、ここで訊く。
    async fn may_overwrite(&self, chosen: &Path, targets: &[PathBuf]) -> bool {
        let exists = unconfirmed(chosen, targets);
        if exists.is_empty() {
            return true;
        }
        let mut names: Vec<String> = exists
            .iter()
            .take(15)
            .map(|f| {
                f.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        if exists.len() > names.len() {
            names.push("ほか".into());
        }
        let text = format!(
            "{} 個のファイルを上書きします。よろしいですか。\n\n{}",
            exists.len(),
            names.join("\n")
        );
        let ask = rfd::AsyncMessageDialog::new()
            .set_title("上書きの確認")
            .set_description(text)
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::OkCancelCustom(
                OVERWRITE.into(),
                "上書きをやめる".into(),
            ));
        let ask = match self.ui.upgrade() {
            Some(ui) => ask.set_parent(&ui.window().window_handle()),
            None => ask,
        };
        agreed(&ask.show().await)
    }

    fn open_patterns(&self) -> Result<(), String> {
        let dir = self.ed.borrow_mut().pattern_folder()?;
        if !self.quiet {
            explorer(&dir).map_err(|_| "フォルダを開けませんでした。")?;
        }
        Ok(())
    }

    async fn pick_pattern_dir(&self) -> Result<(), String> {
        let Some(dir) = self.dialog("パターンの保存先を選ぶ").pick_folder().await else {
            return Ok(());
        };
        self.ed.borrow_mut().change_pattern_dir(dir.path())
    }

    fn open_settings_folder(&self) -> Result<(), String> {
        if self.quiet {
            return Ok(());
        }
        let dir = self.settings.parent().ok_or("場所が分かりません。")?;
        std::fs::create_dir_all(dir).map_err(|_| "フォルダを作れませんでした。")?;
        explorer(dir).map_err(|_| "フォルダを開けませんでした。")?;
        Ok(())
    }

    /// 既定のブラウザで開く。
    fn open_page(&self, url: &str) -> Result<(), String> {
        if !self.quiet {
            explorer(url).map_err(|_| "ページを開けませんでした。")?;
        }
        Ok(())
    }

    fn open_update_page(&self) -> Result<(), String> {
        let found = self.ed.borrow().update;
        match found {
            update::Check::Newer(v) => self.open_page(&v.page()),
            _ => Ok(()),
        }
    }

    /// 通信で画面が固まらないように、別のスレッドで訊く。
    fn check_update(&self) {
        if self.quiet || !self.ed.borrow_mut().update.start() {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(Done::Update(update::latest()));
        });
        self.jobs.borrow_mut().push((Kind::Update, rx));
    }

    async fn export_pdf(&self) -> Result<(), String> {
        let name = {
            let mut e = self.ed.borrow_mut();
            let view = e.print_view();
            if view.blocked() {
                return Err("直していない問題があります。点検の結果を確かめてください。".into());
            }
            format!("{}.pdf", e.base_name())
        };
        let name = self.fresh(&name, |n| vec![n.into()]);
        let d = self
            .dialog("PDF を保存")
            .add_filter("PDF", &["pdf"])
            .set_file_name(name);
        let Some(chosen) = d.save_file().await else {
            return Ok(());
        };
        let chosen = chosen.path();
        let file = chosen.with_extension("pdf");
        if !self
            .may_overwrite(chosen, std::slice::from_ref(&file))
            .await
        {
            return Ok(());
        }
        self.ed.borrow_mut().save_pdf(&file)
    }

    /// プリンタを選んで、紙ごとの用紙と向きで刷る。小窓も送る処理も、別のスレッドで行う。
    async fn print_now(self: &Rc<Self>) -> Result<(), String> {
        let job = self.ed.borrow_mut().print_job()?;
        let owner = self.ui.upgrade().map_or(0, |ui| owner_of(ui.window()));
        let Some(choice) = aside(move || printer::choose(owner)).await? else {
            self.ed.borrow_mut().say(printer::STOPPED);
            return Ok(());
        };
        *self.busy.borrow_mut() = "印刷しています…".into();
        self.refresh();
        let (sent, job) = aside(move || {
            let sent = printer::print(&choice, &job.bytes, &job.papers, &job.name, None);
            Ok((sent, job))
        })
        .await
        .inspect_err(|_| self.busy.borrow_mut().clear())?;
        self.busy.borrow_mut().clear();
        sent?;
        self.ed.borrow_mut().printed(&job);
        Ok(())
    }

    async fn write(
        &self,
        title: &str,
        kind: &str,
        ext: &str,
        name: String,
        bytes: &[u8],
    ) -> Result<(), String> {
        let name = self.fresh(&name, |n| vec![n.into()]);
        let d = self
            .dialog(title)
            .add_filter(kind, &[ext])
            .set_file_name(name);
        let Some(chosen) = d.save_file().await else {
            return Ok(());
        };
        let chosen = chosen.path();
        let file = chosen.with_extension(ext);
        if !self
            .may_overwrite(chosen, std::slice::from_ref(&file))
            .await
        {
            return Ok(());
        }
        store::write_file(&file, bytes)?;
        self.keep_folder(&file);
        self.ed.borrow_mut().say(format!(
            "「{}」を保存しました。",
            file.file_name().unwrap_or_default().to_string_lossy()
        ));
        Ok(())
    }
    async fn save_checks(&self) -> Result<(), String> {
        let (name, text) = {
            let mut e = self.ed.borrow_mut();
            (
                format!("{}_つないだ後の寸法.csv", e.base_name()),
                output::checks_csv(&e.job()),
            )
        };
        self.write("測る場所の一覧を保存", "CSV", "csv", name, text.as_bytes())
            .await
    }
    async fn save_square(&self) -> Result<(), String> {
        let (name, text) = {
            let e = self.ed.borrow();
            let m = e.set.material();
            output::test_square(
                SQUARES[e.square],
                e.square_adjust.then_some(&m),
                &e.set.rule,
            )
        };
        self.write(
            "寸法を確かめる四角を保存",
            "DXF",
            "dxf",
            name,
            &dxf::encode(&text),
        )
        .await
    }
    /// 制御ソフトが線を何で分けるかを、見分けるための DXF。
    async fn save_probe(&self) -> Result<(), String> {
        let text = rule::probe(&self.ed.borrow().set.rule);
        let name = "線の分け方の見分け用.dxf".into();
        self.write(
            "見分け用の DXF を保存",
            "DXF",
            "dxf",
            name,
            &dxf::encode(&text),
        )
        .await
    }
    /// ペンとカットのずれを測る DXF。別ファイルに分ける設定なら、1 つずつ保存先を訊く。
    async fn save_offset(&self) -> Result<(), String> {
        let files = output::offset_files(&self.ed.borrow().set.rule);
        for (name, text) in files {
            let title = "ずれを測る DXF を保存";
            self.write(title, "DXF", "dxf", name, &dxf::encode(&text))
                .await?;
        }
        Ok(())
    }
    async fn save_sheet(&self, n: i32) -> Result<(), String> {
        let (name, bytes) = if n == 1 {
            (
                "レンズ補正の格子_A3.pdf",
                photo::grid_sheet(420.0, 297.0, 25.0),
            )
        } else {
            (
                "レンズ補正の格子_A4.pdf",
                photo::grid_sheet(297.0, 210.0, 15.0),
            )
        };
        self.write("格子を PDF で保存", "PDF", "pdf", name.into(), &bytes)
            .await
    }

    /// 格子の写真から、レンズの設定を作る。時間がかかるので別のスレッドで計算する。
    async fn lens(&self) -> Result<(), String> {
        let name = self.ed.borrow().form(Field::LensName).trim().to_string();
        if name.is_empty() {
            self.ed.borrow_mut().lens_result =
                Some(Err("先に、設定の名前を入れてください。".into()));
            return Ok(());
        }
        let d = self.dialog("格子の写真を選ぶ").add_filter("写真", &IMAGES);
        let Some(files) = d.pick_files().await else {
            return Ok(());
        };
        let files = paths(&files);
        let (tx, rx) = channel();
        *self.busy.borrow_mut() = format!("写真 {} 枚から計算しています…", files.len());
        self.ed.borrow_mut().lens_result = None;
        std::thread::spawn(move || {
            let _ = tx.send(Done::Lens(Box::new(calibrate(&name, &files))));
        });
        self.jobs.borrow_mut().push((Kind::Lens, rx));
        Ok(())
    }

    /// 別のスレッドの結果を受け取る。
    fn poll(self: &Rc<Self>) {
        let mut done = Vec::new();
        self.jobs
            .borrow_mut()
            .retain(|(kind, rx)| match rx.try_recv() {
                Ok(d) => {
                    done.push(d);
                    false
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => true,
                Err(_) => {
                    done.push(kind.lost());
                    false
                }
            });
        for d in done {
            match d {
                Done::Update(v) => self.ed.borrow_mut().update.finish(v),
                Done::Lens(r) => {
                    self.busy.borrow_mut().clear();
                    let mut e = self.ed.borrow_mut();
                    if let Ok(l) = &*r {
                        e.set.put_lens(l.clone());
                        e.set_dirty = true;
                    }
                    e.lens_result = Some(*r);
                }
                Done::AutoSave(rev, r) => {
                    self.auto_busy.set(false);
                    match r {
                        Ok(()) => self.auto_rev.set(rev),
                        Err(t) => self
                            .ed
                            .borrow_mut()
                            .warn(format!("自動保存ができませんでした。{t}")),
                    }
                }
            }
            self.refresh();
        }
    }

    /// 変わっていれば自動保存する。`now` なら、書き終わるまで待つ。書き終えたら true。
    fn save_backup(&self, now: bool) -> bool {
        let e = self.ed.borrow();
        if self.quiet
            || self.auto_busy.get()
            || (!now && (!e.dirty() || e.rev == self.auto_rev.get() || e.dragging()))
        {
            return false;
        }
        let (doc, file, rev) = (e.doc.clone(), self.auto.borrow().file(), e.rev);
        let work = move || store::pack(&doc).and_then(|b| store::write_file(&file, &b));
        if now {
            let done = work().is_ok();
            if done {
                self.auto_rev.set(rev);
            }
            return done;
        }
        let (tx, rx) = channel();
        self.auto_busy.set(true);
        std::thread::spawn(move || {
            let _ = tx.send(Done::AutoSave(rev, work()));
        });
        self.jobs.borrow_mut().push((Kind::AutoSave(rev), rx));
        false
    }

    /// 選んでいる部品の名前を、左の一覧で書き換え始める。
    fn rename(&self) {
        let e = self.ed.borrow();
        if e.recog.is_none()
            && let Some(&id) = e.parts.first()
            && let Some(ui) = self.ui.upgrade()
        {
            ui.global::<App>().set_renaming(id as i32);
        }
    }

    fn key(self: &Rc<Self>, text: &str, ctrl: bool, shift: bool) -> bool {
        use slint::platform::Key;
        if self.modal.get() {
            return true;
        }
        let is = |k: Key| text == slint::SharedString::from(k).as_str();
        // 案内の間は、案内を進めるキーだけを効かせる
        if self.ed.borrow().tip().is_some() {
            if is(Key::Escape) {
                self.run(Cmd::GuideQuit, 0);
            } else if is(Key::Return) || is(Key::RightArrow) {
                self.run(Cmd::GuideNext, 0);
            } else if is(Key::LeftArrow) {
                self.run(Cmd::GuideBack, 0);
            }
            return true;
        }
        let typing = self.ui.upgrade().is_some_and(|u| {
            let g = u.global::<App>();
            g.get_typing() > 0 || g.get_renaming() > 0
        });
        let by_ctrl = ctrl.then(|| ctrl_key(text, shift)).flatten();
        let cmd = match text {
            // 開くと保存は、欄に打っている途中でも効かせる
            _ if matches!(by_ctrl, Some(Cmd::Save | Cmd::SaveAs | Cmd::OpenFiles)) => {
                self.run(by_ctrl.expect("ある"), 0);
                return true;
            }
            _ if is(Key::Escape) => Cmd::Cancel,
            _ if typing || self.ed.borrow().dialog != Dialog::None => return false,
            _ if is(Key::F2) => {
                self.rename();
                return true;
            }
            _ if by_ctrl.is_some() => by_ctrl.expect("ある"),
            _ if is(Key::Delete) || is(Key::Backspace) => Cmd::Delete,
            _ if is(Key::Return) => Cmd::Enter,
            _ => {
                let step = if shift { 10.0 } else { 1.0 };
                let by = match () {
                    _ if is(Key::LeftArrow) => pt(-step, 0.0),
                    _ if is(Key::RightArrow) => pt(step, 0.0),
                    _ if is(Key::UpArrow) => pt(0.0, -step),
                    _ if is(Key::DownArrow) => pt(0.0, step),
                    _ => return false,
                };
                self.ed.borrow_mut().nudge(by);
                self.refresh();
                return true;
            }
        };
        self.run(cmd, 0);
        true
    }
}

/// 小窓の親にする、この画面の番号。
fn owner_of(window: &slint::Window) -> isize {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    window
        .with_winit_window(|w| match w.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        })
        .unwrap_or(0)
}

/// 窓の左上とタスクバーの絵。exe に入れた物から、画面の拡大率に合う大きさを選ぶ。
fn set_icon(window: &slint::Window) {
    use winit::platform::windows::{IconExtWindows, WindowExtWindows};
    window.with_winit_window(|w| {
        let icon = |points: f64| {
            let n = (points * w.scale_factor()).round() as u32;
            winit::window::Icon::from_resource(1, Some((n, n).into())).ok()
        };
        w.set_window_icon(icon(16.0));
        w.set_taskbar_icon(icon(32.0));
    });
}

/// 別のスレッドで走らせて、画面を止めずに終わるのを待つ。
async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    type Slot<T> = Arc<Mutex<(Option<Result<T, String>>, Option<Waker>)>>;
    let slot: Slot<T> = Arc::default();
    let out = slot.clone();
    std::thread::spawn(move || {
        // 途中で止まっても、待ちっぱなしにしない
        let r = catch_unwind(AssertUnwindSafe(work))
            .unwrap_or_else(|_| Err("途中で止まりました。もう一度試してください。".into()));
        let mut s = out.lock().unwrap_or_else(PoisonError::into_inner);
        s.0 = Some(r);
        if let Some(w) = s.1.take() {
            w.wake();
        }
    });
    std::future::poll_fn(move |cx| {
        let mut s = slot.lock().unwrap_or_else(PoisonError::into_inner);
        match s.0.take() {
            Some(r) => Poll::Ready(r),
            None => {
                s.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    })
    .await
}

fn paths(files: &[rfd::FileHandle]) -> Vec<PathBuf> {
    files.iter().map(|f| f.path().into()).collect()
}

/// エクスプローラーでフォルダやページを開く。
fn explorer(target: impl AsRef<OsStr>) -> std::io::Result<()> {
    // 「,」は explorer の区切りなので、引用符で囲む。パスと URL に引用符は入らない
    let mut arg = OsString::from("\"");
    arg.push(target);
    arg.push("\"");
    std::process::Command::new(update::windows_dir().join("explorer.exe"))
        .raw_arg(arg)
        .spawn()
        .map(|_| ())
}

fn calibrate(name: &str, files: &[PathBuf]) -> Result<Lens, String> {
    let mut grids = Vec::new();
    let mut first: Option<((u32, u32), Shot)> = None;
    let mut skipped = Vec::new();
    for f in files {
        let label = f
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(f).map_err(|_| format!("「{label}」を読めませんでした。"))?;
        let (pic, shot) = photo::open(&bytes).map_err(|e| format!("「{label}」: {e}"))?;
        let size = (pic.w(), pic.h());
        match &first {
            None => first = Some((size, shot.clone())),
            Some((s, sh)) => {
                if *s != size || sh.camera != shot.camera || sh.focal != shot.focal {
                    return Err(format!(
                        "「{label}」は、大きさ・向き・カメラ・倍率のどれかがほかの写真と違います。同じ条件の写真だけを選んでください。"
                    ));
                }
            }
        }
        match photo::find_grid(&pic) {
            Some(g) => grids.push(g),
            None => skipped.push(label),
        }
    }
    let (size, shot) = first.ok_or("写真を選んでください。")?;
    let lens = photo::calibrate(name, &shot, size, &grids)?;
    if skipped.len() * 2 > files.len() {
        return Err(format!(
            "{} 枚のうち {} 枚で格子が見つかりませんでした。格子の全体が、ぶれずに大きく写るように撮り直してください。",
            files.len(),
            skipped.len()
        ));
    }
    Ok(lens)
}

fn connect(ui: &MainWindow, app: &Shared) {
    let g = ui.global::<App>();
    // 画面の論理ピクセルを、描画に使う物理ピクセルへ直す
    let at = {
        let ui = ui.as_weak();
        move |x: f32, y: f32| {
            let s = ui.upgrade().map_or(1.0, |u| u.window().scale_factor()) as f64;
            pt(x as f64 * s, y as f64 * s)
        }
    };
    g.on_run({
        let app = app.clone();
        move |c, n| app.run(c, n)
    });
    g.on_go({
        let app = app.clone();
        move |s| {
            if app.modal.get() {
                return;
            }
            app.flush();
            app.focus();
            app.ed.borrow_mut().go(s);
            if let Some(ui) = app.ui.upgrade() {
                ui.set_panel_scroll(0.0);
            }
            app.refresh();
        }
    });
    g.on_pick({
        let app = app.clone();
        move |t| {
            if app.modal.get() {
                return;
            }
            app.flush();
            app.focus();
            app.ed.borrow_mut().pick(t);
            app.refresh();
        }
    });
    g.on_set({
        let app = app.clone();
        move |f, n, t| {
            if app.modal.get() {
                return;
            }
            app.ed.borrow_mut().set(f, n, &t);
            app.refresh();
        }
    });
    g.on_resized({
        let (app, at) = (app.clone(), at.clone());
        move |w, h| {
            let p = at(w, h);
            app.ed
                .borrow_mut()
                .resize(p.x.round() as u32, p.y.round() as u32);
            app.refresh();
        }
    });
    g.on_down({
        let (app, at) = (app.clone(), at.clone());
        move |x, y, b, ctrl, shift| {
            if app.modal.get() {
                return;
            }
            app.flush();
            app.focus();
            let b = if b == 0 { Button::Left } else { Button::Other };
            app.ed.borrow_mut().down(at(x, y), b, Mods { ctrl, shift });
            app.refresh();
        }
    });
    g.on_moved({
        let (app, at) = (app.clone(), at.clone());
        move |x, y, shift| {
            if app.modal.get() {
                return;
            }
            let mut e = app.ed.borrow_mut();
            e.moved(at(x, y), shift);
            // 何も書いていないときは、動かしただけで描き直さない
            if e.dragging()
                || !matches!(
                    e.tool,
                    Tool::Select | Tool::Lines | Tool::Points | Tool::AddPoint
                )
            {
                app.refresh();
            }
        }
    });
    // 離した知らせは、小窓の間も通す。止めると、引いたままになる
    g.on_up({
        let (app, at) = (app.clone(), at.clone());
        move |x, y| {
            app.ed.borrow_mut().up(at(x, y));
            app.refresh();
        }
    });
    g.on_wheel({
        let (app, at) = (app.clone(), at.clone());
        move |x, y, d| {
            if app.modal.get() {
                return;
            }
            app.ed.borrow_mut().wheel(at(x, y), d as f64);
            app.refresh();
        }
    });
    g.on_key({
        let app = app.clone();
        move |t, c, s| app.key(&t, c, s)
    });
    g.on_leave({
        let app = app.clone();
        move || {
            app.focus();
            app.refresh();
        }
    });
    g.on_paste_key({
        let app = app.clone();
        move |typing| {
            if app.modal.get() {
                return true;
            }
            let has_text = || {
                arboard::Clipboard::new()
                    .is_ok_and(|mut c| c.get_text().is_ok_and(|t| !t.is_empty()))
            };
            if app.ed.borrow().dialog != Dialog::None || (typing && has_text()) {
                return false;
            }
            app.run(Cmd::Paste, 0);
            true
        }
    });
    // Slint 1.19 の winit 側はファイルのドロップを処理しないので、下の層から受け取る
    ui.window().on_winit_window_event({
        let (app, dropped) = (app.clone(), Rc::new(RefCell::new(Vec::new())));
        move |window, event| {
            // 拡大率の違うディスプレイへ移ったら、合う大きさの絵に替える
            if let winit::event::WindowEvent::ScaleFactorChanged { .. } = event {
                set_icon(window);
            }
            if let winit::event::WindowEvent::DroppedFile(path) = event {
                // まとめて落とすと 1 つずつ届くので、そろうのを待って開く
                dropped.borrow_mut().push(path.clone());
                let (app, dropped) = (app.clone(), dropped.clone());
                Timer::single_shot(Duration::from_millis(80), move || {
                    let files = std::mem::take(&mut *dropped.borrow_mut());
                    if !files.is_empty() && !app.modal.get() {
                        let r = app.open(&files);
                        app.report(r);
                    }
                });
            }
            EventResult::Propagate
        }
    });
    ui.window().on_close_requested({
        let app = app.clone();
        move || {
            if app.modal.get() {
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            app.flush();
            let mut e = app.ed.borrow_mut();
            // 下書きを変えていれば、先に決めるかやめるかを選んでもらう
            if e.recog_blocks_close() {
                drop(e);
                app.refresh();
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            if e.dirty() && !e.doc.parts.is_empty() {
                e.then = Some(Then::Quit);
                e.dialog = Dialog::Confirm;
                drop(e);
                app.refresh();
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            drop(e);
            app.finish();
            slint::CloseRequestResponse::HideWindow
        }
    });
}

fn start(quiet: bool, dir: &Path) -> Result<(MainWindow, Shared), Box<dyn std::error::Error>> {
    let ui = MainWindow::new()?;
    let settings = dir.join("settings.json");
    let (set, note) = Settings::load(&settings);
    let (auto, left) = AutoSave::start(&dir.join("autosave"));
    let mut ed = Editor::new(set);
    ed.guide.on = !quiet;
    if let Some(t) = note {
        ed.warn(t);
    }
    if !left.is_empty() {
        ed.left_over = left;
        ed.dialog = Dialog::Restore;
    }
    let app: Shared = Rc::new(Main {
        ui: ui.as_weak(),
        ed: RefCell::new(ed),
        queued: Cell::new(false),
        page: Cell::new(None),
        busy: RefCell::default(),
        jobs: RefCell::default(),
        auto: RefCell::new(auto),
        copied: Cell::new(None),
        auto_rev: Cell::new(0),
        auto_busy: Cell::new(false),
        settings,
        quiet,
        modal: Cell::new(false),
    });
    let g = ui.global::<App>();
    g.set_version(env!("CARGO_PKG_VERSION").into());
    g.set_released(update::RELEASED.into());
    // 全文は長いので、画面には一覧だけを出す
    let notices = include_str!("../../../THIRD-PARTY-NOTICES.txt");
    let list = notices.split("\n====").next().unwrap_or_default();
    g.set_notices(
        format!("{list}\nライセンスの全文は、同梱の THIRD-PARTY-NOTICES.txt にあります。").into(),
    );
    connect(&ui, &app);
    app.refresh();
    Ok((ui, app))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .select()?;
    if args.first().is_some_and(|a| a == "--shots") {
        let dir = PathBuf::from(
            args.get(1)
                .ok_or("--shots の後に保存先を指定してください")?,
        );
        let only = args.iter().position(|a| a == "--only");
        let only = only.and_then(|i| args.get(i + 1));
        let light = args.iter().any(|a| a == "--light");
        return shots::run(&dir, light, only.map_or("", |s| s));
    }
    if args.first().is_some_and(|a| a == "--speed") {
        shots::speed();
        return Ok(());
    }
    let (ui, app) = start(false, &store::data_dir())?;
    // パターンは、ソフトと同じ場所のフォルダに置く
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        app.ed.borrow_mut().set_pattern_home(d.join("パターン"));
    }
    let files: Vec<PathBuf> = args.iter().map(PathBuf::from).collect();
    if !files.is_empty() {
        let r = app.open(&files);
        app.report(r);
    }
    let (poll, backup) = (Timer::default(), Timer::default());
    poll.start(TimerMode::Repeated, Duration::from_millis(150), {
        let app = app.clone();
        move || app.poll()
    });
    backup.start(TimerMode::Repeated, AUTOSAVE, {
        let app = app.clone();
        move || {
            app.save_backup(false);
        }
    });
    // 窓は動き始めてから作られるので、できるのを待つ
    let weak = ui.as_weak();
    slint::spawn_local(async move {
        if let Some(ui) = weak.upgrade()
            && ui.window().winit_window().await.is_ok()
        {
            set_icon(ui.window());
        }
    })?;
    ui.run()?;
    Ok(())
}

/// 上書きになるファイルのうち、保存の小窓で確かめた `chosen` でない物。Windows は大文字と小文字を区別しない。
fn unconfirmed(chosen: &Path, targets: &[PathBuf]) -> Vec<PathBuf> {
    let low = |f: &Path| f.to_string_lossy().to_lowercase();
    targets
        .iter()
        .filter(|t| low(t) != low(chosen) && t.exists())
        .cloned()
        .collect()
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn 小窓で確かめていない名前の上書きだけを_訊く() {
        let dir = std::env::temp_dir().join(format!("katagami_over_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<PathBuf> = ["a.dxf", "a_1.dxf", "a_2.dxf"]
            .iter()
            .map(|n| dir.join(n))
            .collect();
        std::fs::write(&files[0], "x").unwrap();
        std::fs::write(&files[1], "x").unwrap();
        // 選んだ名前そのものは、保存の小窓で確かめてある
        assert_eq!(unconfirmed(&dir.join("A.DXF"), &files), [files[1].clone()]);
        // 拡張子を付け直すと重なる場合は、確かめていない
        assert_eq!(unconfirmed(&dir.join("a"), &files[..1]), files[..1]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    const NOW: Now = Now {
        year: 2026,
        month: 1,
        weekday: 0,
        day: 5,
        hour: 9,
        minute: 7,
        second: 3,
        milli: 0,
    };

    #[test]
    fn 使われていない名前は_そのまま() {
        assert_eq!(free_name("型紙.pdf", NOW, |_| false), "型紙.pdf");
    }

    #[test]
    fn 使われている名前には_日時を付けて空きにする() {
        let used = |list: &'static [&str]| move |n: &str| list.contains(&n);
        let a = used(&["a.v2.pdf"]);
        assert_eq!(free_name("a.v2.pdf", NOW, a), "a.v2_20260105-0907.pdf");
        let b = used(&["a.pdf", "a_20260105-0907.pdf"]);
        assert_eq!(free_name("a.pdf", NOW, b), "a_20260105-090703.pdf");
        let c = used(&[
            "a.pdf",
            "a_20260105-0907.pdf",
            "a_20260105-090703.pdf",
            "a_20260105-090703_2.pdf",
        ]);
        assert_eq!(free_name("a.pdf", NOW, c), "a_20260105-090703_3.pdf");
    }

    #[test]
    fn 今の時刻が取れる() {
        let now = local_time();
        assert!(now.year >= 2026 && (1..=12).contains(&now.month) && now.day >= 1);
    }

    #[test]
    fn 上書きは_進めると答えたときだけ() {
        use rfd::MessageDialogResult as R;
        assert!(agreed(&R::Ok));
        assert!(agreed(&R::Custom("上書きする".into())));
        assert!(!agreed(&R::Cancel));
        assert!(!agreed(&R::Custom("上書きをやめる".into())));
    }
}

#[cfg(test)]
mod job_tests {
    use super::*;

    fn app(name: &str) -> (Shared, PathBuf) {
        let dir = std::env::temp_dir().join(format!("katagami_job_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (auto, _) = AutoSave::start(&dir);
        let app = Main {
            ui: slint::Weak::default(),
            ed: RefCell::new(Editor::new(Settings::default())),
            // 画面がないので、描き直しは頼まない
            queued: Cell::new(true),
            page: Cell::new(None),
            busy: RefCell::default(),
            jobs: RefCell::default(),
            auto: RefCell::new(auto),
            copied: Cell::new(None),
            auto_rev: Cell::new(0),
            auto_busy: Cell::new(false),
            settings: dir.join("settings.json"),
            quiet: false,
            modal: Cell::new(false),
        };
        (Rc::new(app), dir)
    }

    #[test]
    fn レンズの計算が終わっても_自動保存中の印は残る() {
        let (app, dir) = app("lens");
        let (tx, rx) = channel();
        tx.send(Done::Lens(Box::new(Err("だめ".into())))).unwrap();
        app.jobs.borrow_mut().push((Kind::Lens, rx));
        app.auto_busy.set(true);
        app.poll();
        assert!(app.auto_busy.get());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn 終了は_書いている途中の自動保存を待ってから消す() {
        let (app, dir) = app("quit");
        let file = app.auto.borrow().file();
        let (tx, rx) = channel();
        let to = file.clone();
        let slow = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            store::write_file(&to, b"x").unwrap();
            let _ = tx.send(Done::AutoSave(1, Ok(())));
        });
        app.jobs.borrow_mut().push((Kind::AutoSave(1), rx));
        app.auto_busy.set(true);
        app.finish();
        slow.join().unwrap();
        assert!(
            !file.exists(),
            "消した後で書かれて、次の起動で復元を訊いてしまう"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn caps_lock_が入っていても_ctrl_のキーは同じ働き() {
        for (text, shift, want) in [
            ("s", false, Cmd::Save),
            ("S", false, Cmd::Save),
            ("S", true, Cmd::SaveAs),
            ("s", true, Cmd::SaveAs),
            ("Z", false, Cmd::Undo),
            ("Z", true, Cmd::Redo),
            ("z", true, Cmd::Redo),
            ("Y", false, Cmd::Redo),
            ("C", false, Cmd::Copy),
            ("A", false, Cmd::SelectAll),
            ("D", false, Cmd::Duplicate),
            ("O", false, Cmd::OpenFiles),
            ("0", false, Cmd::Fit),
        ] {
            assert_eq!(ctrl_key(text, shift), Some(want), "{text} shift={shift}");
        }
        assert_eq!(ctrl_key("q", false), None);
    }
}
