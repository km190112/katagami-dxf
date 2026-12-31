//! 「カット線」のパターン。部品の外形を 1 ファイルにして残し、ほかの作業で実寸のまま置く。

use super::*;
use katagami_core::pattern::{self, SaveError, Shape};

/// 小窓で答えを待っている操作
pub enum Pending {
    Overwrite {
        name: String,
        paths: Vec<(Path, bool)>,
        note: String,
    },
    Delete(PathBuf),
    /// 同じ名前の紙の大きさを上書きする
    Size(katagami_core::store::PaperSize),
    /// 設定画面の登録の上書き。`from` は直していた登録の番号
    Entry {
        from: Option<usize>,
        size: katagami_core::store::PaperSize,
    },
}

/// 見本の絵。100×100 の枠の真ん中に、縦横比を変えずに収める。
fn thumb(s: &Shape) -> String {
    let size = s.w.max(s.h).max(1e-9);
    let k = 92.0 / size;
    let (x, y) = (50.0 - s.w * k / 2.0, 50.0 + s.h * k / 2.0);
    // 小さな絵なので、点が多いときは間引く。そのまま描くと、一覧が出るのに時間がかかる
    let rings: Vec<(Vec<Pt>, bool)> = s
        .paths
        .iter()
        .map(|(path, _)| (path.flatten(size / 300.0), path.closed))
        .collect();
    let total: usize = rings.iter().map(|r| r.0.len()).sum();
    let step = total.div_ceil(THUMB_POINTS).max(1);
    let mut out = String::new();
    let mut count = 0;
    for (points, closed) in &rings {
        // 線が非常に多いときは、残りを省く
        if count >= THUMB_POINTS * 2 {
            break;
        }
        for (i, p) in points.iter().step_by(step).enumerate() {
            let c = if i == 0 { 'M' } else { 'L' };
            out += &format!("{c} {:.1} {:.1} ", x + p.x * k, y - p.y * k);
            count += 1;
        }
        if *closed {
            out += "Z ";
        }
    }
    out
}

/// 見本の絵の点の数の目安
const THUMB_POINTS: usize = 2000;

impl Editor {
    /// カット線の手順に入ったときに、一覧を読み直す。
    pub(super) fn sync_patterns(&mut self) {
        if self.step != Step::Shape {
            self.patterns_listed = false;
        } else if !self.patterns_listed {
            self.read_patterns();
        }
    }

    pub(super) fn read_patterns(&mut self) {
        self.patterns_listed = true;
        self.pattern_gone = self.pattern_missing();
        if self.pattern_gone {
            // 黙って別の場所に切り替えない
            self.patterns = Default::default();
            self.pattern_thumbs.clear();
            self.pattern_sel = None;
            return;
        }
        if self.pattern_dir.as_os_str().is_empty() {
            return;
        }
        self.patterns = pattern::list(&self.pattern_dir);
        self.pattern_thumbs = self
            .patterns
            .entries
            .iter()
            .map(|e| e.result.as_ref().map(thumb).unwrap_or_default())
            .collect();
        self.pattern_sel = self
            .pattern_sel
            .take()
            .filter(|f| self.patterns.entries.iter().any(|e| e.file == *f));
    }

    /// 一覧で選んでいる物の番号
    pub fn pattern_index(&self) -> Option<usize> {
        let f = self.pattern_sel.as_ref()?;
        self.patterns.entries.iter().position(|e| e.file == *f)
    }

    /// フォルダに書けないときの説明
    fn denied(&self) -> String {
        format!(
            "このフォルダには書けません。ソフトを「ドキュメント」など書き込める場所に移してください。({})",
            self.pattern_dir.display()
        )
    }

    pub fn not_found(&self) -> String {
        format!(
            "パターンの保存先が見つかりません。設定の「パターンの保存先」を確かめてください。({})",
            self.pattern_dir.display()
        )
    }

    /// フォルダを開く前に、なければ作る。
    pub fn pattern_folder(&mut self) -> Result<PathBuf, String> {
        if self.pattern_missing() {
            return Err(self.not_found());
        }
        if self.pattern_dir.as_os_str().is_empty()
            || std::fs::create_dir_all(&self.pattern_dir).is_err()
        {
            return Err(self.denied());
        }
        Ok(self.pattern_dir.clone())
    }

    pub(super) fn pattern_command(&mut self, cmd: Cmd, n: i32) -> Result<(), String> {
        match cmd {
            Cmd::PatternAdd => self.add_pattern()?,
            Cmd::PatternOverwrite => {
                if let Some(Pending::Overwrite { name, paths, note }) = self.pending.take() {
                    self.dialog = Dialog::None;
                    self.save_pattern(name, paths, note, true)?;
                }
            }
            Cmd::PatternPick => {
                if let Some(e) = self.patterns.entries.get(n.max(0) as usize) {
                    self.pattern_sel = Some(e.file.clone());
                }
            }
            // n が負なら、選んでいる物
            Cmd::PatternPlace => {
                let i = usize::try_from(n).ok().or_else(|| self.pattern_index());
                self.place_pattern(i.ok_or("一覧のパターンを選んでください。")?)?;
            }
            Cmd::PatternRemove => {
                let i = self
                    .pattern_index()
                    .ok_or("消すパターンを一覧で選んでください。")?;
                self.pending = Some(Pending::Delete(self.patterns.entries[i].file.clone()));
                self.dialog = Dialog::PatternDelete;
            }
            Cmd::PatternRemoveYes => {
                if let Some(Pending::Delete(file)) = self.pending.take() {
                    self.dialog = Dialog::None;
                    (self.trash)(&file)?;
                    self.read_patterns();
                    self.say("パターンをごみ箱へ移しました。");
                }
            }
            Cmd::PatternReload => {
                self.read_patterns();
                self.say(format!(
                    "パターンは {} 件です。",
                    self.patterns.entries.len()
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// 選んだ部品の、広げる前の外形とカット線にしている穴。mm、上が y の正の向き。
    /// 2 つ目は、入れなかった線の説明。
    fn outline(&self) -> Result<(Vec<(Path, bool)>, String), String> {
        let p = self.part().ok_or("登録する部品を選んでください。")?;
        if !self.doc.decided(p) {
            return Err(
                "縮尺が決まっていないので登録できません。先に「切り抜き・配置」で寸法を決めてください。".into(),
            );
        }
        // ハーフカットとペンは形ではないので、入れない
        let (used, drawn): (Vec<_>, Vec<_>) =
            (p.lines.iter().filter(|l| l.on)).partition(|l| l.kind.work() == Work::Cut);
        if used.is_empty() {
            return Err("外形がありません。線をカット線にしてから登録してください。".into());
        }
        let m = self.doc.to_sheet(p).then(&Affine::scale(1.0, -1.0));
        let paths: Vec<(Path, bool)> = used
            .iter()
            .filter(|l| l.path.closed)
            .map(|l| (l.path.transform(&m, 0.005), l.kind == LineKind::Hole))
            .collect();
        if paths.is_empty() {
            return Err("閉じていない線だけなので登録できません。".into());
        }
        if paths.iter().all(|p| p.1) {
            return Err("外形がありません。外形の線をカット線にしてから登録してください。".into());
        }
        let open = used.len() - paths.len();
        let mut note = String::new();
        if open > 0 {
            note += &format!("閉じていない線 {open} 本は入れていません。");
        }
        if !drawn.is_empty() {
            note += &format!(
                "ハーフカットとペンの線 {} 本は入れていません。",
                drawn.len()
            );
        }
        Ok((paths, note))
    }

    fn add_pattern(&mut self) -> Result<(), String> {
        let (paths, note) = self.outline()?;
        let typed = self.form(Field::PatternName);
        let name = match typed.trim() {
            "" => self.part().map(|p| p.name.clone()).unwrap_or_default(),
            t => t.to_string(),
        };
        self.save_pattern(name, paths, note, false)
    }

    fn save_pattern(
        &mut self,
        name: String,
        paths: Vec<(Path, bool)>,
        note: String,
        overwrite: bool,
    ) -> Result<(), String> {
        if self.pattern_missing() {
            return Err(self.not_found());
        }
        if self.pattern_dir.as_os_str().is_empty() {
            return Err(self.denied());
        }
        match pattern::save(&self.pattern_dir, &name, &paths, overwrite) {
            Ok(file) => {
                let saved = stem(&file.file_name().unwrap_or_default().to_string_lossy());
                self.pattern_sel = Some(file);
                self.read_patterns();
                self.say(format!("「{saved}」をパターンに登録しました。{note}"));
            }
            Err(SaveError::Exists(_)) => {
                self.pending = Some(Pending::Overwrite { name, paths, note });
                self.dialog = Dialog::PatternOverwrite;
            }
            Err(SaveError::Denied(_)) => return Err(self.denied()),
            Err(SaveError::Other(e)) => return Err(e),
        }
        Ok(())
    }

    /// 実寸の新しい部品にする。
    fn place_pattern(&mut self, i: usize) -> Result<(), String> {
        let entry = self
            .patterns
            .entries
            .get(i)
            .ok_or("一覧のパターンを選んでください。")?;
        let (name, shape): (String, Shape) = (entry.name.clone(), entry.result.clone()?);
        self.pattern_sel = Some(entry.file.clone());
        let down = Affine::scale(1.0, -1.0);
        let holes: Vec<bool> = shape.paths.iter().map(|p| p.1).collect();
        let paths: Vec<(Path, bool)> = shape
            .paths
            .iter()
            .map(|p| (p.0.transform(&down, 0.001), true))
            .collect();
        let id = self.edit(|d| {
            let id = d
                .add_lines(&name, paths, false)
                .ok_or("使える線がありません。")?;
            let part = d.part_mut(id).ok_or("部品がありません。")?;
            // 穴は、登録したときのままカット線にする
            for (l, hole) in Arc::make_mut(&mut part.lines).iter_mut().zip(holes) {
                l.kind = if hole {
                    LineKind::Hole
                } else {
                    LineKind::Outer
                };
                l.on = true;
            }
            Ok(id)
        });
        if let Some(id) = id {
            self.pick(Tool::Select);
            self.select(id, false);
            self.say(format!("パターン「{name}」を実寸で置きました。"));
        }
        Ok(())
    }
}
