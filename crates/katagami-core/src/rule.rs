//! 線の分け方。カット・ハーフカット・ペンを、制御ソフトがレイヤー名・色・別ファイルのどれで見分けるか。

use crate::doc::LineKind;
use crate::dxf::{Found, Layer, Name, Shape, Style, join, join_open, write_styled};
use crate::geom::{Path, Rect, pt};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 線を動かす道具。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Work {
    /// 切り離す
    Cut,
    /// 材料を途中まで切る (ハーフカット)
    Half,
    /// ペンで書く
    Pen,
}

impl Work {
    pub const ALL: [Work; 3] = [Work::Cut, Work::Half, Work::Pen];
    pub fn of(layer: Layer) -> Work {
        match layer {
            Layer::Half => Work::Half,
            Layer::Pen => Work::Pen,
            _ => Work::Cut,
        }
    }
    /// 道具ごとのファイル名に付ける印。
    pub fn tag(self) -> &'static str {
        match self {
            Work::Cut => "CUT",
            Work::Half => "HALF",
            Work::Pen => "PEN",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Work::Cut => "カット",
            Work::Half => "ハーフカット",
            Work::Pen => "ペン",
        }
    }
}

/// 見分け方。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum By {
    Layer,
    Color,
    /// 道具ごとに別のファイルにする
    Files,
}

impl By {
    pub const ALL: [By; 3] = [By::Layer, By::Color, By::Files];
}

/// 設定の「線の分け方」。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub by: By,
    /// 出力のレイヤー名。並びは `Layer::ALL` と同じ
    pub layers: [String; 8],
    /// DXF の色番号。並びは `Work::ALL` と同じ
    pub colors: [i32; 3],
    /// 取り込んだ線は、元のレイヤー名のまま出すか
    pub keep: bool,
    /// 名札と合わせ印をペンで書くか
    pub pen_marks: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Rule {
            by: By::Layer,
            layers: Layer::ALL.map(|l| l.name().into()),
            colors: [1, 5, 3],
            keep: true,
            pen_marks: false,
        }
    }
}

/// レイヤー名の長さの上限。古い制御ソフトでも切れない長さにする
pub const MAX_NAME: usize = 31;

/// 色番号の呼び名。
pub fn color_name(c: i32) -> String {
    let name = match c {
        1 => "赤",
        2 => "黄",
        3 => "緑",
        4 => "水色",
        5 => "青",
        6 => "紫",
        7 => "白・黒",
        8 => "灰",
        9 => "薄い灰",
        _ => return format!("色 {c}"),
    };
    format!("{c} {name}")
}

impl Rule {
    /// 種類ごとのレイヤー名。
    pub fn name(&self, layer: Layer) -> &str {
        &self.layers[layer as usize]
    }
    pub fn color(&self, w: Work) -> i32 {
        self.colors[w as usize]
    }

    /// 使えない名前や色があれば、理由を返す。
    pub fn check(&self) -> Result<(), String> {
        for n in &self.layers {
            // DXF のレイヤー名に使えない文字
            let bad = |c: char| c.is_control() || r#"<>/\":;?*|=,`"#.contains(c);
            if n.trim().is_empty() || n.trim() != n || n.chars().count() > MAX_NAME {
                return Err(format!("レイヤー名は、1〜{MAX_NAME} 文字にしてください。"));
            }
            if n.contains(bad) {
                return Err(format!(
                    "レイヤー名「{n}」に、使えない文字があります（< > / \\ \" : ; ? * | = , `）。"
                ));
            }
        }
        // カットどうしは同じ名前にまとめてよい。道具が違う線は、同じ名前だと分けられない
        for (i, a) in Layer::ALL.iter().enumerate() {
            for b in &Layer::ALL[..i] {
                let n = self.name(*a);
                if Work::of(*a) != Work::of(*b) && n.eq_ignore_ascii_case(self.name(*b)) {
                    return Err(format!(
                        "レイヤー名「{n}」が、道具の違う線で重なっています。"
                    ));
                }
            }
        }
        if !self.colors.iter().all(|c| (1..=255).contains(c)) {
            return Err("色番号は 1〜255 にしてください。".into());
        }
        let [a, b, c] = self.colors;
        if self.by == By::Color && (a == b || b == c || a == c) {
            return Err("色で分けるときは、3 つとも違う色にしてください。".into());
        }
        Ok(())
    }

    /// その線を動かす道具。
    pub fn work(&self, layer: Layer) -> Work {
        match layer {
            Layer::Mark | Layer::Label if self.pen_marks => Work::Pen,
            l => Work::of(l),
        }
    }

    /// 書き出すレイヤー名。`own` は、取り込んだときの名前。
    pub fn layer_name(&self, layer: Layer, own: Option<&str>) -> String {
        if let Some(n) = own.filter(|_| self.keep) {
            return n.into();
        }
        let mark = matches!(layer, Layer::Mark | Layer::Label);
        let to = if mark && self.pen_marks {
            Layer::Pen
        } else {
            layer
        };
        self.name(to).into()
    }

    pub fn style(&self, layer: Layer, own: Option<&str>) -> Style {
        let work = self.work(layer);
        let mark = matches!(layer, Layer::Mark | Layer::Label);
        let name = self.layer_name(layer, own);
        // 穴や切り込みを、外形と別のレイヤーに分けるときの色
        let apart = own.is_none() && self.color(work) == Layer::Outer.color();
        let apart = apart && !name.eq_ignore_ascii_case(self.name(Layer::Outer));
        // 色で分けるときは、道具の色しか使わない
        let stock = self.by != By::Color && work == Work::Cut && (mark || apart);
        Style {
            layer: name,
            color: if stock {
                layer.color()
            } else {
                self.color(work)
            },
            fixed: (self.by == By::Color).then(|| self.color(work)),
        }
    }

    /// レイヤー名から分かる道具。設定の名前になければ、初めの名前と道具の名前でも見る。
    pub fn work_of_layer(&self, layer: &str) -> Option<Work> {
        let same = |n: &str| n.eq_ignore_ascii_case(layer);
        let own = Layer::ALL.into_iter().find(|l| same(self.name(*l)));
        let stock = || Layer::ALL.into_iter().find(|l| same(l.name()));
        let tag = || Work::ALL.into_iter().find(|w| same(w.tag()));
        own.or_else(stock).map(|l| self.work(l)).or_else(tag)
    }

    pub fn work_of_color(&self, color: i32) -> Option<Work> {
        let i = self.colors.iter().position(|c| *c == color)?;
        Some(Work::ALL[i])
    }

    /// 開いた線を切り込みとみなしてよいレイヤーか。外形のつもりで閉じ忘れた線は、これに入れない。
    fn is_slit(&self, layer: &str) -> bool {
        let same = |n: &str| n.eq_ignore_ascii_case(layer);
        same(self.name(Layer::Slit)) || same(Layer::Slit.name())
    }
}

/// 取り込む DXF の、線の組。レイヤーか色が同じ物をまとめる。
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub layer: String,
    pub color: i32,
    pub count: usize,
    /// None は使わない
    pub work: Option<Work>,
}

/// 見分け方ごとの、線の組の一覧。初めの割り当ても決める。`stem` は拡張子を除いたファイル名。
pub fn rows(found: &[Found], by: By, rule: &Rule, stem: &str) -> Vec<Row> {
    if by == By::Files {
        let tail = |n: &str| {
            let (s, n) = (stem.to_ascii_lowercase(), n.to_ascii_lowercase());
            s.ends_with(&format!("_{n}")) || s == n
        };
        let work = Work::ALL.into_iter().find(|w| tail(w.tag()));
        return vec![Row {
            layer: stem.into(),
            color: found.first().map_or(7, |f| f.color),
            count: found.len(),
            work: Some(work.unwrap_or(Work::Cut)),
        }];
    }
    let mut out: Vec<Row> = Vec::new();
    let mut at: std::collections::HashMap<(&str, i32), usize> = Default::default();
    for f in found {
        let key = match by {
            By::Layer => (f.layer.as_str(), 0),
            _ => ("", f.color),
        };
        let i = *at.entry(key).or_insert_with(|| {
            let work = match by {
                By::Layer => rule.work_of_layer(&f.layer),
                _ => rule.work_of_color(f.color),
            };
            out.push(Row {
                layer: f.layer.clone(),
                color: f.color,
                count: 0,
                // 知らない物を黙って捨てない
                work: Some(work.unwrap_or(Work::Cut)),
            });
            out.len() - 1
        });
        out[i].count += 1;
    }
    out
}

/// 見分け方を決める。2 つめは、使う人に確かめるか。
pub fn judge(found: &[Found], rule: &Rule) -> (By, bool) {
    if rule.by == By::Files {
        return (By::Files, true);
    }
    let by_layer = rows(found, By::Layer, rule, "");
    let by_color = rows(found, By::Color, rule, "");
    let known: Vec<_> = by_layer
        .iter()
        .map(|r| rule.work_of_layer(&r.layer))
        .collect();
    // 色で分ける設定なのに全部が同じレイヤーなら、レイヤー名は手がかりにならない
    let one_layer = rule.by == By::Color && by_layer.len() == 1 && by_color.len() > 1;
    if !one_layer && known.iter().any(Option::is_some) {
        // このソフトが出した、カットだけのファイルは尋ねない
        let plain = known.iter().all(|w| *w == Some(Work::Cut));
        return (By::Layer, !plain);
    }
    let ask = by_layer.len() > 1 || by_color.len() > 1;
    // よその図面の色を勝手に読み取らないよう、全部の色が表にあるときだけ、色で分ける
    let listed = by_color.len() > 1
        && by_color
            .iter()
            .all(|r| rule.work_of_color(r.color).is_some());
    let by = if ask && (listed || (rule.by == By::Color && by_color.len() > 1)) {
        By::Color
    } else {
        By::Layer
    };
    (by, ask)
}

/// 取り込んで置く線。
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub path: Path,
    pub kind: LineKind,
    /// 使うか
    pub on: bool,
    /// 取り込んだときのレイヤー名
    pub layer: Name,
}

/// 割り当てどおりに分けて、端のつながる線を 1 本にする。道具の違う線どうしはつながない。
/// 外形と穴は、置くときに入れ子の深さで決め直す。
pub fn sort(found: Vec<Found>, by: By, rows: &[Row], rule: &Rule) -> Vec<Placed> {
    let mut to: std::collections::HashMap<(&str, i32), Option<Work>> = Default::default();
    for r in rows {
        let key = match by {
            By::Layer => (r.layer.as_str(), 0),
            By::Color => ("", r.color),
            By::Files => ("", 0),
        };
        to.insert(key, r.work);
    }
    let mut piles: [Vec<(String, Path)>; 4] = Default::default();
    for f in found {
        let key = match by {
            By::Layer => (f.layer.as_str(), 0),
            By::Color => ("", f.color),
            By::Files => ("", 0),
        };
        let pile = match to.get(&key).copied().flatten() {
            None => continue,
            Some(Work::Cut) if !f.path.closed && rule.is_slit(&f.layer) => 1,
            Some(Work::Cut) => 0,
            Some(Work::Half) => 2,
            Some(Work::Pen) => 3,
        };
        piles[pile].push((f.layer, f.path));
    }
    let kinds = [
        LineKind::Outer,
        LineKind::Slit,
        LineKind::Half,
        LineKind::Pen,
    ];
    let mut out = Vec::new();
    for (pile, kind) in piles.into_iter().zip(kinds) {
        out.extend(join_named(pile).into_iter().map(|(layer, path)| {
            // つないで閉じた物は、切り込みではない
            let (kind, on) = match kind {
                LineKind::Outer | LineKind::Slit if path.closed => (LineKind::Outer, true),
                LineKind::Outer => (kind, false),
                _ => (kind, true),
            };
            Placed {
                path,
                kind,
                on,
                layer: Some(layer),
            }
        }));
    }
    out
}

/// 端のつながる線を 1 本にする。まず同じレイヤーの中でつなぎ、残りは、閉じるときだけレイヤーをまたいでつなぐ。
/// またいだ線の名前は、いちばん長い線のレイヤーにする。
fn join_named(list: Vec<(String, Path)>) -> Vec<(Arc<str>, Path)> {
    let mut groups: Vec<(Arc<str>, Vec<Path>)> = Vec::new();
    let mut at: std::collections::HashMap<Arc<str>, usize> = Default::default();
    for (name, path) in list {
        let name: Arc<str> = name.into();
        let i = *at.entry(name.clone()).or_insert_with(|| {
            groups.push((name, vec![]));
            groups.len() - 1
        });
        groups[i].1.push(path);
    }
    let joined = groups
        .into_iter()
        .flat_map(|(n, g)| join(g, 0.02).into_iter().map(move |p| (n.clone(), p)));
    let (mut done, open): (Vec<_>, Vec<_>) = joined.partition(|l| l.1.closed);
    let mut used = vec![false; open.len()];
    for (ring, from) in join_open(open.iter().map(|l| l.1.clone()).collect(), 0.02) {
        if !ring.closed {
            continue;
        }
        let long = |i: &usize| open[*i].1.length();
        let longest = from.iter().max_by(|a, b| long(a).total_cmp(&long(b)));
        done.push((open[*longest.expect("1 本はある")].0.clone(), ring));
        from.iter().for_each(|i| used[*i] = true);
    }
    let left = open.into_iter().zip(used).filter(|l| !l.1);
    done.extend(left.map(|l| l.0));
    done
}

/// 割り当てを、設定の表に写す。道具ごとに、いちばん線の多い組の名前と色を使う。
pub fn learn(by: By, rows: &[Row], rule: &Rule) -> Result<Rule, String> {
    let mut new = Rule { by, ..rule.clone() };
    if by == By::Files {
        return Ok(new);
    }
    for w in Work::ALL {
        let of = rows.iter().filter(|r| r.work == Some(w));
        let Some(r) = of.max_by_key(|r| r.count) else {
            continue;
        };
        match by {
            By::Layer => {
                new.colors[w as usize] = r.color;
                if w != Work::Cut {
                    let to = if w == Work::Half {
                        Layer::Half
                    } else {
                        Layer::Pen
                    };
                    new.layers[to as usize].clone_from(&r.layer);
                }
            }
            _ => new.colors[w as usize] = r.color,
        }
    }
    if by == By::Layer {
        // 外形・穴・切り込みに分かれた名前は、その種類に写す。ほかは、いちばん線の多い名前にまとめる
        let parts = [Layer::Outer, Layer::Hole, Layer::Slit, Layer::Joint];
        let part = |n: &str| {
            let n = n.to_ascii_uppercase();
            let tail = |l: &Layer| n.ends_with(l.name().trim_start_matches("CUT"));
            parts.into_iter().find(tail)
        };
        let cuts = || rows.iter().filter(|r| r.work == Some(Work::Cut));
        let plain = cuts().filter(|r| part(&r.layer).is_none());
        if let Some(r) = plain.max_by_key(|r| r.count) {
            for l in parts {
                new.layers[l as usize].clone_from(&r.layer);
            }
        }
        for r in cuts() {
            if let Some(l) = part(&r.layer) {
                new.layers[l as usize].clone_from(&r.layer);
            }
        }
    }
    new.check()?;
    Ok(new)
}

/// 制御ソフトの分け方を見分ける DXF。長さの違う 3 本の横線で、レイヤー名と色の組をずらしてある。
/// 上 (100 mm) と中 (70 mm) は同じレイヤー、上と下 (40 mm) は同じ色。
pub fn probe(rule: &Rule) -> String {
    let stock = Rule::default();
    let same = rule.color(Work::Cut) == rule.color(Work::Pen);
    let c = if same { &stock } else { rule };
    let (cut, pen) = (Work::Cut, Work::Pen);
    let line = |w: Work, color: Work, y: f64, len: f64| {
        let style = Style {
            layer: rule
                .name(if w == Work::Pen {
                    Layer::Pen
                } else {
                    Layer::Outer
                })
                .into(),
            color: c.color(w),
            fixed: Some(c.color(color)),
        };
        (style, Path::poly([pt(0.0, y), pt(len, y)], false))
    };
    write_styled(&[
        line(cut, cut, 40.0, 100.0),
        line(cut, pen, 20.0, 70.0),
        line(pen, cut, 0.0, 40.0),
    ])
}

/// ペンとカットのずれを測る線。ペンの十字の周りを、20 mm の四角で切る。離れた 3 か所に置く。
pub fn offset_test() -> Vec<Shape> {
    let mut out = Vec::new();
    for c in [pt(10.0, 10.0), pt(190.0, 10.0), pt(10.0, 190.0)] {
        for d in [pt(6.0, 0.0), pt(0.0, 6.0)] {
            out.push((Layer::Pen, Path::poly([c - d, c + d], false), None));
        }
    }
    for c in [pt(10.0, 10.0), pt(190.0, 10.0), pt(10.0, 190.0)] {
        let half = pt(10.0, 10.0);
        out.push((
            Layer::Outer,
            Path::rect(Rect::new(c - half, c + half)),
            None,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dxf::{encode, parse, write_with};

    fn rect(x: f64, w: f64) -> Path {
        Path::rect(Rect::new(pt(x, 0.0), pt(x + w, w)))
    }
    fn line(y: f64) -> Path {
        Path::poly([pt(0.0, y), pt(50.0, y)], false)
    }
    fn all() -> Vec<Shape> {
        let list = vec![
            (Layer::Outer, rect(0.0, 100.0)),
            (Layer::Hole, rect(10.0, 20.0)),
            (Layer::Slit, line(50.0)),
            (Layer::Half, line(60.0)),
            (Layer::Half, rect(40.0, 10.0)),
            (Layer::Pen, line(70.0)),
        ];
        list.into_iter().map(|(l, p)| (l, p, None)).collect()
    }
    /// 種類ごとのレイヤー名を変えた設定
    fn named(list: &[(Layer, &str)]) -> Rule {
        let mut r = Rule::default();
        for (l, n) in list {
            r.layers[*l as usize] = n.to_string();
        }
        r
    }
    fn count(list: &[Placed]) -> [usize; 5] {
        use LineKind::*;
        [Outer, Hole, Slit, Half, Pen].map(|k| list.iter().filter(|l| l.kind == k).count())
    }
    fn found(list: &[(&str, i32)]) -> Vec<Found> {
        let one = |(i, (l, c)): (usize, &(&str, i32))| Found {
            path: line(i as f64 * 10.0),
            layer: l.to_string(),
            color: *c,
        };
        list.iter().enumerate().map(one).collect()
    }

    #[test]
    fn 書いた_dxf_を読み戻すと_線の種類が元に戻る() {
        let names = [
            (Layer::Outer, "刃"),
            (Layer::Hole, "刃"),
            (Layer::Slit, "KNIFE_S"),
            (Layer::Half, "CREASE"),
            (Layer::Pen, "DRAW"),
        ];
        for by in [By::Layer, By::Color] {
            let rule = Rule {
                by,
                colors: [2, 4, 6],
                ..named(&names)
            };
            let d = parse(&encode(&write_with(&all(), &rule)), None).unwrap();
            assert_eq!(judge(&d.found, &rule), (By::Layer, true));
            // どちらの見分け方で読んでも同じになる。色で読めるのは、色で分けて出した物だけ
            for read in [By::Layer, by] {
                let list = rows(&d.found, read, &rule, "");
                let got = sort(d.found.clone(), read, &list, &rule);
                assert_eq!(count(&got), [2, 0, 1, 2, 1], "{by:?} {read:?}");
            }
        }
    }

    #[test]
    fn 色で分けると_線ごとに道具の色が付く() {
        let mut rule = Rule {
            by: By::Color,
            ..Rule::default()
        };
        let mut shapes = all();
        shapes.push((Layer::Label, line(80.0), None));
        let colors = |r: &Rule| {
            let d = parse(write_with(&shapes, r).as_bytes(), None).unwrap();
            let mut c: Vec<i32> = d.found.iter().map(|f| f.color).collect();
            c.sort();
            c
        };
        assert_eq!(colors(&rule), [1, 1, 1, 1, 3, 5, 5]);
        rule.pen_marks = true;
        assert_eq!(colors(&rule), [1, 1, 1, 3, 3, 5, 5]);
    }

    #[test]
    fn 初めのレイヤー名は前の版と同じで_種類ごとに変えられる() {
        let of = |r: &Rule, l| {
            let s = r.style(l, None);
            (s.layer, s.color, s.fixed)
        };
        let mut rule = Rule::default();
        for (l, name, color) in [
            (Layer::Outer, "CUT_OUTER", 1),
            (Layer::Hole, "CUT_HOLE", 5),
            (Layer::Slit, "CUT_SLIT", 4),
            (Layer::Joint, "CUT_JOINT", 6),
            (Layer::Half, "HALF", 5),
            (Layer::Pen, "PEN", 3),
            (Layer::Mark, "MARK", 3),
            (Layer::Label, "LABEL", 8),
        ] {
            assert_eq!(of(&rule, l), (name.into(), color, None));
        }
        rule.pen_marks = true;
        assert_eq!(of(&rule, Layer::Label), ("PEN".into(), 3, None));
        // カットを 1 つの名前にまとめると、色も 1 つになる
        let one = named(&[
            (Layer::Outer, "CUT"),
            (Layer::Hole, "CUT"),
            (Layer::Slit, "CUT"),
        ]);
        assert!(one.check().is_ok());
        for l in [Layer::Outer, Layer::Hole, Layer::Slit] {
            assert_eq!(of(&one, l), ("CUT".into(), 1, None));
        }
    }

    #[test]
    fn 取り込んだ線は元のレイヤー名で出る() {
        let mut rule = Rule::default();
        assert_eq!(rule.style(Layer::Hole, Some("外形 A")).layer, "外形 A");
        rule.keep = false;
        assert_eq!(rule.style(Layer::Hole, Some("外形 A")).layer, "CUT_HOLE");
    }

    #[test]
    fn 取り込む_dxf_の見分け方を決める() {
        let rule = Rule::default();
        let j = |list: &[(&str, i32)]| judge(&found(list), &rule);
        // 1 種類だけなら尋ねない
        assert_eq!(j(&[("0", 7), ("0", 7)]), (By::Layer, false));
        // 前の版が出したカットだけのファイルも尋ねない
        assert_eq!(j(&[("CUT_OUTER", 1), ("CUT_HOLE", 5)]), (By::Layer, false));
        // 名前の大文字と小文字は区別しない
        assert_eq!(j(&[("cut", 7), ("Pen", 7)]), (By::Layer, true));
        // 名前で分からず、色が全部表にあれば、色
        assert_eq!(j(&[("0", 1), ("0", 3)]), (By::Color, true));
        // よその図面の色は、勝手に読み取らない
        assert_eq!(j(&[("外形", 7), ("寸法", 3)]), (By::Layer, true));
        // 知らないレイヤーは、捨てずにカットにする
        // 色で分ける設定なら、全部が CUT のレイヤーにあっても色で見分ける
        let color = Rule {
            by: By::Color,
            ..Rule::default()
        };
        let one = found(&[("CUT", 1), ("CUT", 5)]);
        assert_eq!(judge(&one, &color), (By::Color, true));
        let list = rows(&found(&[("外形", 7), ("PEN", 3)]), By::Layer, &rule, "");
        assert_eq!(list[0].work, Some(Work::Cut));
        assert_eq!(list[1].work, Some(Work::Pen));
    }

    #[test]
    fn 別ファイルは_名前の終わりから道具を決める() {
        let rule = Rule {
            by: By::Files,
            ..Rule::default()
        };
        let f = found(&[("0", 7)]);
        assert_eq!(judge(&f, &rule), (By::Files, true));
        for (stem, work) in [
            ("箱_PEN", Work::Pen),
            ("箱_1of2_half", Work::Half),
            ("箱_CUT", Work::Cut),
            ("OPEN", Work::Cut),
            ("箱", Work::Cut),
        ] {
            assert_eq!(rows(&f, By::Files, &rule, stem)[0].work, Some(work));
        }
    }

    #[test]
    fn 道具の違う線は_端が触れていてもつながない() {
        let rule = Rule::default();
        let ends = |a: (f64, f64), b: (f64, f64)| Path::poly([pt(a.0, a.1), pt(b.0, b.1)], false);
        let f = |path, layer: &str| Found {
            path,
            layer: layer.into(),
            color: 7,
        };
        let list = vec![
            // 外形が 2 つのレイヤーに分かれていても、同じ道具ならつないで閉じる
            f(ends((0.0, 0.0), (10.0, 0.0)), "A"),
            f(ends((10.0, 0.0), (10.0, 10.0)), "B"),
            f(ends((10.0, 10.0), (0.0, 0.0)), "A"),
            f(ends((10.0, 0.0), (30.0, 0.0)), "PEN"),
            f(ends((0.0, 0.0), (-9.0, 0.0)), "使わない"),
        ];
        let mut r = rows(&list, By::Layer, &rule, "");
        r[3].work = None;
        let got = sort(list, By::Layer, &r, &rule);
        assert_eq!(got.len(), 2);
        assert!(got[0].path.closed && got[0].kind == LineKind::Outer && got[0].on);
        assert!(!got[1].path.closed && got[1].kind == LineKind::Pen && got[1].on);
        // またいでつないだ線は、いちばん長い線のレイヤーになる
        assert_eq!(got[0].layer.as_deref(), Some("A"));
        assert_eq!(got[1].layer.as_deref(), Some("PEN"));
    }

    #[test]
    fn 閉じない線は_レイヤーごとに分かれたまま残る() {
        let rule = Rule::default();
        let f = |a: f64, layer: &str| Found {
            path: Path::poly([pt(a, 0.0), pt(a + 10.0, 0.0)], false),
            layer: layer.into(),
            color: 7,
        };
        let list = vec![f(0.0, "A"), f(10.0, "B"), f(20.0, "B")];
        let r = rows(&list, By::Layer, &rule, "");
        let got = sort(list, By::Layer, &r, &rule);
        let mut got: Vec<_> = got
            .iter()
            .map(|l| (l.layer.as_deref().unwrap(), l.path.length().round()))
            .collect();
        got.sort_by(|a, b| a.0.cmp(b.0));
        assert_eq!(got, [("A", 10.0), ("B", 20.0)]);
    }

    #[test]
    fn 見本の割り当てを設定に写す() {
        let rule = Rule::default();
        let mut r = rows(
            &found(&[("KNIFE", 2), ("KNIFE", 2), ("DRAW", 6), ("DIM", 8)]),
            By::Layer,
            &rule,
            "",
        );
        (r[1].work, r[2].work) = (Some(Work::Pen), None);
        let new = learn(By::Layer, &r, &rule).unwrap();
        assert_eq!(
            new.layers,
            [
                "KNIFE", "KNIFE", "KNIFE", "KNIFE", "HALF", "DRAW", "MARK", "LABEL"
            ]
        );
        assert_eq!(new.colors, [2, 5, 6]);
        // 日本語の名前も写せる
        let mut bad = rows(&found(&[("外形", 7)]), By::Layer, &rule, "");
        assert_eq!(
            learn(By::Layer, &bad, &rule).unwrap().name(Layer::Hole),
            "外形"
        );
        // 色で分けるのに、同じ色が 2 つになる
        bad[0].color = 3;
        assert!(learn(By::Color, &bad, &rule).is_err());
        // 外形と穴に分かれた名前は、その種類だけに写す
        let two = rows(
            &found(&[("A_OUTER", 1), ("A_HOLE", 1)]),
            By::Layer,
            &rule,
            "",
        );
        let mut two = two;
        two.iter_mut().for_each(|r| r.work = Some(Work::Cut));
        let new = learn(By::Layer, &two, &rule).unwrap();
        assert_eq!(new.layers[..3], ["A_OUTER", "A_HOLE", "CUT_SLIT"]);
    }

    #[test]
    fn 使えない表は理由を返す() {
        let ok = Rule::default();
        assert!(ok.check().is_ok());
        for bad in [
            (Layer::Outer, ""),
            (Layer::Pen, "A/B"),
            (Layer::Half, "cut_outer"),
            (Layer::Pen, "half"),
            (Layer::Label, "PEN"),
            (
                Layer::Outer,
                "とても長い名前のレイヤーは古い制御ソフトで途中で切れてしまうことがあるので断る",
            ),
        ] {
            assert!(named(&[bad]).check().is_err(), "{bad:?}");
        }
        let mut r = Rule {
            colors: [1, 1, 3],
            ..ok
        };
        assert!(r.check().is_ok());
        r.by = By::Color;
        assert!(r.check().is_err());
        r.colors = [0, 1, 2];
        assert!(r.check().is_err());
    }

    #[test]
    fn 見分け用の_dxf_は_レイヤーと色の組がずれている() {
        for colors in [[1, 5, 3], [4, 4, 4]] {
            let rule = Rule {
                colors,
                ..Rule::default()
            };
            let mut f = parse(probe(&rule).as_bytes(), None).unwrap().found;
            f.sort_by(|a, b| b.path.length().total_cmp(&a.path.length()));
            let [top, mid, low] = &f[..] else { panic!() };
            assert!(top.layer == mid.layer && top.color != mid.color);
            assert!(top.color == low.color && top.layer != low.layer);
        }
    }

    /// 左下が (x, 0) の 10 mm の四角を、2 つのレイヤーの半分ずつで書いた物
    fn halves(x: f64) -> [Found; 2] {
        let half = |p: [(f64, f64); 3], layer: &str| Found {
            path: Path::poly(p.map(|(a, b)| pt(a + x, b)), false),
            layer: layer.into(),
            color: 7,
        };
        [
            half([(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], "A"),
            half([(10.0, 10.0), (0.0, 10.0), (0.0, 0.0)], "B"),
        ]
    }

    #[test]
    fn 輪の角を結ぶ別のレイヤーの線は_消えずに残る() {
        let rule = Rule::default();
        let mut list = halves(0.0).to_vec();
        list.push(Found {
            path: Path::poly([pt(0.0, 0.0), pt(10.0, 10.0)], false),
            layer: "C".into(),
            color: 7,
        });
        let r = rows(&list, By::Layer, &rule, "");
        let got = sort(list, By::Layer, &r, &rule);
        assert_eq!(got.len(), 2);
        assert!(got[0].path.closed && got[0].layer.as_deref() != Some("C"));
        assert!(!got[1].path.closed && got[1].layer.as_deref() == Some("C"));
    }

    #[test]
    fn レイヤーをまたぐ輪が多くても_すぐにつなげる() {
        let rule = Rule::default();
        let list: Vec<Found> = (0..30_000).flat_map(|i| halves(i as f64 * 20.0)).collect();
        let r = rows(&list, By::Layer, &rule, "");
        let start = std::time::Instant::now();
        let got = sort(list, By::Layer, &r, &rule);
        assert!(got.len() == 30_000 && got.iter().all(|l| l.path.closed));
        // 直す前は、輪の数 × 線の数の手間がかかった
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }
}
