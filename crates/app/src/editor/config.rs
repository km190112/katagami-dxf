//! 設定画面。カット範囲と作業シートの登録、出力の初期値、パターンの保存先、線の分け方。

use super::*;
use katagami_core::print::{Facing, Paper, Print, Shown};
use katagami_core::store::{
    AREA_SIDE, DxfDefault, MAX_SIZE_NAME, MAX_SIZES, PaperSize, SHEET_SIDE,
};

/// 設定画面の項目
pub const TAB_RANGE: usize = 0;
pub const TAB_SHEET: usize = 1;

impl Editor {
    /// いま開いている項目の、登録の一覧と初期値の名前
    pub fn entries(&self) -> (&[PaperSize], &str) {
        if self.set_tab == TAB_SHEET {
            (&self.set.sheets, &self.set.sheet_default)
        } else {
            (&self.set.ranges, &self.set.range_default)
        }
    }

    /// 今の作業で使っている大きさ
    pub fn entry_now(&self) -> (f64, f64) {
        if self.set_tab == TAB_SHEET {
            self.doc.sheet
        } else {
            self.set.range
        }
    }

    fn entries_edit(&mut self, f: impl FnOnce(&mut Vec<PaperSize>, &mut String)) {
        let sheet = self.set_tab == TAB_SHEET;
        self.settings(|s| {
            if sheet {
                f(&mut s.sheets, &mut s.sheet_default)
            } else {
                f(&mut s.ranges, &mut s.range_default)
            }
        });
    }

    fn pick_entry(&mut self, i: Option<usize>) {
        let found = i.and_then(|i| self.entries().0.get(i).cloned());
        self.entry_pick = found.as_ref().and(i);
        let text = |v: Option<f64>| v.map(input::show).unwrap_or_default();
        let name = found.as_ref().map(|s| s.name.clone()).unwrap_or_default();
        self.put(Field::EntryName, name);
        self.put(Field::EntryW, text(found.as_ref().map(|s| s.w)));
        self.put(Field::EntryH, text(found.as_ref().map(|s| s.h)));
    }

    fn open_tab(&mut self, tab: usize) {
        self.dialog = Dialog::Settings;
        self.set_tab = tab.min(5);
        if self.set_tab == 3 {
            self.read_patterns();
        }
        // 使っている大きさの登録を、選んだ状態で出す
        let now = self.entry_now();
        let found = self.entries().0.iter().position(|s| (s.w, s.h) == now);
        self.pick_entry(if self.set_tab <= TAB_SHEET {
            found
        } else {
            None
        });
    }

    /// 欄に入れた名前と大きさ。
    fn typed_entry(&self) -> Result<PaperSize, String> {
        let side = if self.set_tab == TAB_SHEET {
            SHEET_SIDE
        } else {
            AREA_SIDE
        };
        let (w, h) = (self.mm(Field::EntryW)?, self.mm(Field::EntryH)?);
        if !side.contains(&w) || !side.contains(&h) {
            return Err(format!(
                "幅と高さは、{}〜{} mm にしてください。",
                input::show(*side.start()),
                input::show(*side.end())
            ));
        }
        let name = match self.form(Field::EntryName).trim() {
            "" => format!("{} × {} mm", input::show(w), input::show(h)),
            t => t.to_string(),
        };
        if name.chars().count() > MAX_SIZE_NAME {
            return Err(format!("名前は {MAX_SIZE_NAME} 文字までにしてください。"));
        }
        Ok(PaperSize { name, w, h })
    }

    /// `from` は直している登録の番号。同じ名前の別の登録があれば、確かめる。
    fn keep_entry(&mut self, from: Option<usize>, size: PaperSize) -> Result<(), String> {
        let list = self.entries().0;
        let same = list.iter().position(|s| s.name == size.name);
        if same.is_some_and(|i| Some(i) != from) {
            self.pending = Some(Pending::Entry { from, size });
            self.dialog = Dialog::SettingsEntry;
        } else if from.is_none() && list.len() >= MAX_SIZES {
            return Err(format!(
                "登録できるのは {MAX_SIZES} 件までです。使わない物を消してください。"
            ));
        } else {
            self.write_entry(from, size);
        }
        Ok(())
    }

    fn write_entry(&mut self, from: Option<usize>, size: PaperSize) {
        let name = size.name.clone();
        self.entries_edit(|list, default| {
            let old = from.and_then(|i| list.get(i)).map(|s| s.name.clone());
            match list.iter().position(|s| s.name == size.name) {
                // 別の名前を同じ名前に直したときは、元の登録をなくす
                Some(i) => {
                    list[i] = size.clone();
                    if let Some(f) = from.filter(|f| *f != i) {
                        list.remove(f);
                    }
                }
                None => match from.and_then(|f| list.get_mut(f)) {
                    Some(s) => *s = size.clone(),
                    None => list.push(size.clone()),
                },
            }
            if old.as_deref() == Some(default.as_str()) {
                default.clone_from(&size.name);
            }
        });
        let at = self.entries().0.iter().position(|s| s.name == name);
        self.pick_entry(at);
        self.say(format!("「{name}」を登録しました。"));
    }

    fn picked_entry(&self) -> Result<(usize, PaperSize), String> {
        self.entry_pick
            .and_then(|i| Some((i, self.entries().0.get(i)?.clone())))
            .ok_or_else(|| "一覧で、登録を選んでください。".into())
    }

    pub(super) fn config_command(&mut self, cmd: Cmd, n: usize) -> Result<(), String> {
        match cmd {
            Cmd::MachineDialog => self.open_tab(TAB_RANGE),
            Cmd::SettingsOpen | Cmd::SettingsTab => self.open_tab(n),
            Cmd::EntryPick => self.pick_entry(Some(n)),
            Cmd::EntryAdd => {
                let size = self.typed_entry()?;
                self.keep_entry(None, size)?;
            }
            Cmd::EntrySave => {
                let (i, _) = self.picked_entry()?;
                let size = self.typed_entry()?;
                self.keep_entry(Some(i), size)?;
            }
            Cmd::EntryOverwrite => {
                if let Some(Pending::Entry { from, size }) = self.pending.take() {
                    self.dialog = Dialog::Settings;
                    self.write_entry(from, size);
                }
            }
            Cmd::EntryRemove => {
                let (i, size) = self.picked_entry()?;
                if self.entries().0.len() <= 1 {
                    return Err("最後の 1 件は消せません。".into());
                }
                self.entries_edit(|list, default| {
                    list.remove(i);
                    if *default == size.name {
                        default.clone_from(&list[0].name);
                    }
                });
                self.pick_entry(None);
                self.say(format!("「{}」の登録を消しました。", size.name));
            }
            Cmd::EntryDefault => {
                let (_, size) = self.picked_entry()?;
                let name = size.name.clone();
                self.entries_edit(|_, default| *default = name);
                self.say(format!(
                    "新しい作業は「{}」で始めます。今の作業は変わりません。",
                    size.name
                ));
            }
            Cmd::EntryUse => {
                let (_, size) = self.picked_entry()?;
                if self.set_tab == TAB_SHEET {
                    self.sheet((size.w, size.h));
                } else {
                    self.settings(|s| s.range = (size.w, size.h));
                }
                self.say(format!("今の作業で「{}」を使います。", size.name));
            }
            // 手順 3 の選択欄。一覧の後ろは「自由な大きさ」
            Cmd::SheetChoose => {
                if let Some(s) = self.set.sheets.get(n).cloned() {
                    self.sheet((s.w, s.h));
                }
            }
            Cmd::KeepDxf => {
                let s = &self.set;
                let d = DxfDefault {
                    paper: s.paper,
                    paper_choice: self.paper_choice(),
                    overlap: s.overlap,
                    mark_len: s.mark_len,
                    mark_count: s.mark_count,
                    mark_inset: s.mark_inset,
                    material: s.material.clone(),
                    only_selected: self.only_selected,
                };
                self.settings(|s| s.dxf_default = Some(d));
                self.say("今の DXF の設定を、新しい作業の初期値にしました。");
            }
            Cmd::KeepPdf => {
                let p = Print {
                    sheets: vec![],
                    moved: false,
                    ..self.doc.print.clone()
                };
                self.settings(|s| s.pdf_default = Some(p));
                self.say("今の PDF の設定を、新しい作業の初期値にしました。");
            }
            Cmd::PdirDefault => {
                self.settings(|s| s.pattern_dir.clear());
                self.pattern_dir = self.pattern_home.clone();
                self.read_patterns();
                self.say("パターンの保存先を、最初の場所に戻しました。");
            }
            Cmd::ResetAsk => self.dialog = Dialog::SettingsReset,
            _ => {}
        }
        Ok(())
    }

    /// ソフトと同じ場所のフォルダ。保存先を決めていなければ、ここを使う。
    pub fn set_pattern_home(&mut self, home: PathBuf) {
        self.pattern_home = home;
        if self.set.pattern_dir.as_os_str().is_empty() {
            self.pattern_dir = self.pattern_home.clone();
        }
    }

    /// 保存先を変える。書けない場所なら、理由を返して変えない。
    /// 今までのフォルダのファイルは、そのままにする。
    pub fn change_pattern_dir(&mut self, dir: &FilePath) -> Result<(), String> {
        if !dir.is_dir() {
            return Err("フォルダが見つかりません。".into());
        }
        // 試しに 1 つ作れるかで確かめる。作った物は、その場で消す
        let probe = dir.join(format!(".katagami-{}.tmp", std::process::id()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
            .map_err(|_| "このフォルダには書けません。ほかの場所を選んでください。")?;
        let _ = std::fs::remove_file(&probe);
        let custom = if dir == self.pattern_home {
            PathBuf::new()
        } else {
            dir.to_path_buf()
        };
        self.settings(|s| s.pattern_dir = custom);
        self.pattern_dir = dir.into();
        self.read_patterns();
        self.say("パターンの保存先を変えました。今までのフォルダのファイルは、そのままです。");
        Ok(())
    }

    /// 決めた保存先が、なくなっているか (USB や共有フォルダを外したとき)
    pub fn pattern_missing(&self) -> bool {
        !self.set.pattern_dir.as_os_str().is_empty()
            && self.pattern_dir == self.set.pattern_dir
            && !self.pattern_dir.is_dir()
    }

    /// 出力の初期値の説明 (DXF、PDF)
    pub fn default_words(&self) -> (String, String) {
        let s = &self.set;
        let material = |name: &str| {
            if name.is_empty() {
                "なし".to_string()
            } else {
                name.to_string()
            }
        };
        let yes = |b: bool| if b { "出す" } else { "出さない" };
        let show = input::show;
        let now = DxfDefault {
            paper: s.paper,
            paper_choice: self.paper_choice(),
            overlap: s.overlap,
            mark_len: s.mark_len,
            mark_count: s.mark_count,
            mark_inset: s.mark_inset,
            material: s.material.clone(),
            only_selected: self.only_selected,
        };
        let d = s.dxf_default.as_ref().unwrap_or(&now);
        let head = if s.dxf_default.is_some() {
            ""
        } else {
            "まだ決めていません。最後に使った値で始まります。\n"
        };
        let choice = match d.paper_choice.as_str() {
            "" => "大きさで指定",
            c => c,
        };
        let dxf = format!(
            "{head}紙: {choice} ({} × {} mm)\n重ね幅: {} mm\n合わせ印: 長さ {} mm・{} か所・端から {} mm\n材料の補正: {}\n選んだ部品だけ: {}",
            show(d.paper.0),
            show(d.paper.1),
            show(d.overlap),
            show(d.mark_len),
            d.mark_count,
            show(d.mark_inset),
            material(&d.material),
            if d.only_selected {
                "はい"
            } else {
                "いいえ"
            },
        );
        let p = s.pdf_default.clone().unwrap_or_default();
        let kind = match p.kind {
            Paper::Auto => "自動 (A4 と A3)".to_string(),
            Paper::A4 => "A4".into(),
            Paper::A3 => "A3".into(),
            Paper::Custom(w, h) => format!("{} × {} mm", show(w), show(h)),
        };
        let facing = match p.facing {
            Facing::Landscape => "横",
            Facing::Portrait => "縦",
            Facing::Auto => "自動 (枚数の少ない方)",
        };
        let picture = match p.picture {
            Shown::None => "なし",
            Shown::Original => "元の画像",
            Shown::Binary => "2 値化後の画像",
        };
        let pdf = format!(
            "紙: {kind}・向き: {facing}\n重ね幅: {} mm・余白: {} mm\n対象: {}\n画像: {picture}\n元の外形: {}・カット線: {}・名札: {}\n番号: {}・印刷枠: {}・十字: {}・目盛り: {}\n材料の補正: {}",
            show(p.overlap),
            show(p.margin),
            if p.all {
                "シート全部"
            } else {
                "選んだ部品"
            },
            yes(p.outline),
            yes(p.cut),
            yes(p.label),
            yes(p.number),
            yes(p.frame),
            yes(p.cross),
            yes(p.ruler),
            material(&p.material),
        );
        (dxf, pdf)
    }
}
