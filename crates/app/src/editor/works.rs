//! カット・ハーフカット・ペンの使い分け。線の道具、設定の「線の分け方」、取り込む DXF の振り分け。

use super::*;
use katagami_core::dxf::Drawing;
use katagami_core::rule::{self, By, Placed, Row, Rule, Work};

/// 取り込みを待っている DXF と、その線の振り分け。
pub struct Sorting {
    pub name: String,
    pub drawing: Drawing,
    pub by: By,
    pub rows: Vec<Row>,
    /// 割り当てを設定に覚えるか
    pub learn: bool,
}

impl Editor {
    /// いま書く線の道具。
    pub fn work(&self) -> Work {
        if self.step == Step::Pen {
            Work::Pen
        } else {
            self.knife
        }
    }

    /// 線を書いたり直したりする画面か。
    pub fn lines_step(&self) -> bool {
        matches!(self.step, Step::Shape | Step::Pen)
    }

    /// 今の画面で直せる線か。ペン線の画面ではペンだけ、カット線の画面ではそれ以外。
    pub fn touches(&self, kind: LineKind) -> bool {
        match self.step {
            Step::Pen => kind == LineKind::Pen,
            Step::Shape => kind != LineKind::Pen,
            _ => true,
        }
    }

    /// 今の画面では直せない文字か。ペンの文字はペン線の画面、切る文字はカット線の画面で直す。
    pub(super) fn other_text(&self, p: &Part) -> bool {
        self.lines_step()
            && !p.is_print_text()
            && p.text.is_some()
            && !p.lines.iter().any(|l| self.touches(l.kind))
    }

    /// 選んでいる線のうち、今の画面で直せない物を外す。
    pub(super) fn keep_touched(&mut self) {
        let Some(p) = self.part() else { return };
        let keep: Vec<Id> = p
            .lines
            .iter()
            .filter(|l| self.touches(l.kind))
            .map(|l| l.id)
            .collect();
        self.lines.retain(|l| keep.contains(l));
    }

    /// 設定の「線の分け方」を変える。使えない値なら変えずに理由を返す。
    fn change_rule(&mut self, f: impl FnOnce(&mut Rule)) -> Result<(), String> {
        let mut new = self.set.rule.clone();
        f(&mut new);
        new.check()?;
        if new != self.set.rule {
            self.settings(|s| s.rule = new);
        }
        Ok(())
    }

    pub(super) fn set_rule_name(&mut self, n: usize, name: &str) -> Result<(), String> {
        self.change_rule(|r| r.layers[n.min(7)] = name.trim().into())
    }

    /// 色の選択欄に出す色番号。表に 10 以上の色があれば、後ろに足す。
    pub fn color_choices(&self) -> Vec<i32> {
        let mut list: Vec<i32> = (1..=9).collect();
        for c in self.set.rule.colors {
            if !list.contains(&c) {
                list.push(c);
            }
        }
        list
    }

    pub(super) fn work_command(&mut self, cmd: Cmd, n: usize) -> Result<(), String> {
        let work = Work::ALL[n.min(2)];
        match cmd {
            Cmd::Knife => self.knife = if n == 1 { Work::Half } else { Work::Cut },
            Cmd::LineWork => {
                let (id, lines) = (self.part_id()?, self.lines.clone());
                if lines.is_empty() {
                    return Err("先に「線を選ぶ」で線を選んでください。".into());
                }
                let done = self.edit(|d| {
                    d.set_work(id, &lines, work);
                    Ok(())
                });
                if done.is_some() {
                    self.keep_touched();
                    self.say(match (work, self.step) {
                        (Work::Pen, Step::Shape) => {
                            "ペン線にしました。直すときは「ペン線」の画面で選びます。".into()
                        }
                        (Work::Cut | Work::Half, Step::Pen) => format!(
                            "{}の線にしました。直すときは「カット線」の画面で選びます。",
                            work.label()
                        ),
                        _ => format!("{}の線にしました。", work.label()),
                    });
                }
            }
            Cmd::Inset => {
                let id = self.part_id()?;
                if !self.doc.part(id).is_some_and(|p| self.doc.decided(p)) {
                    return Err("先に縮尺を「切り抜き・配置」で決めてください。".into());
                }
                let by = self.size_of(Field::InsetBy, "内側への幅")?;
                let work = self.work();
                if let Some(new) = self.edit(|d| d.inset(id, by, work)) {
                    self.edit_drawn(new);
                    self.say("外形の内側に線を引きました。");
                }
            }
            Cmd::OutWork => self.settings(|s| s.works[n.min(2)] ^= true),
            Cmd::RuleBy | Cmd::RuleAnswer => {
                let by = By::ALL[n.min(2)];
                self.change_rule(|r| r.by = by)?;
                if cmd == Cmd::RuleAnswer {
                    self.say(match by {
                        By::Layer => "レイヤー名で分ける設定にしました。",
                        By::Color => "色で分ける設定にしました。",
                        By::Files => "別ファイルに分ける設定にしました。",
                    });
                }
            }
            Cmd::RuleColorCut | Cmd::RuleColorHalf | Cmd::RuleColorPen => {
                let row = match cmd {
                    Cmd::RuleColorCut => 0,
                    Cmd::RuleColorHalf => 1,
                    _ => 2,
                };
                let color = *self.color_choices().get(n).ok_or("色を選んでください。")?;
                self.change_rule(|r| {
                    // 同じ色は 2 つ使えないので、使っていた行と入れ替える
                    if let Some(i) = r.colors.iter().position(|c| *c == color) {
                        r.colors[i] = r.colors[row];
                    }
                    r.colors[row] = color;
                })?;
            }
            Cmd::RuleKeep => self.change_rule(|r| r.keep = !r.keep)?,
            Cmd::RuleMarks => self.change_rule(|r| r.pen_marks = !r.pen_marks)?,
            Cmd::RuleReset => {
                self.settings(|s| s.rule = Rule::default());
                self.say("線の分け方を、初めの設定に戻しました。");
            }
            Cmd::SortBy => {
                if let Some(s) = &mut self.sorting {
                    s.by = By::ALL[n.min(2)];
                    s.rows = rule::rows(&s.drawing.found, s.by, &self.set.rule, &stem(&s.name));
                }
            }
            // 番号は、行 × 4 + 道具 (3 は使わない)
            Cmd::SortRow => {
                if let Some(r) = self.sorting.as_mut().and_then(|s| s.rows.get_mut(n / 4)) {
                    r.work = Work::ALL.get(n % 4).copied();
                }
            }
            Cmd::SortLearn => {
                if let Some(s) = &mut self.sorting {
                    s.learn = !s.learn;
                }
            }
            Cmd::SortDo => {
                let Some(s) = self.sorting.take() else {
                    return Ok(());
                };
                let new = s
                    .learn
                    .then(|| rule::learn(s.by, &s.rows, &self.set.rule))
                    .transpose();
                match new {
                    Err(e) => {
                        self.sorting = Some(s);
                        return Err(format!("設定に覚えられません。{e}"));
                    }
                    Ok(new) => {
                        self.dialog = Dialog::None;
                        self.place_dxf(s)?;
                        if let Some(r) = new {
                            self.settings(|s| s.rule = r);
                            self.message += "割り当てを設定に覚えました。";
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 読んだ DXF を、尋ねるか、そのまま置く。
    pub(super) fn sort_dxf(&mut self, name: &str, drawing: Drawing) -> Result<(), String> {
        let rule = &self.set.rule;
        let (by, ask) = rule::judge(&drawing.found, rule);
        let s = Sorting {
            rows: rule::rows(&drawing.found, by, rule, &stem(name)),
            name: name.into(),
            drawing,
            by,
            learn: false,
        };
        if ask && !s.drawing.found.is_empty() {
            self.sorting = Some(s);
            self.dialog = Dialog::DxfSort;
            return Ok(());
        }
        self.place_dxf(s)
    }

    fn place_dxf(&mut self, s: Sorting) -> Result<(), String> {
        let Sorting {
            name,
            drawing,
            by,
            rows,
            ..
        } = s;
        let skipped = drawing.skipped;
        let list = rule::sort(drawing.found, by, &rows, &self.set.rule);
        // 道具ごとのファイルは座標がそろっているので、続けて取り込むと重なるように、そのままの場所に置く
        let same = by == By::Files;
        let bounds = list.iter().filter_map(|l| l.path.bounds());
        let whole = bounds.reduce(Rect::union);
        let sheet = Rect::new(pt(0.0, 0.0), pt(self.doc.sheet.0, self.doc.sheet.1));
        let same = same && whole.is_some_and(|b| sheet.grow(1e-6).contains_rect(&b));
        let up = Affine {
            d: -1.0,
            f: if same { self.doc.sheet.1 } else { 0.0 },
            ..Affine::IDENTITY
        };
        let list: Vec<Placed> = list
            .into_iter()
            .map(|l| Placed {
                path: l.path.transform(&up, 0.005),
                ..l
            })
            .collect();
        let count = |k: LineKind| list.iter().filter(|l| l.kind == k).count();
        let (all, half, pen) = (list.len(), count(LineKind::Half), count(LineKind::Pen));
        let id = self.edit(|d| {
            d.add_drawn(&stem(&name), list, same)
                .ok_or("使える線がありません。".into())
        });
        let Some(id) = id else {
            return Err(std::mem::take(&mut self.message));
        };
        self.select(id, false);
        let mut text = format!("「{name}」から線を {all} 本取り込みました。");
        if !skipped.is_empty() {
            let list: Vec<String> = skipped.iter().map(|(k, n)| format!("{k} {n} 個")).collect();
            text += &format!("読めなかった図形: {}。", list.join("、"));
        }
        if half + pen > 0 {
            text += &format!("ハーフカット {half} 本、ペン {pen} 本です。");
        }
        if half + pen < all {
            text += "カットは、いちばん外の線だけをカット線にしました。";
        }
        if by == By::Files && !same {
            text += "シートに入らない位置なので、空いている所に置きました。ほかの道具のファイルとは重なりません。";
        }
        self.message = text;
        self.alert = !skipped.is_empty() || by == By::Files && !same;
        self.after_import();
        Ok(())
    }
}
