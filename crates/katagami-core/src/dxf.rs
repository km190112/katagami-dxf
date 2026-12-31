//! DXF 2000 (AC1015) の書き出しと、DXF の読み込み。座標は mm、上が y の正の向き。

use crate::fit::fit;
use crate::geom::{Affine, Path, Pt, Rect, Vertex, pt};
use crate::rule::Rule;
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::fmt::Write;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// 外形
    Outer,
    /// 内側の穴
    Hole,
    /// 切り込み (閉じていない線)
    Slit,
    /// つなぎ目を含む、分割した片の輪郭
    Joint,
    /// 途中まで切る線 (ハーフカット)
    Half,
    /// ペンで書く線
    Pen,
    /// 合わせ印
    Mark,
    /// 名札
    Label,
}

impl Layer {
    pub const ALL: [Layer; 8] = [
        Layer::Outer,
        Layer::Hole,
        Layer::Slit,
        Layer::Joint,
        Layer::Half,
        Layer::Pen,
        Layer::Mark,
        Layer::Label,
    ];
    /// 古い制御ソフトでも化けないよう、英数字の名前にする。
    pub fn name(self) -> &'static str {
        match self {
            Layer::Outer => "CUT_OUTER",
            Layer::Hole => "CUT_HOLE",
            Layer::Slit => "CUT_SLIT",
            Layer::Joint => "CUT_JOINT",
            Layer::Half => "HALF",
            Layer::Pen => "PEN",
            Layer::Mark => "MARK",
            Layer::Label => "LABEL",
        }
    }
    pub fn color(self) -> i32 {
        match self {
            Layer::Outer => 1,
            Layer::Hole => 5,
            Layer::Slit => 4,
            Layer::Joint => 6,
            Layer::Half => 5,
            Layer::Pen => 3,
            Layer::Mark => 3,
            Layer::Label => 8,
        }
    }
}

/// 取り込んだときのレイヤー名。自分で書いた線にはない
pub type Name = Option<Arc<str>>;
/// 書き出す線
pub type Shape = (Layer, Path, Name);

struct Out {
    s: String,
    handle: u32,
}

impl Out {
    fn g(&mut self, code: i32, v: impl std::fmt::Display) {
        let _ = write!(self.s, "{code:>3}\r\n{v}\r\n");
    }
    fn f(&mut self, code: i32, v: f64) {
        // -0 を書かない。桁は 0.000001 mm まで
        let v = if v.abs() < 5e-10 { 0.0 } else { v };
        self.g(code, format_args!("{v:.9}"));
    }
    fn next(&mut self) -> String {
        self.handle += 1;
        format!("{:X}", self.handle)
    }
    fn table(&mut self, name: &str, handle: &str, count: usize) {
        self.g(0, "TABLE");
        self.g(2, name);
        self.g(5, handle);
        self.g(330, 0);
        self.g(100, "AcDbSymbolTable");
        self.g(70, count);
    }
    fn record(&mut self, kind: &str, owner: &str, class: &str, name: &str) -> String {
        let h = self.next();
        self.g(0, kind);
        self.g(if kind == "DIMSTYLE" { 105 } else { 5 }, &h);
        self.g(330, owner);
        self.g(100, "AcDbSymbolTableRecord");
        self.g(100, class);
        self.g(2, name);
        h
    }
}

/// 線を書くレイヤーと色。
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub layer: String,
    /// レイヤーの色
    pub color: i32,
    /// 線の 1 本ずつに書く色。None ならレイヤーの色に従う
    pub fixed: Option<i32>,
}

/// 設定に左右されない、決まった名前のレイヤーで書く。登録パターンに使う。
pub fn write(shapes: &[(Layer, Path)]) -> String {
    let list: Vec<Shape> = shapes.iter().map(|(l, p)| (*l, p.clone(), None)).collect();
    write_with(&list, &Rule::default())
}

/// 設定の「線の分け方」に従って書く。
pub fn write_with(shapes: &[Shape], rule: &Rule) -> String {
    let list: Vec<_> = shapes
        .iter()
        .map(|(l, p, n)| (rule.style(*l, n.as_deref()), p.clone()))
        .collect();
    write_styled(&list)
}

/// DXF 2000 のファイルの中身にする。日本語のレイヤー名があれば Shift_JIS で書く。
pub fn encode(text: &str) -> Vec<u8> {
    encoding_rs::SHIFT_JIS.encode(text).0.into_owned()
}

/// 改行などを _ にする。DXF は 1 行に 1 つの値なので、改行が混ざると続きが命令として読まれる。
fn plain(name: &str) -> String {
    name.replace(char::is_control, "_")
}

/// Shift_JIS に無い文字を、DXF の決まりの書き方 (\U+XXXX) にする。
fn escaped(name: &str) -> String {
    let mut out = String::new();
    for c in plain(name).chars() {
        let mut b = [0; 4];
        if encoding_rs::SHIFT_JIS.encode(c.encode_utf8(&mut b)).2 {
            let mut u = [0; 2];
            for u in c.encode_utf16(&mut u) {
                let _ = write!(out, "\\U+{u:04X}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `\U+XXXX` を文字に戻す。
fn unescaped(name: &str) -> String {
    let mut out: Vec<u16> = Vec::new();
    let mut rest = name;
    while let Some(i) = rest.find("\\U+") {
        out.extend(rest[..i].encode_utf16());
        rest = &rest[i + 3..];
        match rest.get(..4).and_then(|h| u16::from_str_radix(h, 16).ok()) {
            Some(u) => {
                out.push(u);
                rest = &rest[4..];
            }
            None => out.extend("\\U+".encode_utf16()),
        }
    }
    out.extend(rest.encode_utf16());
    plain(&String::from_utf16_lossy(&out))
}

/// ファイルの文字コードを決めて読む。UTF-8 でなければ、欧文と書いてあるとき以外は Shift_JIS とみなす。
fn decode(bytes: &[u8]) -> String {
    if let Ok(t) = std::str::from_utf8(bytes) {
        return t.into();
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    let latin = head.contains("ANSI_1252");
    let code = if latin {
        encoding_rs::WINDOWS_1252
    } else {
        encoding_rs::SHIFT_JIS
    };
    code.decode_without_bom_handling(bytes).0.into_owned()
}

/// 図形を DXF 2000 の文字列にする。円は CIRCLE、1 本の線は LINE か ARC、ほかは折れ線 (円弧つき) になる。
pub fn write_styled(shapes: &[(Style, Path)]) -> String {
    let mut o = Out {
        s: String::new(),
        handle: 0x100,
    };
    let b = shapes
        .iter()
        .filter_map(|(_, p)| p.bounds())
        .reduce(Rect::union)
        .unwrap_or(Rect::new(pt(0.0, 0.0), pt(100.0, 100.0)));
    let plain = shapes.iter().all(|s| s.0.layer.is_ascii());
    let page = if plain { "ANSI_1252" } else { "ANSI_932" };
    o.g(0, "SECTION");
    o.g(2, "HEADER");
    for (name, code, value) in [
        ("$ACADVER", 1, "AC1015"),
        ("$DWGCODEPAGE", 3, page),
        ("$HANDSEED", 5, "FFFFF"),
        ("$INSUNITS", 70, "4"),
        ("$MEASUREMENT", 70, "1"),
        ("$LUNITS", 70, "2"),
    ] {
        o.g(9, name);
        o.g(code, value);
    }
    for (name, p) in [
        ("$INSBASE", pt(0.0, 0.0)),
        ("$EXTMIN", b.min),
        ("$EXTMAX", b.max),
    ] {
        o.g(9, name);
        o.f(10, p.x);
        o.f(20, p.y);
        o.f(30, 0.0);
    }
    o.g(0, "ENDSEC");
    o.g(0, "SECTION");
    o.g(2, "CLASSES");
    o.g(0, "ENDSEC");

    o.g(0, "SECTION");
    o.g(2, "TABLES");
    o.table("VPORT", "8", 1);
    o.record("VPORT", "8", "AcDbViewportTableRecord", "*ACTIVE");
    o.g(70, 0);
    let c = b.center();
    for (code, v) in [
        (10, 0.0),
        (20, 0.0),
        (11, 1.0),
        (21, 1.0),
        (12, c.x),
        (22, c.y),
        (13, 0.0),
        (23, 0.0),
        (14, 10.0),
        (24, 10.0),
        (15, 10.0),
        (25, 10.0),
        (16, 0.0),
        (26, 0.0),
        (36, 1.0),
        (17, 0.0),
        (27, 0.0),
        (37, 0.0),
        (40, b.h().max(b.w() * 0.75).max(1.0) * 1.1),
        (41, 1.5),
        (42, 50.0),
        (43, 0.0),
        (44, 0.0),
        (50, 0.0),
        (51, 0.0),
    ] {
        o.f(code, v);
    }
    for (code, v) in [
        (71, 0),
        (72, 1000),
        (73, 1),
        (74, 3),
        (75, 0),
        (76, 0),
        (77, 0),
        (78, 0),
    ] {
        o.g(code, v);
    }
    o.g(0, "ENDTAB");
    o.table("LTYPE", "5", 3);
    for name in ["ByBlock", "ByLayer", "Continuous"] {
        o.record("LTYPE", "5", "AcDbLinetypeTableRecord", name);
        o.g(70, 0);
        o.g(
            3,
            if name == "Continuous" {
                "Solid line"
            } else {
                ""
            },
        );
        o.g(72, 65);
        o.g(73, 0);
        o.f(40, 0.0);
    }
    o.g(0, "ENDTAB");
    // 使っているレイヤーだけを書く
    let mut layers = vec![("0", 7)];
    for (s, _) in shapes {
        if !layers.iter().any(|l| l.0.eq_ignore_ascii_case(&s.layer)) {
            layers.push((&s.layer, s.color));
        }
    }
    o.table("LAYER", "2", layers.len());
    for (name, color) in layers {
        o.record("LAYER", "2", "AcDbLayerTableRecord", &escaped(name));
        o.g(70, 0);
        o.g(62, color);
        o.g(6, "Continuous");
        o.g(370, -3);
        o.g(390, "F");
    }
    o.g(0, "ENDTAB");
    o.table("STYLE", "3", 1);
    o.record("STYLE", "3", "AcDbTextStyleTableRecord", "Standard");
    o.g(70, 0);
    o.f(40, 0.0);
    o.f(41, 1.0);
    o.f(50, 0.0);
    o.g(71, 0);
    o.f(42, 2.5);
    o.g(3, "txt");
    o.g(4, "");
    o.g(0, "ENDTAB");
    o.table("VIEW", "6", 0);
    o.g(0, "ENDTAB");
    o.table("UCS", "7", 0);
    o.g(0, "ENDTAB");
    o.table("APPID", "9", 1);
    o.record("APPID", "9", "AcDbRegAppTableRecord", "ACAD");
    o.g(70, 0);
    o.g(0, "ENDTAB");
    o.table("DIMSTYLE", "A", 1);
    o.g(100, "AcDbDimStyleTable");
    o.record("DIMSTYLE", "A", "AcDbDimStyleTableRecord", "Standard");
    o.g(70, 0);
    o.g(0, "ENDTAB");
    o.table("BLOCK_RECORD", "1", 2);
    let model = o.record("BLOCK_RECORD", "1", "AcDbBlockTableRecord", "*Model_Space");
    o.g(340, 0);
    let paper = o.record("BLOCK_RECORD", "1", "AcDbBlockTableRecord", "*Paper_Space");
    o.g(340, 0);
    o.g(0, "ENDTAB");
    o.g(0, "ENDSEC");

    o.g(0, "SECTION");
    o.g(2, "BLOCKS");
    for (name, owner) in [("*Model_Space", &model), ("*Paper_Space", &paper)] {
        for (kind, class) in [("BLOCK", "AcDbBlockBegin"), ("ENDBLK", "AcDbBlockEnd")] {
            let h = o.next();
            o.g(0, kind);
            o.g(5, h);
            o.g(330, owner);
            o.g(100, "AcDbEntity");
            if owner == &paper {
                o.g(67, 1);
            }
            o.g(8, "0");
            o.g(100, class);
            if kind == "BLOCK" {
                o.g(2, name);
                o.g(70, 0);
                for code in [10, 20, 30] {
                    o.f(code, 0.0);
                }
                o.g(3, name);
                o.g(1, "");
            }
        }
    }
    o.g(0, "ENDSEC");

    o.g(0, "SECTION");
    o.g(2, "ENTITIES");
    for (style, path) in shapes {
        entity(&mut o, style, path, &model);
    }
    o.g(0, "ENDSEC");

    o.g(0, "SECTION");
    o.g(2, "OBJECTS");
    let (root, group) = ("C", "D");
    o.g(0, "DICTIONARY");
    o.g(5, root);
    o.g(330, 0);
    o.g(100, "AcDbDictionary");
    o.g(281, 1);
    o.g(3, "ACAD_GROUP");
    o.g(350, group);
    o.g(3, "ACAD_PLOTSTYLENAME");
    o.g(350, "E");
    o.g(0, "DICTIONARY");
    o.g(5, group);
    o.g(330, root);
    o.g(100, "AcDbDictionary");
    o.g(281, 1);
    o.g(0, "ACDBDICTIONARYWDFLT");
    o.g(5, "E");
    o.g(330, root);
    o.g(100, "AcDbDictionary");
    o.g(281, 1);
    o.g(3, "Normal");
    o.g(350, "F");
    o.g(100, "AcDbDictionaryWithDefault");
    o.g(340, "F");
    o.g(0, "ACDBPLACEHOLDER");
    o.g(5, "F");
    o.g(330, "E");
    o.g(0, "ENDSEC");
    o.g(0, "EOF");
    o.s
}

fn entity(o: &mut Out, style: &Style, path: &Path, owner: &str) {
    if path.v.len() < 2 {
        return;
    }
    let head = |o: &mut Out, kind: &str, class: &str| {
        let h = o.next();
        o.g(0, kind);
        o.g(5, h);
        o.g(330, owner);
        o.g(100, "AcDbEntity");
        o.g(8, escaped(&style.layer));
        if let Some(c) = style.fixed {
            o.g(62, c);
        }
        o.g(100, class);
    };
    let xy = |o: &mut Out, code: i32, p: Pt| {
        o.f(code, p.x);
        o.f(code + 10, p.y);
        o.f(code + 20, 0.0);
    };
    if let Some((c, r)) = path.as_circle(1e-3) {
        head(o, "CIRCLE", "AcDbCircle");
        xy(o, 10, c);
        o.f(40, r);
        return;
    }
    if !path.closed && path.v.len() == 2 {
        let s = path.segs().next().expect("2 点ある");
        match s.arc() {
            None => {
                head(o, "LINE", "AcDbLine");
                xy(o, 10, s.a);
                xy(o, 11, s.b);
            }
            Some(a) => {
                head(o, "ARC", "AcDbCircle");
                xy(o, 10, a.c);
                o.f(40, a.r);
                o.g(100, "AcDbArc");
                // DXF の円弧は、いつも左回り
                let (from, to) = if a.sweep > 0.0 {
                    (a.start, a.start + a.sweep)
                } else {
                    (a.start + a.sweep, a.start)
                };
                o.f(50, from.rem_euclid(TAU).to_degrees());
                o.f(51, to.rem_euclid(TAU).to_degrees());
            }
        }
        return;
    }
    head(o, "LWPOLYLINE", "AcDbPolyline");
    o.g(90, path.v.len());
    o.g(70, path.closed as i32);
    o.f(43, 0.0);
    for v in &path.v {
        o.f(10, v.p.x);
        o.f(20, v.p.y);
        if v.bulge != 0.0 {
            o.f(42, v.bulge);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DxfError {
    /// 単位の情報がない。使う人に選んでもらう
    NoUnit,
    Broken(String),
}

#[derive(Clone, Debug, Default)]
pub struct Imported {
    /// mm。上が y の正の向き
    pub paths: Vec<Path>,
    /// `paths` と同じ順の、レイヤー名。端どうしをつないで 1 本にした線は空
    pub layers: Vec<String>,
    /// 読めなかった図形の種類と数
    pub skipped: Vec<(String, usize)>,
}

/// 読んだままの線 1 本。
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// mm。上が y の正の向き
    pub path: Path,
    pub layer: String,
    /// 色番号。レイヤーやブロックに従う線は、その色
    pub color: i32,
}

/// 端どうしをつなぐ前の、読んだままの図面。
#[derive(Clone, Debug, Default)]
pub struct Drawing {
    pub found: Vec<Found>,
    /// 読めなかった図形の種類と数
    pub skipped: Vec<(String, usize)>,
}

type Groups = Vec<(i32, String)>;

struct Raw {
    kind: String,
    g: Groups,
    /// POLYLINE の頂点
    vertices: Vec<Groups>,
    /// 読む手間。頂点の中身も含めた項目の数
    size: usize,
}

impl Raw {
    fn text(&self, code: i32) -> Option<&str> {
        self.g.iter().find(|g| g.0 == code).map(|g| g.1.as_str())
    }
    fn f(&self, code: i32) -> f64 {
        num(&self.g, code).unwrap_or(0.0)
    }
    fn p(&self, code: i32) -> Pt {
        pt(self.f(code), self.f(code + 10))
    }
}

fn num(g: &Groups, code: i32) -> Option<f64> {
    g.iter()
        .find(|g| g.0 == code)
        .and_then(|g| g.1.parse().ok())
}

fn unit_mm(code: i32) -> Option<f64> {
    Some(match code {
        1 => 25.4,
        2 => 304.8,
        4 => 1.0,
        5 => 10.0,
        6 => 1000.0,
        8 => 25.4e-6,
        9 => 0.0254,
        10 => 914.4,
        13 => 0.001,
        14 => 100.0,
        _ => return None,
    })
}

/// 読んで、端のつながる線を 1 本にする。
pub fn read(bytes: &[u8], unit: Option<f64>) -> Result<Imported, DxfError> {
    let d = parse(bytes, unit)?;
    // join は、初めから閉じた線を順番どおりに先へ置き、つないだ線を後ろに足す
    let mut layers: Vec<String> = Vec::new();
    // つないだ線のレイヤーは、始点が同じ元の線から引き継ぐ (つないでも点は動かない)
    let at = |p: Pt| (p.x.to_bits(), p.y.to_bits());
    let mut ends: std::collections::HashMap<(u64, u64), String> = Default::default();
    for f in &d.found {
        if f.path.closed {
            layers.push(f.layer.clone());
        } else {
            for v in [f.path.v.first(), f.path.v.last()].into_iter().flatten() {
                ends.insert(at(v.p), f.layer.clone());
            }
        }
    }
    let paths = join(d.found.into_iter().map(|f| f.path).collect(), 0.02);
    let more: Vec<String> = paths
        .iter()
        .skip(layers.len())
        .map(|p| ends.get(&at(p.v[0].p)).cloned().unwrap_or_default())
        .collect();
    layers.extend(more);
    Ok(Imported {
        paths,
        layers,
        skipped: d.skipped,
    })
}

/// `unit` は 1 単位の長さ (mm)。None ならファイルの情報を使い、無ければ `NoUnit` を返す。
pub fn parse(bytes: &[u8], unit: Option<f64>) -> Result<Drawing, DxfError> {
    let broken = |m: &str| DxfError::Broken(m.into());
    if bytes.starts_with(b"AutoCAD Binary DXF") {
        return Err(broken(
            "バイナリ形式の DXF は読めません。文字 (ASCII) 形式で保存し直してください。",
        ));
    }
    if bytes.starts_with(b"AC10") {
        return Err(broken(
            "DWG ファイルです。CAD で DXF 形式に保存し直してください。",
        ));
    }
    let text = decode(bytes);
    let mut lines = text.lines();
    let mut groups: Groups = Vec::new();
    while let (Some(c), Some(v)) = (lines.next(), lines.next()) {
        let code = c.trim().trim_start_matches('\u{feff}').parse();
        let code = code
            .map_err(|_| broken("DXF の形式が壊れています。元のソフトで保存し直してください。"))?;
        let v = v.trim();
        groups.push((
            code,
            if v.contains("\\U+") {
                unescaped(v)
            } else {
                v.to_string()
            },
        ));
    }
    if !groups.iter().any(|g| g.0 == 0 && g.1 == "SECTION") {
        return Err(broken("DXF ファイルではないか、中身が壊れています。"));
    }
    let header = |name: &str| {
        let i = groups.iter().position(|g| g.0 == 9 && g.1 == name)?;
        groups.get(i + 1).map(|g| g.1.as_str())
    };
    let unit = unit
        .or_else(|| unit_mm(header("$INSUNITS")?.parse().ok()?))
        .ok_or(DxfError::NoUnit)?;

    // 0 番ごとに区切り、BLOCKS と ENTITIES に分ける
    let mut section = String::new();
    let mut blocks: BTreeMap<String, (Pt, Vec<Raw>)> = BTreeMap::new();
    let mut block: Option<String> = None;
    let mut entities: Vec<Raw> = Vec::new();
    let mut colors: BTreeMap<String, i32> = BTreeMap::new();
    let mut i = 0;
    while i < groups.len() {
        let end = groups[i + 1..]
            .iter()
            .position(|g| g.0 == 0)
            .map_or(groups.len(), |k| i + 1 + k);
        let raw = Raw {
            kind: groups[i].1.clone(),
            g: groups[i + 1..end].to_vec(),
            vertices: vec![],
            size: end - i,
        };
        i = end;
        match (raw.kind.as_str(), section.as_str()) {
            ("SECTION", _) => section = raw.text(2).unwrap_or_default().to_string(),
            ("ENDSEC" | "EOF", _) => section.clear(),
            ("LAYER", "TABLES") => {
                // 負の色は、消してあるレイヤー
                let color = raw.text(62).and_then(|c| c.parse::<i32>().ok());
                let name = raw.text(2).unwrap_or_default().to_lowercase();
                colors.insert(name, color.map_or(7, |c| c.saturating_abs()));
            }
            ("BLOCK", "BLOCKS") => {
                let name = raw.text(2).unwrap_or_default().to_string();
                blocks.insert(name.clone(), (raw.p(10), Vec::new()));
                block = Some(name);
            }
            ("ENDBLK", "BLOCKS") => block = None,
            (_, "BLOCKS" | "ENTITIES") => {
                let list = match &block {
                    Some(b) => &mut blocks.get_mut(b).expect("登録済み").1,
                    None => &mut entities,
                };
                match raw.kind.as_str() {
                    "VERTEX" => {
                        if let Some(p) = list.last_mut().filter(|p| p.kind == "POLYLINE") {
                            p.size += raw.size;
                            p.vertices.push(raw.g);
                        }
                    }
                    "SEQEND" => {}
                    _ => list.push(raw),
                }
            }
            _ => {}
        }
    }
    let mut r = Reader {
        blocks: &blocks,
        colors: &colors,
        tol: 0.004,
        out: Vec::new(),
        layer: String::new(),
        color: 7,
        block: ("0".into(), 7),
        skipped: BTreeMap::new(),
        visits: 0,
        points: 0,
    };
    r.all(&entities, &Affine::scale(unit, unit), 0);
    if r.full() {
        return Err(broken(
            "図形が多すぎて読めません。必要な部分だけを別の DXF に保存してください。",
        ));
    }
    Ok(Drawing {
        found: r.out,
        skipped: r
            .skipped
            .into_iter()
            .map(|(k, n)| (japanese(&k), n))
            .collect(),
    })
}

const MAX_ENTITIES: usize = 200_000;
/// 読めない図形や空のブロックも含めて、たどる数の上限。ブロックがブロックを何重にも並べると、
/// 小さなファイルでも数が爆発する
const MAX_VISITS: usize = 2_000_000;
/// 書き写す点の数の上限。点の多い線を、ブロックで何度も並べたときのため
const MAX_POINTS: usize = 10_000_000;

fn japanese(kind: &str) -> String {
    let name = match kind {
        "TEXT" | "MTEXT" | "ATTRIB" | "ATTDEF" => "文字",
        "DIMENSION" => "寸法",
        "HATCH" => "ハッチング",
        "POINT" => "点",
        "LEADER" | "MULTILEADER" => "引出線",
        "IMAGE" => "画像",
        "SOLID" | "TRACE" => "塗りつぶし",
        "3DSOLID" | "3DFACE" | "REGION" | "BODY" | "SURFACE" | "MESH" => "立体",
        "RAY" | "XLINE" => "無限に続く線",
        "SPLINE" => "形の情報が足りない自由曲線",
        "INSERT" => "中身のないブロック",
        "POLYLINE" => "立体の折れ線",
        other => return format!("その他 ({other})"),
    };
    name.into()
}

struct Reader<'a> {
    blocks: &'a BTreeMap<String, (Pt, Vec<Raw>)>,
    /// レイヤーの色 (名前は小文字)
    colors: &'a BTreeMap<String, i32>,
    /// 曲線を細かく分けるときのずれ (mm)
    tol: f64,
    out: Vec<Found>,
    /// いま読んでいる図形のレイヤー名と色
    layer: String,
    color: i32,
    /// いま開いているブロックを置いた図形の、レイヤー名と色
    block: (String, i32),
    skipped: BTreeMap<String, usize>,
    visits: usize,
    points: usize,
}

impl Reader<'_> {
    fn skip(&mut self, kind: &str) {
        *self.skipped.entry(kind.into()).or_default() += 1;
    }

    fn full(&self) -> bool {
        self.out.len() > MAX_ENTITIES || self.visits > MAX_VISITS || self.points > MAX_POINTS
    }

    fn all(&mut self, list: &[Raw], m: &Affine, depth: usize) {
        for e in list {
            self.visits += 1;
            // 読み取る手間の分を、読む前に数える。後で読めないと分かる図形も、読むのに時間はかかる
            self.points += e.size / 4;
            if self.full() {
                return;
            }
            // 用紙側の図形は、枠や表題なので読まない
            if depth == 0 && e.text(67) == Some("1") {
                continue;
            }
            self.one(e, m, depth);
        }
    }

    fn push(&mut self, path: Path) {
        self.out.push(Found {
            path,
            layer: self.layer.clone(),
            color: self.color,
        });
    }

    fn one(&mut self, e: &Raw, m: &Affine, depth: usize) {
        self.layer = match e.text(8).unwrap_or_default() {
            // ブロックの中のレイヤー 0 は、ブロックを置いたレイヤーに従う
            "0" if depth > 0 => self.block.0.clone(),
            l => l.to_string(),
        };
        self.color = match e.text(62).and_then(|c| c.parse::<i32>().ok()) {
            Some(0) => self.block.1,
            Some(c) if c.saturating_abs() < 256 => c.abs(),
            _ => {
                let name = self.layer.to_lowercase();
                self.colors.get(&name).copied().unwrap_or(7)
            }
        };
        let mirrored = e.f(230) < -0.5;
        // 裏返した面に描かれた図形は、左右を戻す
        let ocs = if mirrored {
            Affine::scale(-1.0, 1.0).then(m)
        } else {
            *m
        };
        let add = |s: &mut Self, p: Path, m: &Affine| {
            let real = |v: &Vertex| v.p.x.is_finite() && v.p.y.is_finite() && v.bulge.is_finite();
            if p.v.len() < 2 || !p.v.iter().all(real) {
                return;
            }
            // 縦横の倍率が違うと、円弧 1 本が何千もの点になる。作る前に数える
            s.points = s.points.saturating_add(p.transform_cost(m, s.tol * 2.0));
            if !s.full() {
                s.push(p.transform(m, s.tol * 2.0));
            }
        };
        match e.kind.as_str() {
            "LINE" => add(self, Path::poly([e.p(10), e.p(11)], false), m),
            "CIRCLE" => add(self, Path::circle(e.p(10), e.f(40)), &ocs),
            "ARC" => {
                let (from, to) = (e.f(50).to_radians(), e.f(51).to_radians());
                let mut sweep = (to - from).rem_euclid(TAU);
                if sweep < 1e-9 {
                    sweep = TAU;
                }
                let at = |t: f64| {
                    e.p(10) + pt((from + sweep * t).cos(), (from + sweep * t).sin()) * e.f(40)
                };
                let bulge = (sweep / 8.0).tan();
                let v = vec![
                    Vertex { p: at(0.0), bulge },
                    Vertex { p: at(0.5), bulge },
                    Vertex {
                        p: at(1.0),
                        bulge: 0.0,
                    },
                ];
                add(self, Path { v, closed: false }, &ocs);
            }
            "LWPOLYLINE" => {
                let mut v: Vec<Vertex> = Vec::new();
                for (code, value) in &e.g {
                    let n = value.parse::<f64>().unwrap_or(0.0);
                    match (code, v.last_mut()) {
                        (10, _) => v.push(Vertex {
                            p: pt(n, 0.0),
                            bulge: 0.0,
                        }),
                        (20, Some(l)) => l.p.y = n,
                        (42, Some(l)) => l.bulge = n,
                        _ => {}
                    }
                }
                add(
                    self,
                    Path {
                        v,
                        closed: e.f(70) as i32 & 1 == 1,
                    },
                    &ocs,
                );
            }
            "POLYLINE" if e.f(70) as i32 & (16 | 64) == 0 => {
                let v = e
                    .vertices
                    .iter()
                    // 曲線の制御点は、線の上の点ではない
                    .filter(|g| num(g, 70).unwrap_or(0.0) as i32 & 16 == 0)
                    .map(|g| Vertex {
                        p: pt(num(g, 10).unwrap_or(0.0), num(g, 20).unwrap_or(0.0)),
                        bulge: num(g, 42).unwrap_or(0.0),
                    })
                    .collect();
                add(
                    self,
                    Path {
                        v,
                        closed: e.f(70) as i32 & 1 == 1,
                    },
                    &ocs,
                );
            }
            "ELLIPSE" => {
                let (c, major) = (e.p(10), e.p(11));
                let side = if mirrored { -1.0 } else { 1.0 };
                let minor = pt(-major.y, major.x) * (e.f(40) * side);
                let (from, mut to) = (e.f(41), num(&e.g, 42).unwrap_or(TAU));
                if to <= from {
                    to += TAU;
                }
                let closed = (to - from - TAU).abs() < 1e-6;
                self.curve(
                    |t| c + major * t.cos() + minor * t.sin(),
                    &[from, to],
                    closed,
                    m,
                );
            }
            "SPLINE" => match Spline::new(e) {
                Some(s) => {
                    let closed = s.at(s.spans[0]).dist(s.at(s.spans[s.spans.len() - 1])) < 1e-9;
                    let spans = s.spans.clone();
                    self.curve(|t| s.at(t), &spans, closed, m);
                }
                None => self.skip("SPLINE"),
            },
            "INSERT" => {
                let Some((base, list)) = e.text(2).and_then(|n| self.blocks.get(n)) else {
                    return self.skip("INSERT");
                };
                if depth > 12 {
                    return self.skip("INSERT");
                }
                let or = |code, d: f64| num(&e.g, code).unwrap_or(d);
                let (nx, ny) = (
                    or(70, 1.0).clamp(1.0, 500.0) as usize,
                    or(71, 1.0).clamp(1.0, 500.0) as usize,
                );
                // 並べる数だけ読み直さないように、先に 1 回だけ読む
                let (dx, dy) = (or(44, 0.0), or(45, 0.0));
                let before =
                    Affine::translate(*base * -1.0).then(&Affine::scale(or(41, 1.0), or(42, 1.0)));
                let after = Affine::rotate(e.f(50).to_radians())
                    .then(&Affine::translate(e.p(10)))
                    .then(&ocs);
                let mine = (self.layer.clone(), self.color);
                let outer = std::mem::replace(&mut self.block, mine);
                for k in 0..nx * ny {
                    self.visits += 1;
                    if self.full() {
                        break;
                    }
                    let step = pt((k % nx) as f64 * dx, (k / nx) as f64 * dy);
                    let place = before.then(&Affine::translate(step)).then(&after);
                    // 倍率に数でない値や、とほうもない値が入っている
                    let p = &place;
                    if ![p.a, p.b, p.c, p.d, p.e, p.f]
                        .iter()
                        .all(|v| v.abs() < 1e12)
                    {
                        self.skip("INSERT");
                        break;
                    }
                    self.all(list, &place, depth + 1);
                }
                self.block = outer;
            }
            "VIEWPORT" => {}
            kind => self.skip(kind),
        }
    }

    fn curve(&mut self, f: impl Fn(f64) -> Pt, spans: &[f64], closed: bool, m: &Affine) {
        let g = |t: f64| m.apply(f(t));
        let mut p = vec![g(spans[0])];
        for w in spans.windows(2) {
            let before = p.len();
            sample(&g, w[0], w[1], self.tol * 0.2, &mut p);
            // 区間が多いと 1 本でも膨らむので、毎回確かめる
            self.points += 1 + p.len() - before;
            if self.full() {
                return;
            }
        }
        if p.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            let path = fit(&p, closed, self.tol * 0.8);
            if path.v.len() > 1 {
                self.push(path);
            }
        }
    }
}

/// 曲線を、隣の点との間のずれが `tol` 以下になるまで細かく分ける。始点は含めない。
pub fn sample(f: &impl Fn(f64) -> Pt, t0: f64, t1: f64, tol: f64, out: &mut Vec<Pt>) {
    fn go(
        f: &impl Fn(f64) -> Pt,
        a: (f64, Pt),
        b: (f64, Pt),
        tol: f64,
        depth: u32,
        out: &mut Vec<Pt>,
    ) {
        let t = (a.0 + b.0) / 2.0;
        let m = (t, f(t));
        let flat = Path::poly([a.1, b.1], false).dist(m.1) <= tol;
        if (flat && depth >= 3) || depth >= 16 {
            out.push(b.1);
        } else {
            go(f, a, m, tol, depth + 1, out);
            go(f, m, b, tol, depth + 1, out);
        }
    }
    go(f, (t0, f(t0)), (t1, f(t1)), tol, 0, out);
}

struct Spline {
    degree: usize,
    knots: Vec<f64>,
    /// (点 × 重み, 重み)
    ctrl: Vec<(Pt, f64)>,
    spans: Vec<f64>,
}

impl Spline {
    fn new(e: &Raw) -> Option<Spline> {
        let all = |code: i32| -> Vec<f64> {
            e.g.iter()
                .filter(|g| g.0 == code)
                .filter_map(|g| g.1.parse().ok())
                .collect()
        };
        let (x, y, w, knots) = (all(10), all(20), all(41), all(40));
        let degree = e.f(71) as usize;
        // CAD が使うのは 3 次か 5 次。極端に高い次数は、点 1 つの計算に時間がかかる
        if degree == 0
            || degree > 25
            || x.len() != y.len()
            || x.len() <= degree
            || knots.len() != x.len() + degree + 1
        {
            return None;
        }
        if knots.windows(2).any(|k| k[0] > k[1]) {
            return None;
        }
        let ctrl = x
            .iter()
            .zip(&y)
            .enumerate()
            .map(|(i, (x, y))| {
                let w = w.get(i).copied().unwrap_or(1.0);
                (pt(*x, *y) * w, w)
            })
            .collect::<Vec<_>>();
        let mut spans = knots[degree..=ctrl.len()].to_vec();
        spans.dedup();
        (spans.len() > 1).then_some(Spline {
            degree,
            knots,
            ctrl,
            spans,
        })
    }
    fn at(&self, t: f64) -> Pt {
        let (p, k) = (self.degree, &self.knots);
        let i = k
            .partition_point(|x| *x <= t)
            .saturating_sub(1)
            .clamp(p, self.ctrl.len() - 1);
        let mut d: Vec<(Pt, f64)> = self.ctrl[i - p..=i].to_vec();
        for r in 1..=p {
            for j in (r..=p).rev() {
                let (a, b) = (k[i - p + j], k[i + 1 + j - r]);
                let u = if b > a { (t - a) / (b - a) } else { 0.0 };
                d[j] = (
                    d[j - 1].0.lerp(d[j].0, u),
                    d[j - 1].1 + (d[j].1 - d[j - 1].1) * u,
                );
            }
        }
        d[p].0 * (1.0 / d[p].1)
    }
}

/// 端が `tol` 以内でつながる開いた線を、1 本につなぐ。
pub fn join(paths: Vec<Path>, tol: f64) -> Vec<Path> {
    let (mut done, open): (Vec<Path>, Vec<Path>) = paths.into_iter().partition(|p| p.closed);
    done.extend(join_open(open, tol).into_iter().map(|l| l.0));
    done
}

/// 開いた線をつなぐ。2 つめは、使った元の線の番号。
pub(crate) fn join_open(open: Vec<Path>, tol: f64) -> Vec<(Path, Vec<usize>)> {
    let mut done = Vec::new();
    let key = |p: Pt| {
        (
            (p.x / tol / 2.0).floor() as i64,
            (p.y / tol / 2.0).floor() as i64,
        )
    };
    let mut ends: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
    for (i, p) in open.iter().enumerate() {
        for e in [p.v[0].p, p.v[p.v.len() - 1].p] {
            ends.entry(key(e)).or_default().push(i);
        }
    }
    let mut open: Vec<Option<Path>> = open.into_iter().map(Some).collect();
    let find = |open: &[Option<Path>], at: Pt, dir: Pt| {
        let (kx, ky) = key(at);
        let mut best: Option<(f64, usize, bool)> = None;
        for c in (-1..=1).flat_map(|x| (-1..=1).map(move |y| (kx + x, ky + y))) {
            for &i in ends.get(&c).map_or(&[][..], |v| v) {
                let Some(p) = &open[i] else { continue };
                let n = p.v.len();
                for (end, next, rev) in [
                    (p.v[0].p, p.segs().next().map(|s| s.at(0.05)), false),
                    (p.v[n - 1].p, p.segs().last().map(|s| s.at(0.95)), true),
                ] {
                    if end.dist(at) <= tol {
                        // 枝分かれでは、まっすぐ続くほうを選ぶ
                        let turn = next.map_or(-1.0, |q| (q - end).unit().dot(dir));
                        if best.is_none_or(|b| turn > b.0) {
                            best = Some((turn, i, rev));
                        }
                    }
                }
            }
        }
        best
    };
    for i in 0..open.len() {
        let Some(mut path) = open[i].take() else {
            continue;
        };
        let mut from = vec![i];
        for _ in 0..2 {
            loop {
                let (first, last) = (path.v[0].p, path.v[path.v.len() - 1].p);
                if path.v.len() > 2 && first.dist(last) <= tol {
                    break;
                }
                let dir = path
                    .segs()
                    .last()
                    .map_or(pt(0.0, 0.0), |s| (last - s.at(0.95)).unit());
                let Some((_, k, rev)) = find(&open, last, dir) else {
                    break;
                };
                from.push(k);
                let next = open[k].take().expect("残っている線");
                let next = if rev { next.reversed() } else { next };
                path.v.pop();
                path.v.extend(next.v);
            }
            let (first, last) = (path.v[0].p, path.v[path.v.len() - 1].p);
            if path.v.len() > 2 && first.dist(last) <= tol {
                path.v.pop();
                path.closed = true;
                break;
            }
            path = path.reversed();
        }
        done.push((path, from));
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_rect() -> Path {
        let b = (std::f64::consts::PI / 8.0).tan();
        let v = [
            (10.0, 0.0, 0.0),
            (90.0, 0.0, b),
            (100.0, 10.0, 0.0),
            (100.0, 50.0, b),
            (90.0, 60.0, 0.0),
            (10.0, 60.0, b),
            (0.0, 50.0, 0.0),
            (0.0, 10.0, b),
        ];
        Path {
            v: v.map(|(x, y, bulge)| Vertex { p: pt(x, y), bulge })
                .to_vec(),
            closed: true,
        }
    }

    fn entities(body: &str, units: &str) -> Vec<u8> {
        let head = if units.is_empty() {
            String::new()
        } else {
            format!("0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n{units}\n0\nENDSEC\n")
        };
        format!("{head}{body}0\nEOF\n").into_bytes()
    }

    #[test]
    fn 書いた_dxf_を読み直すと_同じ形になる() {
        // T20 の前半
        let shapes = [
            (Layer::Outer, round_rect()),
            (Layer::Hole, Path::circle(pt(50.0, 30.0), 12.5)),
            (Layer::Mark, Path::poly([pt(1.0, 2.0), pt(6.0, 2.0)], false)),
        ];
        let text = write(&shapes);
        assert!(text.contains("AC1015") && text.contains("CUT_OUTER"));
        let r = read(text.as_bytes(), None).unwrap();
        assert_eq!((r.paths.len(), r.skipped.len()), (3, 0));
        for (_, p) in &shapes {
            assert!(r.paths.iter().any(|q| {
                crate::fit::deviation(p, q) < 1e-6 && crate::fit::deviation(q, p) < 1e-6
            }));
        }
        // 自由曲線を使わない
        assert!(!text.contains("SPLINE") && !text.contains("ELLIPSE"));
    }

    #[test]
    fn 右回りの円弧も_同じ所を通る() {
        for bulge in [0.4, -0.4] {
            let p = Path {
                v: vec![
                    Vertex {
                        p: pt(0.0, 0.0),
                        bulge,
                    },
                    Vertex {
                        p: pt(10.0, 5.0),
                        bulge: 0.0,
                    },
                ],
                closed: false,
            };
            let r = read(write(&[(Layer::Outer, p.clone())]).as_bytes(), None).unwrap();
            assert!(crate::fit::deviation(&p, &r.paths[0]) < 1e-6, "{bulge}");
        }
    }

    #[test]
    fn インチの図形は_mm_に直る() {
        let body = "0\nSECTION\n2\nENTITIES\n0\nCIRCLE\n10\n1\n20\n2\n40\n0.5\n0\nENDSEC\n";
        let r = read(&entities(body, "1"), None).unwrap();
        let (c, radius) = r.paths[0].as_circle(1e-6).unwrap();
        assert!((radius - 12.7).abs() < 1e-9 && c.dist(pt(25.4, 50.8)) < 1e-9);
    }

    #[test]
    fn 単位がなければ尋ね_答えれば読める() {
        let body = "0\nSECTION\n2\nENTITIES\n0\nCIRCLE\n10\n0\n20\n0\n40\n5\n0\nENDSEC\n";
        for units in ["", "0"] {
            assert_eq!(
                read(&entities(body, units), None).unwrap_err(),
                DxfError::NoUnit
            );
        }
        assert_eq!(
            read(&entities(body, ""), Some(10.0)).unwrap().paths[0]
                .bounds()
                .unwrap()
                .w(),
            100.0
        );
    }

    #[test]
    fn ばらばらの線は_1_本の閉じた線になる() {
        let mut body = String::from("0\nSECTION\n2\nENTITIES\n");
        // 向きも順番もそろっていない四角
        for (a, b, c, d) in [(0, 0, 10, 0), (10, 5, 10, 0), (0, 5, 0, 0), (10, 5, 0, 5)] {
            body += &format!("0\nLINE\n10\n{a}\n20\n{b}\n11\n{c}\n21\n{d}\n");
        }
        body += "0\nENDSEC\n";
        let r = read(&entities(&body, "4"), None).unwrap();
        assert_eq!(r.paths.len(), 1);
        assert!(r.paths[0].closed && (r.paths[0].area().abs() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn だ円と自由曲線は_ずれ_0_01_以下の円弧になる() {
        // 半円を表す有理 2 次曲線 2 つ (重み √2/2)
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let mut body = String::from(
            "0\nSECTION\n2\nENTITIES\n0\nELLIPSE\n10\n0\n20\n0\n11\n500\n21\n0\n40\n0.5\n41\n0\n42\n6.283185307179586\n0\nSPLINE\n70\n4\n71\n2\n",
        );
        for k in [0, 0, 0, 1, 1, 2, 2, 2] {
            body += &format!("40\n{k}\n");
        }
        for (x, y, w) in [
            (900, 0, 1.0),
            (900, 900, w),
            (0, 900, 1.0),
            (-900, 900, w),
            (-900, 0, 1.0),
        ] {
            body += &format!("10\n{x}\n20\n{y}\n41\n{w}\n");
        }
        body += "0\nTEXT\n1\nabc\n0\nTEXT\n1\ndef\n0\nHATCH\n0\nENDSEC\n";
        let r = read(&entities(&body, "4"), None).unwrap();
        let (e, s) = (
            r.paths.iter().find(|p| p.closed).unwrap(),
            r.paths.iter().find(|p| !p.closed).unwrap(),
        );
        for i in 0..2000 {
            let a = i as f64 / 2000.0 * TAU;
            assert!(e.dist(pt(500.0 * a.cos(), 250.0 * a.sin())) < 0.01);
            assert!(s.dist(pt(900.0 * (a / 2.0).cos(), 900.0 * (a / 2.0).sin())) < 0.01);
        }
        assert!(
            e.v.len() < 200 && s.v.len() < 12,
            "{} {}",
            e.v.len(),
            s.v.len()
        );
        assert_eq!(
            r.skipped,
            [("ハッチング".to_string(), 1), ("文字".to_string(), 2)]
        );
    }

    #[test]
    fn ブロックは_倍率と回転と反転を掛けて展開する() {
        let body = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB1\n10\n1\n20\n0\n0\nLINE\n10\n1\n20\n0\n11\n3\n21\n0\n0\nENDBLK\n0\nENDSEC\n\
                    0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nB1\n10\n100\n20\n200\n41\n2\n42\n2\n50\n90\n0\nINSERT\n2\nNONE\n\
                    0\nARC\n10\n5\n20\n0\n40\n1\n50\n0\n51\n90\n230\n-1\n0\nENDSEC\n";
        let r = read(&entities(body, "4"), None).unwrap();
        let line = r.paths.iter().find(|p| p.v.len() == 2).unwrap();
        assert!(
            line.v[0].p.dist(pt(100.0, 200.0)) < 1e-9 && line.v[1].p.dist(pt(100.0, 204.0)) < 1e-9
        );
        // 裏返した面の円弧は x が負になる
        let arc = r.paths.iter().find(|p| p.v.len() == 3).unwrap();
        assert!(arc.v[0].p.dist(pt(-6.0, 0.0)) < 1e-9 && arc.v[2].p.dist(pt(-5.0, 1.0)) < 1e-9);
        assert_eq!(r.skipped, [("中身のないブロック".to_string(), 1)]);
    }

    #[test]
    fn 色とレイヤーは_レイヤーの表とブロックに従う() {
        let body = "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n0\nLAYER\n2\nCut\n62\n2\n0\nLAYER\n2\nOFF\n62\n-4\n0\nENDTAB\n0\nENDSEC\n\
                    0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB\n\
                    0\nCIRCLE\n8\n0\n62\n0\n40\n1\n0\nCIRCLE\n8\n0\n40\n2\n0\nCIRCLE\n8\nOFF\n40\n3\n0\nENDBLK\n0\nENDSEC\n\
                    0\nSECTION\n2\nENTITIES\n0\nCIRCLE\n8\nCUT\n40\n4\n0\nCIRCLE\n8\nCUT\n62\n256\n40\n5\n0\nCIRCLE\n8\nCUT\n62\n6\n40\n6\n\
                    0\nINSERT\n2\nB\n8\nCut\n62\n3\n0\nCIRCLE\n8\n0\n62\n0\n40\n7\n0\nENDSEC\n";
        let d = parse(&entities(body, "4"), None).unwrap();
        let mut got: Vec<_> = d
            .found
            .iter()
            .map(|f| {
                let r = f.path.bounds().unwrap().w() / 2.0;
                (r.round() as i32, f.layer.as_str(), f.color)
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                (1, "Cut", 3),
                (2, "Cut", 2),
                (3, "OFF", 4),
                (4, "CUT", 2),
                (5, "CUT", 2),
                (6, "CUT", 6),
                (7, "0", 7)
            ]
        );
    }

    #[test]
    fn 壊れたファイルは_落ちずに理由を返す() {
        for bad in [
            &b""[..],
            b"hello",
            b"AC1032\0\0",
            b"AutoCAD Binary DXF\r\n\x1a\0",
            b"0\nSECTION\nxx\nyy\n",
            &[0xff; 300],
        ] {
            assert!(matches!(read(bad, Some(1.0)), Err(DxfError::Broken(_))));
        }
        // 自分自身を呼ぶブロック
        let body = "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nA\n0\nINSERT\n2\nA\n0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nA\n0\nENDSEC\n";
        read(&entities(body, "4"), None).unwrap();
    }

    #[test]
    fn 細工した曲線は_点が膨らむ前に断る() {
        let t = std::time::Instant::now();
        let many = |r: Result<Imported, DxfError>| matches!(r, Err(DxfError::Broken(e)) if e.contains("多すぎて"));
        // 大きな円弧だけの線を、縦横の違う倍率で並べる
        let mut line = String::from("0\nLWPOLYLINE\n70\n0\n");
        for i in 0..2000 {
            line += &format!("10\n{}\n20\n0\n42\n1\n", (i % 2) as f64 * 1e8);
        }
        let body = format!(
            "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nA\n{line}0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nA\n42\n2\n0\nENDSEC\n"
        );
        assert!(many(read(&entities(&body, "4"), None)));
        // 区間がとても多く、1 つずつが大きく曲がる自由曲線
        let n = 6000;
        let mut e = String::from("0\nSPLINE\n71\n2\n");
        for i in 0..n + 3 {
            e += &format!("40\n{i}\n");
        }
        for i in 0..n {
            e += &format!(
                "10\n{}\n20\n{}\n",
                (i % 2) as f64 * 1e8,
                (i / 2 % 2) as f64 * 1e8
            );
        }
        let body = format!("0\nSECTION\n2\nENTITIES\n{e}0\nENDSEC\n");
        assert!(many(read(&entities(&body, "4"), None)));
        // 断れても、待たせすぎれば固まったのと同じ
        assert!(t.elapsed().as_secs() < 15, "{:?}", t.elapsed());
    }

    #[test]
    fn 数でない値を混ぜても_数え漏らさない() {
        let t = std::time::Instant::now();
        let read_grid = |vertex: &dyn Fn(usize) -> String, scale: &str| {
            let mut line = String::from("0\nLWPOLYLINE\n70\n0\n");
            for i in 0..2000 {
                line += &vertex(i);
            }
            let body = format!(
                "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nA\n{line}0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nA\n42\n{scale}\n70\n500\n71\n500\n0\nENDSEC\n"
            );
            read(&entities(&body, "4"), None)
        };
        let many = |r| matches!(r, Err(DxfError::Broken(e)) if e.contains("多すぎて"));
        // 最後の点だけが無限大。読み終わってから捨てる線
        let last = |i: usize| {
            let x = if i == 1999 {
                "inf".to_string()
            } else {
                i.to_string()
            };
            format!("10\n{x}\n20\n0\n")
        };
        assert!(many(read_grid(&last, "1")));
        // 曲がりが数でない線
        assert!(many(read_grid(
            &|i| format!("10\n{i}\n20\n0\n42\nnan\n"),
            "2"
        )));
        // 倍率が数でないブロックは、読めなかった図形として知らせる
        let r = read_grid(&|i| format!("10\n{i}\n20\n0\n"), "nan").unwrap();
        assert!(r.paths.is_empty() && r.skipped.len() == 1);
        assert!(t.elapsed().as_secs() < 15, "{:?}", t.elapsed());
    }

    #[test]
    fn 点の多い線を何度も並べても_途中で断る() {
        let mut line = String::from("0\nLWPOLYLINE\n70\n0\n");
        for i in 0..2000 {
            line += &format!("10\n{i}\n20\n{}\n", i % 2);
        }
        let body = format!(
            "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nA\n{line}0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nA\n70\n400\n71\n400\n0\nENDSEC\n"
        );
        let r = read(&entities(&body, "4"), None);
        assert!(matches!(r, Err(DxfError::Broken(e)) if e.contains("多すぎて")));
    }

    #[test]
    fn 何重にも並ぶブロックは_数が爆発する前に断る() {
        // 中身が、空・読めない図形・線のどれでも止まる
        for inner in [
            "",
            "0\nTEXT\n1\nx\n",
            "0\nLINE\n10\n0\n20\n0\n11\n1\n21\n0\n",
        ] {
            let mut body = format!("0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB0\n{inner}0\nENDBLK\n");
            for i in 1..=8 {
                body += &format!(
                    "0\nBLOCK\n2\nB{i}\n0\nINSERT\n2\nB{}\n70\n500\n71\n500\n0\nENDBLK\n",
                    i - 1
                );
            }
            body += "0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nB8\n0\nENDSEC\n";
            let t = std::time::Instant::now();
            let r = read(&entities(&body, "4"), None);
            assert!(matches!(r, Err(DxfError::Broken(e)) if e.contains("多すぎて")));
            assert!(t.elapsed().as_secs() < 10);
        }
    }

    #[test]
    fn 日本語のレイヤー名は_文字コードを問わず読めて_そのまま書ける() {
        let shape = |n: &str| {
            let p = Path::poly([pt(0.0, 0.0), pt(9.0, 0.0)], false);
            (Layer::Outer, p, Some(n.into()))
        };
        // 2 つめは、2 バイト目が \ と同じ文字。3 つめは Shift_JIS に無い文字
        let names = ["外形線①", "表示ソ", "한글"];
        let text = write_with(&names.map(shape), &Rule::default());
        assert!(text.contains("ANSI_932") && text.contains("\\U+D55C\\U+AE00"));
        for bytes in [encode(&text), text.clone().into_bytes()] {
            let got = parse(&bytes, None).unwrap().found;
            let got: Vec<_> = got.iter().map(|f| f.layer.as_str()).collect();
            assert_eq!(got, names);
        }
        let plain = write_with(&[shape("A")], &Rule::default());
        assert!(plain.contains("ANSI_1252") && encode(&plain) == plain.as_bytes());
    }

    #[test]
    fn レイヤー名の制御文字で_dxf_の行を増やせない() {
        let line = Path::poly([pt(0.0, 0.0), pt(9.0, 0.0)], false);
        let bad = "A\r\n  0\r\nLINE\u{85}";
        let text = write_with(&[(Layer::Outer, line, Some(bad.into()))], &Rule::default());
        let got = parse(&encode(&text), None).unwrap().found;
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].layer, "A__  0__LINE_");
        // 読むときも、\U+000A などを改行に戻さない
        let text = text.replace("A__  0__LINE_", r"B\U+000D\U+000AC");
        let got = parse(text.as_bytes(), None).unwrap().found;
        assert_eq!(got[0].layer, "B__C");
    }
}
