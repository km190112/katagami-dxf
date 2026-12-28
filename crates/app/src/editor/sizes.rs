//! 分けて切るときの紙の大きさ。登録と、紙に合わせた最適な分け方。

use super::*;
use katagami_core::print::Paper;
use katagami_core::store::{MAX_SIZE_NAME, MAX_SIZES, PaperSize, RollWidth, SIZE_SIDE};

pub const AUTO: &str = "自動";
pub const RANGE: &str = "カット範囲";
pub const FREE: &str = "自由な大きさ";
/// 初めから使える紙。横に置いた大きさ
const FIXED_SIZES: [(&str, f64, f64); 3] = [
    ("A4", 297.0, 210.0),
    ("A3", 420.0, 297.0),
    ("A2", 594.0, 420.0),
];

/// 向きを問わず、同じ大きさか
fn same(a: (f64, f64), b: (f64, f64)) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() < 1e-6;
    (near(a.0, b.0) && near(a.1, b.1)) || (near(a.0, b.1) && near(a.1, b.0))
}

impl Editor {
    /// 名前の付いた紙。初めからある物と、登録した物。
    fn named_sizes(&self) -> Vec<(String, f64, f64)> {
        let fixed = FIXED_SIZES.iter().map(|p| (p.0.to_string(), p.1, p.2));
        let own = self.set.sizes.iter().map(|s| (s.name.clone(), s.w, s.h));
        fixed.chain(own).collect()
    }

    /// 紙の選択欄に並べる物
    pub fn paper_choices(&self) -> Vec<String> {
        let mut list = vec![AUTO.to_string(), RANGE.to_string()];
        list.extend(self.named_sizes().into_iter().map(|p| p.0));
        list.push(FREE.to_string());
        list
    }

    /// 「自動」で使う紙と、チェックの有無
    pub fn auto_papers(&self) -> Vec<(String, bool)> {
        self.named_sizes()
            .into_iter()
            .map(|p| {
                let on = !self.set.auto_skip.contains(&p.0);
                (p.0, on)
            })
            .collect()
    }

    /// いま画面に出している紙の大きさ
    pub fn split_paper(&self) -> (f64, f64) {
        self.part()
            .and_then(|p| p.split.as_ref())
            .map_or(self.set.paper, |s| s.paper)
    }

    /// 選んでいる紙の名前
    pub fn paper_choice(&self) -> String {
        let chosen = &self.set.paper_choice;
        if self.paper_choices().contains(chosen) {
            return chosen.clone();
        }
        let paper = self.split_paper();
        if same(paper, self.set.range) {
            return RANGE.into();
        }
        self.named_sizes()
            .into_iter()
            .find(|p| same(paper, (p.1, p.2)))
            .map_or_else(|| FREE.into(), |p| p.0)
    }

    pub(super) fn size_command(&mut self, cmd: Cmd, n: usize) -> Result<(), String> {
        match cmd {
            Cmd::PaperChoice => self.choose_paper(n),
            Cmd::SizeAuto => {
                if let Some((name, on)) = self.auto_papers().into_iter().nth(n) {
                    self.settings(|s| {
                        s.auto_skip.retain(|x| *x != name);
                        if on {
                            s.auto_skip.push(name);
                        }
                    });
                }
            }
            Cmd::SizeAdd => self.add_size()?,
            Cmd::SizeOverwrite => match self.pending.take() {
                Some(Pending::Size(size)) => {
                    self.dialog = Dialog::None;
                    self.put_size(size);
                }
                Some(Pending::Roll(roll)) => {
                    self.dialog = Dialog::None;
                    self.put_roll(roll);
                }
                _ => {}
            },
            Cmd::SizeRemove => {
                let name = self.paper_choice();
                if !self.set.sizes.iter().any(|s| s.name == name) {
                    return Err("消せるのは、登録した大きさだけです。".into());
                }
                self.settings(|s| {
                    s.sizes.retain(|x| x.name != name);
                    s.auto_skip.retain(|x| *x != name);
                    s.paper_choice.clear();
                });
                self.say(format!("大きさ「{name}」の登録を消しました。"));
            }
            _ => self.best_split()?,
        }
        Ok(())
    }

    fn choose_paper(&mut self, n: usize) {
        let Some(name) = self.paper_choices().into_iter().nth(n) else {
            return;
        };
        let paper = match name.as_str() {
            RANGE => Some(self.set.range),
            _ => self
                .named_sizes()
                .into_iter()
                .find(|p| p.0 == name)
                .map(|p| (p.1, p.2)),
        };
        self.settings(|s| {
            s.paper_choice = name;
            if let Some(p) = paper {
                s.paper = p;
            }
        });
        if let Some(paper) = paper
            && self.part().is_some_and(|p| p.split.is_some())
        {
            self.split_edit(|s| {
                s.paper = paper;
                Ok(())
            });
        }
    }

    fn add_size(&mut self) -> Result<(), String> {
        let (w, h) = self.split_paper();
        if !SIZE_SIDE.contains(&w) || !SIZE_SIDE.contains(&h) {
            return Err("登録できる紙の大きさは、20〜5000 mm です。".into());
        }
        let typed = self.form(Field::SizeName);
        let name = match typed.trim() {
            "" => format!("{} × {} mm", input::show(w), input::show(h)),
            t => t.to_string(),
        };
        if name.chars().count() > MAX_SIZE_NAME {
            return Err(format!("名前は {MAX_SIZE_NAME} 文字までにしてください。"));
        }
        let fixed = FIXED_SIZES.iter().map(|p| p.0);
        if fixed.chain([AUTO, RANGE, FREE]).any(|x| x == name) {
            return Err(format!("「{name}」は、登録の名前に使えません。"));
        }
        let size = PaperSize { name, w, h };
        if self.set.sizes.iter().any(|s| s.name == size.name) {
            self.pending = Some(Pending::Size(size));
            self.dialog = Dialog::SizeOverwrite;
        } else if self.set.sizes.len() >= MAX_SIZES {
            return Err(format!(
                "登録できるのは {MAX_SIZES} 件までです。使わない物を消してください。"
            ));
        } else {
            self.put_size(size);
        }
        Ok(())
    }

    fn put_size(&mut self, size: PaperSize) {
        let name = size.name.clone();
        self.settings(|s| {
            s.paper = (size.w, size.h);
            s.paper_choice = size.name.clone();
            match s.sizes.iter_mut().find(|x| x.name == size.name) {
                Some(x) => *x = size,
                None => s.sizes.push(size),
            }
        });
        self.say(format!("大きさ「{name}」を登録しました。"));
    }

    /// PDF の今のロールの幅を、名前を付けて登録する。
    pub(super) fn add_roll(&mut self) -> Result<(), String> {
        let Paper::Roll(w) = self.doc.print.kind else {
            return Err("紙の種類を「ロール紙」にしてください。".into());
        };
        let typed = self.form(Field::RollName);
        let name = match typed.trim() {
            "" => format!("{} mm", input::show(w)),
            t => t.to_string(),
        };
        if name.chars().count() > MAX_SIZE_NAME {
            return Err(format!("名前は {MAX_SIZE_NAME} 文字までにしてください。"));
        }
        let roll = RollWidth { name, w };
        if self.set.rolls.iter().any(|r| r.name == roll.name) {
            self.pending = Some(Pending::Roll(roll));
            self.dialog = Dialog::SizeOverwrite;
        } else if self.set.rolls.len() >= MAX_SIZES {
            return Err(format!(
                "登録できるのは {MAX_SIZES} 件までです。使わない物を消してください。"
            ));
        } else {
            self.put_roll(roll);
        }
        Ok(())
    }

    fn put_roll(&mut self, roll: RollWidth) {
        let name = roll.name.clone();
        self.settings(|s| {
            s.roll_choice = roll.name.clone();
            match s.rolls.iter_mut().find(|x| x.name == roll.name) {
                Some(x) => *x = roll,
                None => s.rolls.push(roll),
            }
        });
        self.say(format!("ロールの幅「{name}」を登録しました。"));
    }

    pub(super) fn remove_roll(&mut self) -> Result<(), String> {
        let i = self
            .roll_entry()
            .ok_or("消せるのは、登録した幅だけです。")?;
        let name = self.set.rolls[i].name.clone();
        self.settings(|s| {
            s.rolls.remove(i);
            s.roll_choice.clear();
        });
        self.say(format!("ロールの幅「{name}」の登録を消しました。"));
        Ok(())
    }

    /// 紙の名前と向き。結果の文に使う。
    fn paper_words(&self, paper: (f64, f64)) -> String {
        let name = if same(paper, self.set.range) {
            Some(RANGE.to_string())
        } else {
            self.named_sizes()
                .into_iter()
                .find(|p| same(paper, (p.1, p.2)))
                .map(|p| p.0)
        };
        let side = if paper.0 >= paper.1 { "横" } else { "縦" };
        match name {
            Some(n) => format!("{n} {side}"),
            None => format!("{} × {} mm", input::show(paper.0), input::show(paper.1)),
        }
    }

    /// 紙の縦横と、「自動」なら大きさも比べて、片がいちばん少ない分け方にする。
    fn best_split(&mut self) -> Result<(), String> {
        let id = self.part_id()?;
        let p = self.doc.part(id).ok_or("部品がありません。")?;
        if !self.doc.decided(p) {
            return Err("先に縮尺を「切り抜き・配置」で決めてください。".into());
        }
        let lines = output::final_lines(&self.doc, p);
        let region = cut::Region::new(lines.iter().map(|(l, p)| (p, *l == dxf::Layer::Hole)));
        if region.bounds().is_none() {
            return Err("カット線がありません。先に外形を認識してください。".into());
        }
        let papers: Vec<(f64, f64)> = match self.paper_choice().as_str() {
            AUTO => {
                let sizes = self.named_sizes();
                let checked = sizes
                    .into_iter()
                    .filter(|p| !self.set.auto_skip.contains(&p.0));
                checked.map(|p| (p.1, p.2)).collect()
            }
            RANGE => vec![self.set.range],
            _ => vec![self.split_paper()],
        };
        if papers.is_empty() {
            return Err("「自動」で使う紙に、チェックを付けてください。".into());
        }
        let s = &self.set;
        let m = s.material();
        let best = cut::best(&region, &papers, s.range, (m.x, m.y), s.overlap)?;
        let split = (best.count > 1).then(|| {
            let marks = p
                .split
                .as_ref()
                .map_or((s.mark_len, s.mark_count, s.mark_inset), |o| {
                    (o.mark_len, o.mark_count, o.mark_inset)
                });
            Split {
                x: best.x,
                y: best.y,
                paper: best.paper,
                mark_len: marks.0,
                mark_count: marks.1,
                mark_inset: marks.2,
            }
        });
        if let Some(new) = &split {
            let b = region.bounds().ok_or("分ける形がありません。")?;
            cut::validate(new, (b.w(), b.h()))?;
        }
        let words = self.paper_words(best.paper);
        self.edit(|d| {
            d.part_mut(id).ok_or("部品がありません。")?.split = split;
            Ok(())
        });
        self.say(if best.count == 1 {
            format!("1 枚に収まるので、分ける必要はありません ({words})。")
        } else if best.crossing == 0 {
            format!("{words}で {} 枚。穴や細い所を横切りません。", best.count)
        } else {
            format!(
                "{words}で {} 枚。穴か細い所を横切ります。分ける線は、ドラッグで動かせます。",
                best.count
            )
        });
        Ok(())
    }
}
