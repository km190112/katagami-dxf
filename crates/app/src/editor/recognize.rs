//! 「外形の認識」専用の画面。設定とブラシは下書きに持ち、「決める」まで作業を変えない。
//! 画面に出す線と、決めて作業に入る線は、同じ計算の結果を使う。

use super::*;
use katagami_core::doc::Traced;

/// 画面を開いている間に、ほかの操作をしようとしたときの知らせ
pub const BUSY: &str = "先に「この外形で決める」か「やめる」を押してください。";

/// 開いている間も効く操作
pub fn recog_allows(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Save
            | Cmd::SaveAs
            | Cmd::AnswerSave
            | Cmd::AnswerDiscard
            | Cmd::CloseDialog
            | Cmd::Cancel
            | Cmd::Enter
            | Cmd::Undo
            | Cmd::Redo
            | Cmd::Fit
            | Cmd::FitSelected
            | Cmd::ZoomIn
            | Cmd::ZoomOut
            | Cmd::Auto
            | Cmd::Invert
            | Cmd::Flatten
            | Cmd::ClearStrokes
            | Cmd::Mask
            | Cmd::Holes
            | Cmd::RecogPrev
            | Cmd::RecogNext
            | Cmd::RecogApply
            | Cmd::RecogReplace
            | Cmd::RecogKeep
            | Cmd::RecogQuit
            | Cmd::RecogDiscard
    )
}

/// 部品 1 個分の下書き
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub part: Id,
    pub bin: Binarize,
    /// 内側の穴もカット線にするか
    pub holes: bool,
}

/// 認識した結果。同じ設定なら作り直さない。鍵の画像は、番地が使い回されないように持っておく。
pub struct Found {
    part: Id,
    pic: Arc<Picture>,
    bin: Binarize,
    /// 使ったしきい値
    pub threshold: u8,
    pub lines: Arc<Vec<Traced>>,
    /// 白黒の絵と、その左上 (画像の画素)
    pub mask: Arc<Picture>,
    pub at: Pt,
}

/// 開く前の状態
struct Back {
    step: Step,
    view: View,
    auto_fit: bool,
    parts: Vec<Id>,
    source: Option<Id>,
    lines: Vec<Id>,
}

pub struct Recog {
    pub items: Vec<Item>,
    pub at: usize,
    start: Vec<Item>,
    undo: Vec<(usize, Item)>,
    redo: Vec<(usize, Item)>,
    merge: Option<(Field, Instant)>,
    pub view: View,
    /// 白黒で見る
    pub mask: bool,
    found: Option<Found>,
    /// ほかの部品を見ている間も、線は残す
    done: Vec<Option<(Binarize, Arc<Vec<Traced>>)>>,
    back: Back,
}

impl Recog {
    pub fn item(&self) -> &Item {
        &self.items[self.at]
    }
    pub fn changed(&self) -> bool {
        self.items != self.start
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// 1 個分の認識。
fn recognize(pic: &Arc<Picture>, part: &Part, bin: &Binarize) -> Option<Found> {
    let crop = (!part.crop.is_empty()).then_some(&part.crop[..]);
    let f = Bits::new(pic, bin, crop)?;
    let mask = Arc::new(Picture::new(f.w as u32, f.h as u32, f.mask())?);
    Some(Found {
        part: part.id,
        pic: pic.clone(),
        bin: bin.clone(),
        threshold: f.threshold,
        lines: Arc::new(Traced::of(&f)),
        mask,
        at: pt(f.x0 as f64, f.y0 as f64),
    })
}

impl Editor {
    /// いま見ている部品の認識の結果。設定が変わっていれば、ここで 1 回だけ計算する。
    pub fn found(&mut self) -> Option<&Found> {
        let r = self.recog.as_mut()?;
        let item = &r.items[r.at];
        let part = self.doc.part(item.part)?;
        let pic = self.doc.picture(part)?;
        let fresh = r
            .found
            .as_ref()
            .is_some_and(|f| f.part == part.id && Arc::ptr_eq(&f.pic, pic) && f.bin == item.bin);
        if !fresh {
            r.found = recognize(pic, part, &item.bin);
            if let Some(f) = &r.found {
                r.done[r.at] = Some((f.bin.clone(), f.lines.clone()));
            }
        }
        r.found.as_ref()
    }

    /// 見つけた外形と穴の数と、直し方の案内。
    pub fn recog_words(&mut self) -> (String, String) {
        let Some(f) = self.found() else {
            return (
                String::new(),
                "この部品は、認識できる大きさがありません。".into(),
            );
        };
        let holes = f.lines.iter().filter(|l| l.hole).count();
        let outer = f.lines.len() - holes;
        let dotted = f.lines.iter().any(|l| l.inner);
        let advice = if outer == 0 {
            "外形が見つかりません。しきい値を変えるか、「白と黒を入れ替える」「明るさのむらに合わせる」を試してください。".into()
        } else if f.lines.len() > 20 {
            "線が多すぎます。「ごみを取る」「穴を埋める」の画素数を大きくするか、しきい値を変えてください。"
                .into()
        } else {
            String::new()
        };
        let mut counts = format!("外形 {outer} 個・穴 {holes} 個");
        if dotted && self.recog.as_ref().is_some_and(|r| !r.item().holes) {
            counts += "\n点線の穴は、カット線になりません";
        }
        (counts, advice)
    }

    /// 認識の画面で変えた内容があれば、知らせて true を返す (窓は閉じない)。
    pub fn recog_blocks_close(&mut self) -> bool {
        let block = self.recog.as_ref().is_some_and(|r| r.changed());
        if block {
            self.warn(BUSY);
        }
        block
    }

    /// 認識の画面を開いている間は、ファイルを開いたり取り込んだりしない。
    pub fn openable(&self) -> Result<(), String> {
        match self.recog {
            Some(_) => Err(BUSY.into()),
            None => Ok(()),
        }
    }

    /// 対象の部品の画像の範囲 (元の単位)
    pub(super) fn recog_area(&self) -> Option<Rect> {
        let p = self.doc.part(self.recog.as_ref()?.item().part)?;
        self.doc.picture_box(p)
    }

    fn recog_open(&mut self) -> Result<(), String> {
        let can = |p: &&Part| self.doc.picture(p).is_some();
        let chosen: Vec<&Part> = self
            .parts
            .iter()
            .filter_map(|id| self.doc.part(*id))
            .collect();
        let targets: Vec<&Part> = if chosen.is_empty() {
            self.doc
                .parts
                .iter()
                .filter(can)
                .filter(|p| !p.origin)
                .collect()
        } else {
            chosen.into_iter().filter(can).collect()
        };
        let items: Vec<Item> = targets
            .iter()
            .filter_map(|p| {
                Some(Item {
                    part: p.id,
                    bin: self.doc.binarize(p)?.clone(),
                    holes: p.finish.holes,
                })
            })
            .collect();
        if items.is_empty() {
            return Err(if self.parts.is_empty() {
                "認識する画像がありません。写真などを開いてください。"
            } else {
                "画像の部品を選んでください。図面の線は、認識しなくても使えます。"
            }
            .into());
        }
        let back = Back {
            step: self.step,
            view: self.sheet_view,
            auto_fit: self.auto_fit,
            parts: self.parts.clone(),
            source: self.source,
            lines: self.lines.clone(),
        };
        self.pick(Tool::Select);
        self.recog = Some(Box::new(Recog {
            done: vec![None; items.len()],
            start: items.clone(),
            items,
            at: 0,
            undo: vec![],
            redo: vec![],
            merge: None,
            view: self.sheet_view,
            mask: false,
            found: None,
            back,
        }));
        self.fit();
        self.say("");
        Ok(())
    }

    fn recog_leave(&mut self) {
        let Some(r) = self.recog.take() else { return };
        self.dialog = Dialog::None;
        self.drag = Drag::None;
        self.draft.clear();
        self.step = r.back.step;
        self.tool = first_tool(self.step);
        self.sheet_view = r.back.view;
        self.auto_fit = r.back.auto_fit;
        self.parts = r.back.parts;
        self.source = r.back.source;
        self.lines = r.back.lines;
        if self.auto_fit {
            self.fit();
        }
    }

    /// 下書きを書き換える。`key` が同じで続けて変わる物は、元に戻すときに 1 回にまとめる。
    pub(super) fn recog_edit(&mut self, key: Option<Field>, f: impl FnOnce(&mut Item)) {
        let Some(r) = &mut self.recog else { return };
        let now = Instant::now();
        let same = key.is_some_and(|k| {
            r.merge
                .is_some_and(|(m, t)| m == k && now - t < Duration::from_secs(2))
        });
        let old = r.items[r.at].clone();
        f(&mut r.items[r.at]);
        r.merge = key.map(|k| (k, now));
        if r.items[r.at] == old {
            return;
        }
        if !same {
            r.undo.push((r.at, old));
            if r.undo.len() > UNDO_MAX {
                r.undo.remove(0);
            }
        }
        r.redo.clear();
    }

    /// ブラシの 1 ひと筆を下書きに足す。塗れる量を超えるときは足さない。
    pub(super) fn recog_stroke(&mut self, stroke: Stroke) {
        let Some(r) = &self.recog else { return };
        let mut trial = self.doc.clone();
        for (i, item) in r.items.iter().enumerate() {
            let mut bin = item.bin.clone();
            if i == r.at {
                bin.strokes.push(stroke.clone());
            }
            if let Some(p) = trial.part_mut(item.part) {
                p.bin = Some(Arc::new(bin));
            }
        }
        match trial.brush_fits() {
            Ok(()) => self.recog_edit(None, |i| i.bin.strokes.push(stroke)),
            Err(e) => self.warn(e),
        }
    }

    fn recog_history(&mut self, back: bool) {
        let Some(r) = &mut self.recog else { return };
        let from = if back { &mut r.undo } else { &mut r.redo };
        let Some((at, item)) = from.pop() else { return };
        let now = std::mem::replace(&mut r.items[at], item);
        if back {
            r.redo.push((at, now));
        } else {
            r.undo.push((at, now));
        }
        r.merge = None;
        let moved = r.at != at;
        r.at = at;
        if moved {
            // 引いている途中の跡は、別の部品に付けない
            self.draft.clear();
            self.drag = Drag::None;
            self.fit();
        }
    }

    fn recog_go(&mut self, at: usize) {
        if let Some(r) = &mut self.recog
            && at < r.items.len()
            && at != r.at
        {
            r.at = at;
            r.merge = None;
            r.found = None;
            self.draft.clear();
            self.drag = Drag::None;
            self.fit();
        }
    }

    /// 認識した後で手で直した線がある部品があるか
    fn recog_edited(&self) -> bool {
        let Some(r) = &self.recog else { return false };
        r.items.iter().any(|i| {
            self.doc
                .part(i.part)
                .is_some_and(|p| p.lines.iter().any(|l| l.traced && l.edited))
        })
    }

    /// 下書きを作業に入れる。元に戻すのは 1 回。
    fn recog_commit(&mut self, keep: bool) {
        let Some(r) = &self.recog else { return };
        let items = r.items.clone();
        let jobs: Vec<_> = items.iter().map(|i| (i.part, &i.bin)).collect();
        let known: Vec<_> = items
            .iter()
            .zip(&r.done)
            .map(|(i, d)| d.as_ref().filter(|d| d.0 == i.bin).map(|d| d.1.clone()))
            .collect();
        let lines = match self.doc.traced(&jobs, &known) {
            Ok(lines) => lines,
            Err(e) => {
                self.dialog = Dialog::None;
                return self.warn(e);
            }
        };
        let done = self.edit(|d| {
            let mut counts = Vec::new();
            for (item, found) in items.iter().zip(&lines) {
                let p = d.part_mut(item.part).ok_or("部品がありません。")?;
                p.finish.holes = item.holes;
                let source = p.source;
                let base = d.source(source).and_then(|s| s.image.as_ref());
                let own = base.is_none_or(|i| i.bin != item.bin);
                let p = d.part_mut(item.part).ok_or("部品がありません。")?;
                p.bin = own.then(|| Arc::new(item.bin.clone()));
                // 認識できる大きさがない部品は、今の線を消さない
                counts.push(match found {
                    Some(found) => d.put_traced(item.part, found, keep)?,
                    None => 0,
                });
            }
            d.brush_fits()?;
            Ok(counts)
        });
        let Some(counts) = done else {
            self.dialog = Dialog::None;
            return;
        };
        // しきい値などは、次に開く画像の初めの値にする
        if let Some(last) = items.last() {
            self.set.bin = Binarize {
                strokes: vec![],
                ..last.bin.clone()
            };
            self.set_dirty = true;
        }
        self.recog_leave();
        self.lines.clear();
        self.points.clear();
        let none = counts.iter().filter(|c| **c == 0).count();
        let sum: usize = counts.iter().sum();
        if none > 0 {
            self.warn(format!("{none} 個の部品で、外形が見つかりませんでした。「外形を認識…」で、しきい値か白黒の入れ替えを変えてください。"));
        } else {
            self.say(format!("外形を {sum} 個決めました。"));
        }
    }

    pub(super) fn recog_command(&mut self, cmd: Cmd, n: usize) -> Result<(), String> {
        if self.recog.is_none() {
            if cmd == Cmd::Recognize && self.dialog == Dialog::None {
                self.fixed()?;
                return self.recog_open();
            }
            return Ok(());
        }
        if !recog_allows(cmd) {
            return Err(BUSY.into());
        }
        // 確かめの小窓が開いている間は、その答えだけを受け付ける
        if self.dialog != Dialog::None {
            match cmd {
                Cmd::CloseDialog | Cmd::Cancel => self.close_dialog(),
                Cmd::RecogReplace if self.dialog == Dialog::RecognizeReplace => {
                    self.recog_commit(false)
                }
                Cmd::RecogKeep if self.dialog == Dialog::RecognizeReplace => {
                    self.recog_commit(true)
                }
                Cmd::RecogDiscard if self.dialog == Dialog::RecognizeDiscard => self.recog_leave(),
                _ => {}
            }
            return Ok(());
        }
        let at = self.recog.as_ref().map_or(0, |r| r.at);
        match cmd {
            Cmd::Undo => self.recog_history(true),
            Cmd::Redo => self.recog_history(false),
            Cmd::Fit | Cmd::FitSelected => self.fit(),
            Cmd::ZoomIn | Cmd::ZoomOut => {
                let c = pt(self.size.0 as f64 / 2.0, self.size.1 as f64 / 2.0);
                self.view_mut()
                    .zoom_at(c, if cmd == Cmd::ZoomIn { 1.25 } else { 0.8 });
                self.auto_fit = false;
            }
            Cmd::Auto => {
                // 自動をやめるときは、自動で決めた値から始める
                let now = self.found().map(|f| f.threshold);
                self.recog_edit(None, |i| {
                    i.bin.auto = !i.bin.auto;
                    if let (false, Some(t)) = (i.bin.auto, now) {
                        i.bin.threshold = t;
                    }
                });
            }
            Cmd::Invert => self.recog_edit(None, |i| i.bin.invert = !i.bin.invert),
            Cmd::Flatten => self.recog_edit(None, |i| i.bin.flatten = !i.bin.flatten),
            Cmd::ClearStrokes => self.recog_edit(None, |i| i.bin.strokes.clear()),
            Cmd::Holes => self.recog_edit(None, |i| i.holes = !i.holes),
            Cmd::Mask => {
                if let Some(r) = &mut self.recog {
                    r.mask = n == 1;
                }
            }
            Cmd::RecogPrev => self.recog_go(at.saturating_sub(1)),
            Cmd::RecogNext => self.recog_go(at + 1),
            Cmd::RecogApply => {
                if self.recog_edited() {
                    self.dialog = Dialog::RecognizeReplace;
                } else {
                    self.recog_commit(false);
                }
            }
            Cmd::RecogQuit | Cmd::Cancel => {
                if self.recog.as_ref().is_some_and(|r| r.changed()) {
                    self.dialog = Dialog::RecognizeDiscard;
                } else {
                    self.recog_leave();
                }
            }
            _ => {}
        }
        Ok(())
    }
}
