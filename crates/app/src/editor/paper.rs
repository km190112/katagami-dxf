//! 「点検・出力」の PDF 側。紙の並べ直し、紙の操作、点検、保存。
//!
//! 紙の位置は、材料の補正を掛けた後の座標で持つ。画面に描くときは倍率で割る。

use super::*;
use katagami_core::cut::Region;
use katagami_core::doc::Line;
use katagami_core::output::{Issue, Level};
use katagami_core::print::{self, Paper, Print, Sheet, Shown};
use katagami_core::raster::Picture;
use katagami_core::store::Material;
use katagami_core::store::RollWidth;

const A4: (f64, f64) = (210.0, 297.0);
const A3: (f64, f64) = (297.0, 420.0);
/// 紙が吸い付く距離 (画面の画素)
const SNAP: f64 = 6.0;
const HAND: &str =
    "紙を手で動かしています。設定を変えたので、必要なら「最適な並びにする」を押してください。";

/// 紙に刷る中身。変わったときだけ作り直す。
pub(super) struct Contents {
    key: String,
    region: Arc<Region>,
    /// key は Arc の番地で中身を見分ける。写しを持っておくと参照が 2 つ以上になり、
    /// 番地は使い回されず、書き換えも別の番地になる
    _held: Vec<Held>,
}

type Held = (Arc<Vec<Line>>, Option<Arc<Picture>>);

/// 自動で並べた結果。同じ条件なら、計算し直さない。
pub(super) struct Arranged {
    key: String,
    result: Result<Vec<Sheet>, String>,
}

/// 画面に出す、点検の結果。
pub struct PrintView {
    content: Arc<Region>,
    sheets: Vec<Sheet>,
    margin: f64,
    /// 重なりの注意は、紙の種類と重ね幅でも変わる
    kind: Paper,
    overlap: f64,
    /// 刷り漏れの多角形 (作業シートの座標)
    pub missing: Vec<Vec<Pt>>,
    pub issues: Vec<Issue>,
}

impl PrintView {
    pub fn blocked(&self) -> bool {
        self.issues.iter().any(|i| i.level == Level::Stop)
    }
}

/// 紙の種類の欄で、初めから並ぶ物。この後ろに、登録したロールと大きさが続く
const KINDS: [&str; 5] = ["ロール紙", "自動（A4 と A3）", "A4", "A3", "自由な大きさ"];

/// 登録したロールの、一覧に出す名前
fn roll_words(r: &RollWidth) -> String {
    let width = format!("{} mm", input::show(r.w));
    if r.name == width {
        format!("ロール: {width}")
    } else {
        format!("ロール: {}（{width}）", r.name)
    }
}

/// 紙の大きさの呼び名。ロール紙は、幅 × 長さで出す。
pub fn paper_name(p: (f64, f64), kind: Paper) -> String {
    let side = if p.0 > p.1 { "横" } else { "縦" };
    let same =
        |a: (f64, f64)| (p.0.min(p.1) - a.0).abs() < 0.01 && (p.0.max(p.1) - a.1).abs() < 0.01;
    if same(A4) {
        format!("A4 {side}")
    } else if same(A3) {
        format!("A3 {side}")
    } else if let Paper::Roll(w) = kind
        && (p.0 == w || p.1 == w)
    {
        let long = if p.0 == w { p.1 } else { p.0 };
        format!("ロール {} × {} mm", input::show(w), input::show(long))
    } else {
        format!("{} × {} mm", input::show(p.0), input::show(p.1))
    }
}

impl Editor {
    /// PDF の画面を見ているか。
    pub fn printing(&self) -> bool {
        self.step == Step::Output && self.out == Out::Pdf
    }
    /// PDF に使う材料の補正。初期値は補正なし。
    pub fn print_material(&self) -> Material {
        let name = &self.doc.print.material;
        self.set
            .materials
            .iter()
            .find(|m| &m.name == name)
            .cloned()
            .unwrap_or_else(Material::plain)
    }
    /// 実際に刷る設定。部品を選んでいなければ、シート全部にする。
    fn options_to_print(&self) -> Print {
        let mut o = self.doc.print.clone();
        o.all |= self.parts.is_empty();
        o
    }
    fn printed_parts(&self) -> Vec<&Part> {
        print::chosen(&self.doc, &self.parts, &self.options_to_print())
    }
    /// PDF の紙の種類の欄に並べる物。
    pub fn print_kinds(&self) -> Vec<String> {
        let rolls = self.set.rolls.iter().map(roll_words);
        let sizes = self.set.sizes.iter().map(|s| s.name.clone());
        KINDS
            .into_iter()
            .map(String::from)
            .chain(rolls)
            .chain(sizes)
            .collect()
    }
    /// 今の幅の登録。同じ幅が複数あれば、選んだ名前の物。
    pub fn roll_entry(&self) -> Option<usize> {
        let Paper::Roll(w) = self.doc.print.kind else {
            return None;
        };
        let list = &self.set.rolls;
        list.iter()
            .position(|r| r.w == w && r.name == self.set.roll_choice)
            .or_else(|| list.iter().position(|r| r.w == w))
    }
    /// 紙の種類の欄で、今の設定に当たる行。
    pub fn print_kind_index(&self) -> usize {
        match self.doc.print.kind {
            Paper::Roll(_) => self.roll_entry().map_or(0, |i| KINDS.len() + i),
            Paper::Auto => 1,
            Paper::A4 => 2,
            Paper::A3 => 3,
            Paper::Custom(w, h) => {
                let named = self.set.sizes.iter().position(|s| (s.w, s.h) == (w, h));
                named.map_or(4, |i| KINDS.len() + self.set.rolls.len() + i)
            }
        }
    }
    /// 紙の枠を、作業シートの座標にする。
    pub fn paper_rect(&self, r: Rect) -> Rect {
        let m = self.print_material();
        Rect::new(
            pt(r.min.x / m.x, r.min.y / m.y),
            pt(r.max.x / m.x, r.max.y / m.y),
        )
    }

    /// 刷る中身の範囲 (補正を掛けた後)。
    fn contents(&mut self) -> (String, Arc<Region>) {
        let o = self.options_to_print();
        let m = self.print_material();
        let mut key = format!(
            "{:?}{}{}{}{},{},{},{}",
            o.picture, o.outline, o.cut, o.label, m.x, m.y, self.doc.sheet.0, self.doc.sheet.1
        );
        for p in self.printed_parts() {
            key += &format!(
                "|{:?}{:p}{:?}{:?}{:?}{:?}{}{}{}{:?}{:?}{:p}{}{}",
                p.id,
                Arc::as_ptr(&p.lines),
                p.finish,
                self.doc.scale_of(p),
                p.pivot,
                p.pos,
                p.rot,
                p.flip_x,
                p.flip_y,
                p.label,
                p.crop,
                self.doc.picture(p).map_or(std::ptr::null(), Arc::as_ptr),
                self.doc.decided(p),
                p.name,
            );
        }
        if let Some(c) = &self.contents
            && c.key == key
        {
            return (key, c.region.clone());
        }
        let ids: Vec<Id> = self.printed_parts().iter().map(|p| p.id).collect();
        let region = Arc::new(print::corrected(&print::content(&self.doc, &ids, &o), &m));
        self.contents = Some(Contents {
            key: key.clone(),
            region: region.clone(),
            _held: self
                .printed_parts()
                .iter()
                .map(|p| (p.lines.clone(), self.doc.picture(p).cloned()))
                .collect(),
        });
        (key, region)
    }

    /// 紙を手で動かしていなければ、中身と条件に合う並びにする。元に戻す履歴は増やさない。
    pub fn sync_print(&mut self) {
        if !self.printing() || self.doc.print.moved || self.dragging() {
            return;
        }
        let (content_key, region) = self.contents();
        let o = &self.doc.print;
        let key = format!(
            "{:?}{},{},{}|{content_key}",
            o.kind, o.overlap, o.margin, o.ruler
        );
        if self.arranged.as_ref().is_none_or(|a| a.key != key) {
            let result = print::arrange(&region, o);
            self.arranged = Some(Arranged { key, result });
        }
        let sheets = match self.arranged.as_ref().map(|a| &a.result) {
            Some(Ok(s)) => s.clone(),
            _ => vec![],
        };
        if self.doc.print.sheets != sheets {
            self.doc.print.sheets = sheets;
        }
    }

    /// 刷り漏れと点検。
    pub fn print_view(&mut self) -> Arc<PrintView> {
        self.sync_print();
        let (_, content) = self.contents();
        let o = &self.doc.print;
        if let Some(v) = &self.print_view
            && Arc::ptr_eq(&v.content, &content)
            && v.sheets == o.sheets
            && v.margin == o.margin
            && v.kind == o.kind
            && v.overlap == o.overlap
        {
            return v.clone();
        }
        let v = Arc::new(self.inspect_print(content));
        self.print_view = Some(v.clone());
        v
    }

    fn inspect_print(&self, content: Arc<Region>) -> PrintView {
        let o = &self.doc.print;
        let m = self.print_material();
        let back = |p: Pt| pt(p.x / m.x, p.y / m.y);
        let mut issues = Vec::new();
        let mut add = |level, text: String, at| issues.push(Issue { level, text, at });
        for p in self.printed_parts() {
            if !self.doc.decided(p) {
                add(
                    Level::Stop,
                    format!(
                        "「{}」の縮尺が決まっていません。「切り抜き・配置」で決めてください。",
                        p.name
                    ),
                    self.doc.bounds(p).map(|b| b.center()),
                );
            }
        }
        if !o.cut && !o.outline {
            // 線を刷らない設定では、線だけの部品が黙って抜ける
            let parts = self.printed_parts();
            let bare = parts.iter().filter(|p| self.doc.picture(p).is_none());
            let n = bare.count();
            if n > 0 && n < parts.len() {
                add(
                    Level::Warn,
                    format!(
                        "画像のない部品 {n} 個は、線を刷らないので紙に出ません。「画像とカット線」にすると出ます。"
                    ),
                    None,
                );
            }
        }
        if !o.material.is_empty() && m.name != o.material {
            add(
                Level::Warn,
                format!(
                    "材料の補正「{}」がこのパソコンにないので、補正なしで刷ります。「材料の補正」で作るか、選び直してください。",
                    o.material
                ),
                None,
            );
        }
        let mut missing = Vec::new();
        if content.is_empty() {
            add(
                Level::Stop,
                "刷る物がありません。「刷る物」の選び方を変えるか、カット線を作ってください。"
                    .into(),
                None,
            );
        } else if o.sheets.is_empty() {
            let why = match self.arranged.as_ref().map(|a| &a.result) {
                Some(Err(e)) if !o.moved => e.clone(),
                _ => "紙がありません。「紙を足す」か「最適な並びにする」を押してください。".into(),
            };
            add(Level::Stop, why, None);
        } else {
            let gap = print::missing(&content, o);
            missing = gap
                .polygons()
                .into_iter()
                .map(|r| r.into_iter().map(back).collect::<Vec<_>>())
                .collect();
            if let Some(b) = missing.first().and_then(|r| Rect::of(r.iter().copied())) {
                add(
                    Level::Warn,
                    "紙に入らない所があります（刷り漏れ）。赤い所に紙を動かすか、足してください。"
                        .into(),
                    Some(b.center()),
                );
            }
            // 紙が重ね置きだと何万組にもなって、一覧が固まる
            for n in print::narrow(o).into_iter().take(50) {
                add(
                    Level::Warn,
                    format!(
                        "紙 {} と {} の重なりが {} mm です。5 mm 以上にすると貼り合わせやすくなります。",
                        n.a + 1,
                        n.b + 1,
                        input::show((n.width.max(0.0) * 10.0).round() / 10.0)
                    ),
                    Some(back(n.area.center())),
                );
            }
        }
        PrintView {
            sheets: o.sheets.clone(),
            margin: o.margin,
            kind: o.kind,
            overlap: o.overlap,
            content,
            missing,
            issues,
        }
    }

    /// 「A4 縦 6 枚」のような内訳。
    pub fn print_summary(&self) -> String {
        let mut list: Vec<(String, usize)> = Vec::new();
        for s in &self.doc.print.sheets {
            let name = paper_name(s.paper, self.doc.print.kind);
            match list.iter_mut().find(|x| x.0 == name) {
                Some(x) => x.1 += 1,
                None => list.push((name, 1)),
            }
        }
        if list.is_empty() {
            return "紙はありません".into();
        }
        list.iter()
            .map(|(name, n)| {
                // ロール紙は長さで分かれるので、1 枚の物に枚数は付けない
                if *n == 1 && name.starts_with("ロール ") {
                    name.clone()
                } else {
                    format!("{name} {n} 枚")
                }
            })
            .collect::<Vec<_>>()
            .join("・")
    }

    // ---- マウス ----

    /// その場所の紙。選んでいる紙を優先し、なければ番号の大きいほう。
    fn sheet_at(&self, q: Pt) -> Option<usize> {
        let hit = |i: &usize| {
            self.doc
                .print
                .sheets
                .get(*i)
                .is_some_and(|s| self.paper_rect(s.rect()).contains(q))
        };
        self.sheet
            .filter(hit)
            .or_else(|| (0..self.doc.print.sheets.len()).rev().find(hit))
    }
    pub(super) fn down_paper(&mut self, q: Pt) {
        match self.sheet_at(q) {
            Some(i) => {
                self.sheet = Some(i);
                self.drag = Drag::Sheet {
                    i,
                    from: q,
                    start: self.doc.print.sheets[i].at,
                    on: false,
                };
            }
            None => self.drag = Drag::Blank,
        }
    }
    /// ほかの紙と、重ね幅ちょうどの位置や同じ端の位置に吸い付ける。
    fn snap(&self, i: usize, at: Pt) -> Pt {
        let o = &self.doc.print;
        let m = self.print_material();
        let near = pt(
            SNAP / self.sheet_view.zoom * m.x,
            SNAP / self.sheet_view.zoom * m.y,
        );
        let me = o.sheets[i].paper;
        let pick = |now: f64, near: f64, list: Vec<f64>| {
            list.into_iter()
                .filter(|v| (v - now).abs() <= near)
                .min_by(|a, b| (a - now).abs().total_cmp(&(b - now).abs()))
                .unwrap_or(now)
        };
        let others = o.sheets.iter().enumerate().filter(|(j, _)| *j != i);
        let (mut x, mut y) = (vec![], vec![]);
        let gap = 2.0 * o.margin + o.overlap;
        for (_, s) in others {
            let (a, p) = (s.at, s.paper);
            x.extend([a.x, a.x + p.0 - me.0, a.x + p.0 - gap, a.x + gap - me.0]);
            y.extend([a.y, a.y + p.1 - me.1, a.y + p.1 - gap, a.y + gap - me.1]);
        }
        pt(pick(at.x, near.x, x), pick(at.y, near.y, y))
    }
    /// ドラッグ中の紙を動かす。`free` は吸い付かない。
    pub(super) fn drag_paper(
        &mut self,
        i: usize,
        from: Pt,
        start: Pt,
        q: Pt,
        free: bool,
        on: bool,
    ) {
        if i >= self.doc.print.sheets.len() {
            return;
        }
        self.begin(on);
        let m = self.print_material();
        let by = q - from;
        let mut at = start + pt(by.x * m.x, by.y * m.y);
        if !free {
            at = self.snap(i, at);
        }
        self.doc.print.sheets[i].at = at;
        self.doc.print.moved = true;
    }

    // ---- 命令と数値 ----

    /// 印刷の設定を変える。手で動かした後は並べ直さないことを知らせる。
    fn print_edit(&mut self, f: impl FnOnce(&mut Print)) {
        let mut next = self.doc.print.clone();
        f(&mut next);
        if next == self.doc.print {
            return;
        }
        let ok = self.edit(|d| {
            d.print = next;
            Ok(())
        });
        if ok.is_some() && self.doc.print.moved {
            self.say(HAND);
        }
    }
    /// 紙を手で変える。
    fn sheet_edit(&mut self, f: impl FnOnce(&mut Vec<Sheet>)) {
        self.edit(|d| {
            f(&mut d.print.sheets);
            d.print.moved = true;
            Ok(())
        });
    }
    fn chosen_sheet(&self) -> Result<(usize, Sheet), String> {
        self.sheet
            .and_then(|i| Some((i, *self.doc.print.sheets.get(i)?)))
            .ok_or_else(|| "先に紙を選んでください。".into())
    }
    /// 紙の中心を保ったまま、大きさを変える。
    fn resize_sheet(&mut self, paper: impl FnOnce((f64, f64)) -> (f64, f64)) -> Result<(), String> {
        let (i, s) = self.chosen_sheet()?;
        let paper = paper(s.paper);
        let at = s.rect().center() - pt(paper.0, paper.1) * 0.5;
        if paper != s.paper {
            self.sheet_edit(|l| l[i] = Sheet { at, paper });
        }
        Ok(())
    }
    fn add_sheet(&mut self) -> Result<(), String> {
        let (_, content) = self.contents();
        let o = &self.doc.print;
        // 今ある紙と同じ大きさ・向きで足す。紙の種類を変えた後は、その種類にする
        let fits = |p: (f64, f64)| {
            let is = |a: (f64, f64)| p == a || p == (a.1, a.0);
            match o.kind {
                Paper::Auto => true,
                Paper::A4 => is(A4),
                Paper::A3 => is(A3),
                Paper::Custom(w, h) => is((w, h)),
                Paper::Roll(w) => p.0 == w || p.1 == w,
            }
        };
        let paper = o
            .sheets
            .iter()
            .rev()
            .map(|s| s.paper)
            .find(|p| fits(*p))
            .unwrap_or_else(|| match o.kind {
                Paper::Auto | Paper::A4 => A4,
                Paper::A3 => A3,
                Paper::Custom(w, h) => (w, h),
                // ロール紙がまだなければ、中身に合わせた長さにする
                Paper::Roll(w) => print::arrange(&content, o)
                    .ok()
                    .and_then(|l| Some(l.first()?.paper))
                    .unwrap_or((w, w)),
            });
        // A4 と A3 は、横で足す
        let paper = match o.kind {
            Paper::Auto | Paper::A4 | Paper::A3 if [A4, A3].contains(&paper) => (paper.1, paper.0),
            _ => paper,
        };
        let margin = o.margin;
        if o.sheets.len() >= print::MAX_SHEETS {
            return Err(format!("紙は {} 枚までです。", print::MAX_SHEETS));
        }
        let view = self.print_view();
        let m = self.print_material();
        let size = |r: &Vec<Pt>| Rect::of(r.iter().copied());
        let gap = view
            .missing
            .iter()
            .filter_map(size)
            .max_by(|a, b| (a.w() * a.h()).total_cmp(&(b.w() * b.h())));
        let half = pt(paper.0, paper.1) * 0.5;
        let at = match gap {
            // 漏れが紙に収まれば真ん中に、収まらなければ左上から覆う
            Some(g) => {
                let (lo, hi) = (
                    pt(g.min.x * m.x, g.min.y * m.y),
                    pt(g.max.x * m.x, g.max.y * m.y),
                );
                let c = lo.lerp(hi, 0.5) - half;
                let fit = |len: f64, side: f64| len <= side - 2.0 * margin;
                pt(
                    if fit(hi.x - lo.x, paper.0) {
                        c.x
                    } else {
                        lo.x - margin
                    },
                    if fit(hi.y - lo.y, paper.1) {
                        c.y
                    } else {
                        lo.y - margin
                    },
                )
            }
            None => {
                let mid = self
                    .sheet_view
                    .to_sheet(pt(self.size.0 as f64 / 2.0, self.size.1 as f64 / 2.0));
                pt(mid.x * m.x, mid.y * m.y) - half
            }
        };
        let n = self.doc.print.sheets.len();
        self.sheet_edit(|l| l.push(Sheet { at, paper }));
        // 値が大きすぎるなどで足せなかったときは、選択を変えない
        if self.doc.print.sheets.len() > n {
            self.sheet = Some(n);
        }
        Ok(())
    }
    /// 番号を、左上から右へ、次の段へと付け直す。
    fn renumber(&mut self) {
        let chosen = self.chosen_sheet().ok().map(|c| c.1);
        let mut list = self.doc.print.sheets.clone();
        list.sort_by(|a, b| a.at.y.total_cmp(&b.at.y));
        let mut start = 0;
        for i in 1..=list.len() {
            // 紙の高さの半分より下がったら、次の段
            if i == list.len() || list[i].at.y - list[start].at.y > list[start].paper.1 / 2.0 {
                list[start..i].sort_by(|a, b| a.at.x.total_cmp(&b.at.x));
                start = i;
            }
        }
        if list != self.doc.print.sheets {
            self.sheet = chosen.and_then(|c| list.iter().position(|s| *s == c));
            self.sheet_edit(|l| *l = list);
        }
    }
    pub(super) fn delete_sheet(&mut self) -> Result<(), String> {
        let (i, _) = self.chosen_sheet()?;
        self.sheet_edit(|l| {
            l.remove(i);
        });
        self.sheet = None;
        Ok(())
    }
    /// 矢印で、選んだ紙を動かす。
    pub(super) fn nudge_sheet(&mut self, by: Pt) {
        match self.chosen_sheet() {
            Ok((i, _)) => self.edit_run(Field::PaperX, |d| {
                d.print.sheets[i].at = d.print.sheets[i].at + by;
                d.print.moved = true;
            }),
            Err(e) => self.warn(e),
        }
    }

    pub(super) fn print_command(&mut self, cmd: Cmd, n: usize) -> Result<(), String> {
        match cmd {
            Cmd::PrintKind => {
                let kind = match n {
                    0 => match self.doc.print.kind {
                        k @ Paper::Roll(_) => k,
                        _ => Paper::Roll(print::ROLL_WIDTH),
                    },
                    1 => Paper::Auto,
                    2 => Paper::A4,
                    3 => Paper::A3,
                    4 => match self.doc.print.kind {
                        k @ Paper::Custom(..) => k,
                        _ => Paper::Custom(A4.0, A4.1),
                    },
                    // この後は、登録したロール、登録した大きさの順
                    _ => {
                        let i = n - KINDS.len();
                        if let Some(r) = self.set.rolls.get(i) {
                            let (name, w) = (r.name.clone(), r.w);
                            self.settings(|s| s.roll_choice = name);
                            Paper::Roll(w)
                        } else {
                            match self.set.sizes.get(i - self.set.rolls.len()) {
                                Some(s) => Paper::Custom(s.w, s.h),
                                None => return Ok(()),
                            }
                        }
                    }
                };
                self.print_edit(|p| p.kind = kind);
            }
            Cmd::PrintPreset => {
                let (picture, cut) = [
                    (Shown::Original, true),
                    (Shown::Original, false),
                    (Shown::None, true),
                ][n.min(2)];
                self.print_edit(|p| (p.picture, p.outline, p.cut) = (picture, false, cut));
            }
            Cmd::RollAdd => self.add_roll()?,
            Cmd::RollRemove => self.remove_roll()?,
            Cmd::PrintArrange => {
                let (_, region) = self.contents();
                let sheets = print::arrange(&region, &self.doc.print)?;
                self.edit(|d| {
                    d.print.sheets = sheets;
                    d.print.moved = false;
                    Ok(())
                });
                self.sheet = None;
                self.say("最適な並びにしました。");
            }
            Cmd::PrintTarget => self.print_edit(|p| p.all = n == 1),
            Cmd::PrintPicture => {
                let shown = [Shown::None, Shown::Original, Shown::Binary][n.min(2)];
                self.print_edit(|p| p.picture = shown);
            }
            Cmd::PrintOutline => self.print_edit(|p| p.outline = !p.outline),
            Cmd::PrintCut => self.print_edit(|p| p.cut = !p.cut),
            Cmd::PrintLabel => self.print_edit(|p| p.label = !p.label),
            // 印は紙の並びに関わらないので、知らせは出さない
            Cmd::PrintNumber | Cmd::PrintFrame | Cmd::PrintCross | Cmd::PrintRuler => {
                self.edit(|d| {
                    let p = &mut d.print;
                    let v = match cmd {
                        Cmd::PrintNumber => &mut p.number,
                        Cmd::PrintFrame => &mut p.frame,
                        Cmd::PrintCross => &mut p.cross,
                        _ => &mut p.ruler,
                    };
                    *v = !*v;
                    Ok(())
                });
            }
            Cmd::PrintMaterial => {
                let name = n
                    .checked_sub(1)
                    .and_then(|i| self.set.materials.get(i))
                    .map(|m| m.name.clone());
                self.print_edit(|p| p.material = name.unwrap_or_default());
            }
            Cmd::SheetTurn => self.resize_sheet(|p| (p.1, p.0))?,
            Cmd::SheetA4 | Cmd::SheetA3 => {
                let to = if cmd == Cmd::SheetA4 { A4 } else { A3 };
                self.resize_sheet(|_| (to.1, to.0))?;
            }
            Cmd::SheetDelete => self.delete_sheet()?,
            Cmd::SheetAdd => self.add_sheet()?,
            Cmd::SheetRenumber => self.renumber(),
            _ => {}
        }
        Ok(())
    }

    pub(super) fn print_field(&mut self, f: Field, text: &str) -> Result<(), String> {
        let v = input::mm(text)?;
        match f {
            Field::PrintOverlap => self.print_edit(|p| p.overlap = v),
            Field::PrintMargin => self.print_edit(|p| p.margin = v),
            Field::RollW => {
                let kind = Paper::Roll(v);
                // 範囲の外なら、決まりの理由を返す
                Print {
                    kind,
                    ..Print::default()
                }
                .check()?;
                self.print_edit(|p| p.kind = kind);
            }
            Field::CustomW | Field::CustomH => {
                let (mut w, mut h) = match self.doc.print.kind {
                    Paper::Custom(w, h) => (w, h),
                    _ => A4,
                };
                if f == Field::CustomW {
                    w = v
                } else {
                    h = v
                }
                self.print_edit(|p| p.kind = Paper::Custom(w, h));
            }
            _ => {
                let (i, s) = self.chosen_sheet()?;
                let mut at = s.at;
                if f == Field::PaperX {
                    at.x = v
                } else {
                    at.y = v
                }
                if at != s.at {
                    self.sheet_edit(|l| l[i].at = at);
                }
            }
        }
        Ok(())
    }

    /// 紙の並びの通りに、PDF を保存する。
    pub fn save_pdf(&mut self, file: &FilePath) -> Result<(), String> {
        let view = self.print_view();
        if let Some(i) = view.issues.iter().find(|i| i.level == Level::Stop) {
            return Err(i.text.clone());
        }
        let o = self.options_to_print();
        let ids: Vec<Id> = self.printed_parts().iter().map(|p| p.id).collect();
        let bytes = print::write(&self.doc, &ids, &o, &self.print_material())?;
        store::write_file(file, &bytes)?;
        if let Some(dir) = file.parent() {
            self.settings(|s| s.folder = dir.into());
        }
        let ruler = if o.ruler {
            "1 枚目の目盛りが 100 mm になっているか、定規で確かめてください。"
        } else {
            ""
        };
        self.say(format!(
            "{} 枚の PDF を保存しました。印刷するときは、倍率を 100%（実際のサイズ）にしてください。{ruler}",
            o.sheets.len()
        ));
        Ok(())
    }
}
