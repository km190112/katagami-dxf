//! 作業の中身。作業シートの座標は mm、左上が原点で下が y の正の向き。
//! 画像・部品・線は「元の単位」(画像なら画素) で持ち、縮尺を掛けて mm にする。元の線は書き換えない。

use crate::cut::{Joint, Split, offset_cached};
use crate::dxf::Name;
use crate::fit::Tidied;
use crate::geom::{Affine, Path, Pt, Rect, in_polygon, pt};
use crate::photo::{Lens, MAX_TOTAL_BYTES, MAX_TOTAL_PIXELS, Shot, TOO_MANY, Tilt, correct_tilt};
use crate::print::Print;
use crate::raster::{Binarize, Field, Picture};
use crate::rule::{Placed, Work};
use crate::text::{self, Text, TextKind};
use crate::view::Canvas;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

pub type Id = u32;

/// 縮尺を何で決めたか。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ScaleBy {
    /// 全体の縮尺に従う
    Global,
    /// 画像の上の 2 点と、その実寸で決めた。点は後から動かせる
    TwoPoints { a: Pt, b: Pt, mm: f64 },
    /// 初めから実寸が分かっている (図面・DXF・傾き補正・mm で書いた枠)
    Known,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Source {
    pub id: Id,
    pub name: String,
    /// 1 単位の長さ (mm)
    pub mm: f64,
    pub by: ScaleBy,
    /// 画像のときだけ持つ
    #[serde(default)]
    pub image: Option<Image>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Image {
    #[serde(skip)]
    pub file: Arc<Vec<u8>>,
    /// 補正する前の画像
    #[serde(skip)]
    pub raw: Option<Arc<Picture>>,
    /// レンズだけを直した画像。傾き補正の四隅を選ぶときに使う
    #[serde(skip)]
    pub flat: Option<Arc<Picture>>,
    /// 補正した後の画像。部品や線の座標はこの画像の画素
    #[serde(skip)]
    pub pic: Option<Arc<Picture>>,
    pub shot: Shot,
    pub lens: Option<Lens>,
    pub tilt: Option<Tilt>,
    pub bin: Binarize,
    /// 写真を白黒の絵として見せる設定。外形の認識には使わない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silhouette: Option<Binarize>,
}

impl Image {
    /// メモリに持っている画素の数。補正していない段は、元の画像と同じ物を指すので数えない。
    pub fn pixels(&self) -> u64 {
        let mut seen: Vec<&Arc<Picture>> = Vec::new();
        for p in [&self.raw, &self.flat, &self.pic].into_iter().flatten() {
            if !seen.iter().any(|s| Arc::ptr_eq(s, p)) {
                seen.push(p);
            }
        }
        // シルエットの絵は、元の画像と同じ大きさのメモリを使う
        seen.extend(self.silhouette.as_ref().and(self.pic.as_ref()));
        seen.iter().map(|p| p.w() as u64 * p.h() as u64).sum()
    }

    pub fn new(file: Vec<u8>, pic: Picture, shot: Shot, bin: Binarize) -> Image {
        let pic = Arc::new(pic);
        Image {
            file: Arc::new(file),
            raw: Some(pic.clone()),
            flat: Some(pic.clone()),
            pic: Some(pic),
            shot,
            lens: None,
            tilt: None,
            bin,
            silhouette: None,
        }
    }
    /// レンズ、傾きの順に補正をやり直す。傾きを直したときは 1 画素の大きさ (mm) を返す。
    pub fn correct(&mut self) -> Result<Option<f64>, String> {
        let raw = self.raw.clone().ok_or("元の画像がありません。")?;
        let flat = match &self.lens {
            Some(l) => Arc::new(l.correct(&raw).ok_or("レンズ補正ができませんでした。")?),
            None => raw,
        };
        let (pic, mm) = match &self.tilt {
            Some(t) => {
                let (p, mm) = correct_tilt(&flat, t)?;
                (Arc::new(p), Some(mm))
            }
            None => (flat.clone(), None),
        };
        self.flat = Some(flat);
        self.pic = Some(pic);
        Ok(mm)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineKind {
    Outer,
    Hole,
    /// 切り込み。閉じていない線
    Slit,
    /// 途中まで切る線 (ハーフカット)。型紙の形には数えない
    Half,
    /// ペンで書く線。型紙の形には数えない
    Pen,
}

impl LineKind {
    pub fn work(self) -> Work {
        match self {
            LineKind::Half => Work::Half,
            LineKind::Pen => Work::Pen,
            _ => Work::Cut,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub id: Id,
    pub path: Path,
    pub kind: LineKind,
    /// カット線として使うか
    pub on: bool,
    /// 画像から認識した線。認識し直すと入れ替わる
    pub traced: bool,
    /// 認識した後で、形や使い方を手で直したか
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    /// 取り込んだ DXF でのレイヤー名。このソフトで書いた線にはない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Name,
}

/// 認識で見つけた線。穴をカット線にするかは、部品の設定で決まる。
#[derive(Clone, Debug, PartialEq)]
pub struct Traced {
    pub path: Path,
    pub hole: bool,
    /// ほかの線の内側にある
    pub inner: bool,
}

impl Traced {
    /// 認識する線の一覧。画面の下書きと、決めた結果の両方がこれを使う。
    pub fn of(field: &Field) -> Vec<Traced> {
        let found = field.outlines().into_iter().take(2000);
        let lines: Vec<Line> = found
            .map(|o| Line {
                id: 0,
                path: o.path,
                kind: if o.hole {
                    LineKind::Hole
                } else {
                    LineKind::Outer
                },
                on: true,
                traced: true,
                edited: false,
                layer: None,
            })
            .collect();
        let inside = nested(&lines);
        lines
            .into_iter()
            .zip(inside)
            .map(|(l, inner)| Traced {
                hole: l.kind == LineKind::Hole,
                path: l.path,
                inner,
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Finish {
    /// 外形を広げる幅 (mm)。負は縮める
    pub outer: f64,
    /// 穴を広げる幅 (mm)。負は縮める
    pub hole: f64,
    /// 角を丸くするか
    pub round: bool,
    /// 認識したときに、内側の穴もカット線にするか
    pub holes: bool,
}

impl Default for Finish {
    fn default() -> Self {
        Finish {
            outer: 0.0,
            hole: 0.0,
            round: true,
            holes: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Label {
    pub text: String,
    /// 文字の高さ (mm)
    pub height: f64,
    /// 部品の中心から、文字の中心までのずれ (mm。シートの向き)
    pub at: Pt,
    /// 表と上の向きも書く
    pub direction: bool,
    /// DXF に出すか
    pub output: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub id: Id,
    pub name: String,
    pub source: Id,
    /// 切り抜いた範囲 (元の単位)。空なら全体
    pub crop: Vec<Pt>,
    /// ここを切り抜いて別の部品を作った元の画像。まとめて外形認識するときは除く
    pub origin: bool,
    /// 回転や拡大の中心 (元の単位)
    pub pivot: Pt,
    /// 中心を置くシートの上の位置 (mm)
    pub pos: Pt,
    /// 時計回りの角度 (度)
    pub rot: f64,
    pub flip_x: bool,
    pub flip_y: bool,
    /// 個別に決めた縮尺 (1 単位の mm。横と縦)
    pub own: Option<(f64, f64)>,
    pub lines: Arc<Vec<Line>>,
    pub finish: Finish,
    pub label: Option<Label>,
    pub split: Option<Split>,
    /// この部品だけの認識の設定。なければ画像の設定を使う
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin: Option<Arc<Binarize>>,
    /// 文字の部品。線はこの中身から作る
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<Text>,
}

impl Part {
    /// 左右上下の反転と回転と移動。長さは変わらない。
    pub fn placement(&self) -> Affine {
        let s = |f| if f { -1.0 } else { 1.0 };
        Affine::scale(s(self.flip_x), s(self.flip_y))
            .then(&Affine::rotate(self.rot.to_radians()))
            .then(&Affine::translate(self.pos))
    }
    /// 90 度か 270 度回っていて、縦と横が入れ替わって見えるか。
    pub fn on_side(&self) -> bool {
        (self.rot.rem_euclid(180.0) - 90.0).abs() < 1.0
    }
    pub fn line(&self, id: Id) -> Option<&Line> {
        self.lines.iter().find(|l| l.id == id)
    }
    /// 印字する文字か。カット線ではない
    pub fn is_print_text(&self) -> bool {
        self.text
            .as_ref()
            .is_some_and(|t| t.kind == TextKind::Print)
    }
    /// 文字を載せた部品
    pub fn host(&self) -> Option<Id> {
        self.text.as_ref()?.host
    }
}

/// 一覧に出す、文字の部品の名前
fn text_name(body: &str) -> String {
    body.trim().chars().take(20).collect()
}

/// -180 度より大きく、180 度までにする
fn turned(a: f64) -> f64 {
    let a = ((a * 1000.0).round() / 1000.0).rem_euclid(360.0);
    if a > 180.0 { a - 360.0 } else { a }
}

/// 広げる・縮めるまで済ませた線。
#[derive(Clone, Debug)]
pub struct CutLine {
    /// 元の線
    pub line: Id,
    pub path: Path,
    pub kind: LineKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Doc {
    pub sheet: (f64, f64),
    pub sources: Vec<Source>,
    pub parts: Vec<Part>,
    next: Id,
    /// 全体の縮尺を決めたか
    pub global_set: bool,
    /// 全体の縮尺に従う画像の、1 画素の mm
    pub global_mm: f64,
    /// 決める前を 1 とした、全体の倍率
    pub global_ratio: f64,
    /// 紙に印刷するときの設定と、紙の並び
    #[serde(default)]
    pub print: Print,
}

impl Default for Doc {
    fn default() -> Self {
        Doc {
            sheet: (1800.0, 1200.0),
            sources: vec![],
            parts: vec![],
            next: 1,
            global_set: false,
            global_mm: 0.1,
            global_ratio: 1.0,
            print: Print::default(),
        }
    }
}

/// 塗った跡の、調べる画素の数の合計の上限。1200 万画素の写真の全体を 800 回塗る量
const MAX_BRUSH_WORK: u64 = 10_000_000_000;
/// 切り抜きの枠の点の数の上限
const MAX_CROP: usize = 200_000;
/// 一度の認識で調べる量の上限 (跡を塗る画素の数に、分ける画素の数の 4 倍を足した物)
const MAX_TRACE_WORK: u64 = 20_000_000_000;
const TOO_MUCH: &str =
    "一度に認識する量が多すぎます。「外形を認識…」で、部品を少しずつ選んで認識してください。";
const TOO_FINE: &str = "切り抜きの枠の点が多すぎます。短くなぞるか、分けて切り抜いてください。";

/// ミシン目と等間隔の並びで、一度に作る線の数の上限
const MAX_MADE: usize = 2000;
const TOO_MANY_LINES: &str =
    "線が多くなりすぎます（上限 2000 本）。長さか間隔を大きくしてください。";

/// 部品を並べるときの間隔 (mm)
const GAP: f64 = 20.0;

/// 部品 1 個を認識する量 (跡を塗る画素の数に、分ける画素の数の 4 倍を足した物)
fn trace_work(p: &Part, pic: &Picture, bin: &Binarize) -> u64 {
    let all = pic.bounds();
    let area = Rect::of(p.crop.iter().copied()).unwrap_or(all);
    let off = pt(
        area.min.x.clamp(0.0, all.max.x),
        area.min.y.clamp(0.0, all.max.y),
    );
    let (w, h) = (
        (area.max.x.clamp(0.0, all.max.x) - off.x).ceil() as u32,
        (area.max.y.clamp(0.0, all.max.y) - off.y).ceil() as u32,
    );
    // 画素を分ける計算は、跡を塗るよりおよそ 4 倍かかる。
    // 明るさのむらは、枠が小さくても画像の全体から調べる
    let whole = if bin.flatten {
        pic.w() as u64 * pic.h() as u64
    } else {
        0
    };
    bin.strokes
        .iter()
        .fold(w as u64 * h as u64 * 4 + whole, |sum, s| {
            sum.saturating_add(s.work_at(off, w, h))
        })
}

/// 2 つの範囲の重なりが、合わせた範囲に占める割合。
fn overlap(a: Rect, b: Rect) -> f64 {
    let w = a.max.x.min(b.max.x) - a.min.x.max(b.min.x);
    let h = a.max.y.min(b.max.y) - a.min.y.max(b.min.y);
    let both = w.max(0.0) * h.max(0.0);
    both / (a.w() * a.h() + b.w() * b.h() - both)
}

/// 写し取った部品と、その画像、画像の縮尺が決まっていたか。
#[derive(Clone, Debug)]
pub struct Clip(Vec<(Part, Option<Source>, bool)>, bool);

impl Clip {
    /// 別の作業を開いた後は、番号と名前が同じでも、別の元として扱う。同じと見なすと寸法が変わる
    pub fn detached(mut self) -> Clip {
        self.1 = true;
        self
    }
    /// 写した部品の数。一緒に写した、載せてある文字は数えない
    pub fn len(&self) -> usize {
        self.0.iter().filter(|c| !self.carried(&c.0)).count()
    }
    fn carried(&self, p: &Part) -> bool {
        p.host().is_some_and(|h| self.0.iter().any(|c| c.0.id == h))
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Source {
    /// 同じ画像で、同じ補正のままか。補正し直すと、部品の座標が合わなくなる。
    fn same_picture(&self, o: &Source) -> bool {
        match (&self.image, &o.image) {
            (Some(a), Some(b)) => match (&a.pic, &b.pic) {
                (Some(a), Some(b)) => self.id == o.id && Arc::ptr_eq(a, b),
                _ => false,
            },
            (None, None) => self.id == o.id && self.name == o.name,
            _ => false,
        }
    }
}

impl Doc {
    pub fn new(sheet: (f64, f64)) -> Doc {
        Doc {
            sheet,
            ..Doc::default()
        }
    }
    pub fn new_id(&mut self) -> Id {
        self.next += 1;
        self.next - 1
    }
    pub fn source(&self, id: Id) -> Option<&Source> {
        self.sources.iter().find(|s| s.id == id)
    }
    pub fn source_mut(&mut self, id: Id) -> Option<&mut Source> {
        self.sources.iter_mut().find(|s| s.id == id)
    }
    pub fn part(&self, id: Id) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }
    pub fn part_mut(&mut self, id: Id) -> Option<&mut Part> {
        self.parts.iter_mut().find(|p| p.id == id)
    }
    pub fn picture(&self, p: &Part) -> Option<&Arc<Picture>> {
        self.source(p.source)?.image.as_ref()?.pic.as_ref()
    }

    /// 1 単位の mm (横、縦)。
    pub fn scale_of(&self, p: &Part) -> (f64, f64) {
        p.own.unwrap_or_else(|| {
            let mm = self.source(p.source).map_or(1.0, |s| s.mm);
            (mm, mm)
        })
    }
    /// 実寸が決まっているか。
    pub fn decided(&self, p: &Part) -> bool {
        p.own.is_some() || self.source_decided(p.source)
    }
    pub fn source_decided(&self, id: Id) -> bool {
        self.source(id)
            .is_none_or(|s| s.by != ScaleBy::Global || self.global_set)
    }
    /// 縮尺だけを掛ける変換 (元の単位 → 部品の中心を原点とする mm)。
    pub fn to_local(&self, p: &Part) -> Affine {
        let (sx, sy) = self.scale_of(p);
        Affine::translate(p.pivot * -1.0).then(&Affine::scale(sx, sy))
    }
    /// 元の単位 → 作業シート。
    pub fn to_sheet(&self, p: &Part) -> Affine {
        self.to_local(p).then(&p.placement())
    }

    /// 部品の範囲 (元の単位)。画像があれば切り抜いた範囲、なければ線の範囲。
    pub fn extent(&self, p: &Part) -> Option<Rect> {
        if !p.crop.is_empty() {
            return Rect::of(p.crop.iter().copied());
        }
        let lines = p
            .lines
            .iter()
            .filter_map(|l| l.path.bounds())
            .reduce(Rect::union);
        match self.picture(p) {
            Some(pic) => Some(lines.map_or(pic.bounds(), |l| l.union(pic.bounds()))),
            None => lines,
        }
    }
    /// シートの上での範囲。
    pub fn bounds(&self, p: &Part) -> Option<Rect> {
        let m = self.to_sheet(p);
        if p.rot.rem_euclid(90.0) != 0.0 && self.picture(p).is_none() {
            return p
                .lines
                .iter()
                .filter_map(|l| l.path.transform(&m, 0.05).bounds())
                .reduce(Rect::union);
        }
        Rect::of(self.extent(p)?.corners().map(|c| m.apply(c)))
    }
    /// 大きさを測る対象。カット線にする外形、なければ全部の線、それもなければ切り抜いた範囲。
    fn measured(&self, p: &Part) -> Option<Rect> {
        let of = |f: &dyn Fn(&Line) -> bool| {
            p.lines
                .iter()
                .filter(|l| f(l))
                .filter_map(|l| l.path.bounds())
                .reduce(Rect::union)
        };
        of(&|l| l.on && l.kind == LineKind::Outer)
            .or_else(|| of(&|l| l.on))
            .or_else(|| of(&|_| true))
            .or_else(|| self.extent(p))
    }
    /// 画像の範囲 (元の単位)。切り抜いた部品では、切り抜いた範囲。
    pub fn picture_box(&self, p: &Part) -> Option<Rect> {
        let pic = self.picture(p)?;
        if p.crop.is_empty() {
            Some(pic.bounds())
        } else {
            Rect::of(p.crop.iter().copied())
        }
    }
    /// カット線にする外形の範囲 (元の単位)。広げる前の線で測る。
    pub fn outline_box(&self, p: &Part) -> Option<Rect> {
        let on = p.lines.iter().filter(|l| l.on && l.kind == LineKind::Outer);
        on.filter_map(|l| l.path.bounds()).reduce(Rect::union)
    }
    /// 元の単位の範囲を、幅と高さ (mm) に直す。横倒しのときは入れ替える。
    pub fn size_of_box(&self, p: &Part, b: Rect) -> (f64, f64) {
        let (sx, sy) = self.scale_of(p);
        let (w, h) = (b.w() * sx, b.h() * sy);
        if p.on_side() { (h, w) } else { (w, h) }
    }
    /// 部品の幅と高さ (mm)。回す前の向きで測り、横倒しのときは入れ替える。
    pub fn size(&self, p: &Part) -> Option<(f64, f64)> {
        Some(self.size_of_box(p, self.measured(p)?))
    }
    /// 寸法を決めるときの幅と高さ (mm)。画像の部品の線は大きさを変えると消えるので、画像の範囲で測る。
    pub fn frame_size(&self, p: &Part) -> Option<(f64, f64)> {
        let b = self.picture_box(p).or_else(|| self.measured(p))?;
        Some(self.size_of_box(p, b))
    }

    /// 空いている場所に置いたときの、範囲の左上。カット範囲は左下から始まるので、左下から詰める。
    pub fn free_place(&self, w: f64, h: f64) -> Pt {
        let all: Vec<Rect> = self.parts.iter().filter_map(|p| self.bounds(p)).collect();
        // 大きい型紙は、余白を減らしてシートに収める
        let gap = |size: f64, sheet: f64| ((sheet - size) / 2.0).clamp(0.0, GAP);
        let (gx, gy) = (gap(w, self.sheet.0), gap(h, self.sheet.1));
        let mut xs = vec![gx];
        let mut ys = vec![self.sheet.1 - gy];
        for r in &all {
            xs.push(r.max.x + GAP);
            ys.push(r.min.y - GAP);
        }
        xs.sort_by(f64::total_cmp);
        ys.sort_by(|a, b| b.total_cmp(a));
        for y in &ys {
            for x in &xs {
                let r = Rect::new(pt(*x, y - h), pt(x + w, *y));
                let inside = r.max.x <= self.sheet.0 + 1e-6 && r.min.y >= -1e-6;
                if inside && !all.iter().any(|a| a.grow(GAP * 0.99).touches(&r)) {
                    return r.min;
                }
            }
        }
        let right = all.iter().map(|r| r.max.x + GAP).fold(gx, f64::max);
        pt(right, self.sheet.1 - gy - h)
    }

    /// 重ならないように、左下から並べ直す。
    pub fn arrange(&mut self) {
        // 載せた文字は、部品と一緒に動くので並べない
        let (texts, mut all): (Vec<Part>, Vec<Part>) = std::mem::take(&mut self.parts)
            .into_iter()
            .partition(|p| p.host().is_some());
        // 大きい物から置く。切り抜き済みの元の画像は最後
        all.sort_by(|a, b| {
            let h = |p: &Part| self.bounds(p).map_or(0.0, |b| b.h());
            a.origin.cmp(&b.origin).then(h(b).total_cmp(&h(a)))
        });
        for mut p in all {
            if let Some(b) = self.bounds(&p) {
                let at = self.free_place(b.w(), b.h());
                p.pos = p.pos + (at - b.min);
            }
            self.parts.push(p);
        }
        self.parts.extend(texts);
    }

    fn put(&mut self, mut p: Part) -> Id {
        p.id = self.new_id();
        if let Some(b) = self.bounds(&p) {
            let at = self.free_place(b.w(), b.h());
            p.pos = p.pos + (at - b.min);
        }
        let id = p.id;
        self.parts.push(p);
        id
    }

    fn blank_part(source: Id, name: String, pivot: Pt) -> Part {
        Part {
            id: 0,
            name,
            source,
            crop: vec![],
            origin: false,
            pivot,
            pos: pt(0.0, 0.0),
            rot: 0.0,
            flip_x: false,
            flip_y: false,
            own: None,
            lines: Arc::default(),
            finish: Finish::default(),
            label: None,
            split: None,
            bin: None,
            text: None,
        }
    }

    /// 画像を読み込み、全体を 1 つの部品としてシートに置く。
    pub fn add_image(&mut self, name: &str, image: Image, mm: Option<f64>) -> (Id, Id) {
        let size = image
            .pic
            .as_ref()
            .map_or(pt(1.0, 1.0), |p| pt(p.w() as f64, p.h() as f64));
        if !self.global_set && !self.sources.iter().any(|s| s.image.is_some()) {
            // 縮尺が決まるまでは、シートの半分くらいの仮の大きさで見せる
            self.global_mm = (self.sheet.0 * 0.5 / size.x).min(self.sheet.1 * 0.6 / size.y);
        }
        let id = self.new_id();
        self.sources.push(Source {
            id,
            name: name.into(),
            mm: mm.unwrap_or(self.global_mm),
            by: if mm.is_some() {
                ScaleBy::Known
            } else {
                ScaleBy::Global
            },
            image: Some(image),
        });
        (id, self.place_whole(id))
    }

    /// 塗った跡が、計算できる量に収まっているか。塗った後、貼り付けた後、作業を開くときに
    /// 同じ数え方で確かめる。
    pub fn brush_fits(&self) -> Result<(), String> {
        let mut work = 0u64;
        for s in &self.sources {
            let Some((i, pic)) = s.image.as_ref().and_then(|i| Some((i, i.pic.as_ref()?))) else {
                continue;
            };
            // 複製した部品は同じ跡を持つ。同じ中身の跡は 1 回だけ数える。
            // 1 つの一覧の中で重ねて塗った分は、重ねた数だけ数える
            let parts = self.parts.iter().filter(|p| p.source == s.id);
            let own = parts.filter_map(|p| p.bin.as_deref());
            let mut most: HashMap<(u64, bool, Vec<u64>), (u64, u64)> = HashMap::new();
            let mut seen: Vec<&Binarize> = Vec::new();
            for b in std::iter::once(&i.bin).chain(own) {
                if seen.iter().any(|x| x.strokes == b.strokes) {
                    continue;
                }
                seen.push(b);
                let mut here: HashMap<(u64, bool, Vec<u64>), (u64, u64)> = HashMap::new();
                for k in &b.strokes {
                    let points = k.points.iter();
                    let key = (
                        k.radius.to_bits(),
                        k.paint,
                        points
                            .flat_map(|p| [p.x.to_bits(), p.y.to_bits()])
                            .collect(),
                    );
                    here.entry(key).or_insert((0, k.work(pic.w(), pic.h()))).0 += 1;
                }
                for (key, (n, w)) in here {
                    let e = most.entry(key).or_insert((0, w));
                    e.0 = e.0.max(n);
                }
            }
            for (n, w) in most.into_values() {
                work = work.saturating_add(n.saturating_mul(w));
            }
            // シルエットの跡は、認識とは別に計算する
            for k in i.silhouette.iter().flat_map(|b| &b.strokes) {
                work = work.saturating_add(k.work(pic.w(), pic.h()));
            }
        }
        if work > MAX_BRUSH_WORK {
            return Err("これ以上は塗れません。塗った跡が多すぎます。".into());
        }
        Ok(())
    }

    /// 画像の合計が、扱える大きさに収まっているか。画像を足した後、補正した後、作業を開くときに
    /// 同じ数え方で確かめるので、作れた作業は必ず開き直せる。
    pub fn fits(&self) -> Result<(), String> {
        let (mut px, mut bytes) = (0, 0);
        for i in self.sources.iter().filter_map(|s| s.image.as_ref()) {
            px += i.pixels();
            bytes += i.file.len() as u64;
        }
        if px > MAX_TOTAL_PIXELS || bytes > MAX_TOTAL_BYTES {
            return Err(TOO_MANY.into());
        }
        self.brush_fits()
    }

    /// 計算が壊れるような値がないかを調べる。保存の前と、開いた後の両方で使う。
    pub fn check(&self) -> Result<(), String> {
        const BIG: f64 = 1e9;
        let ok = |v: f64| v.abs() < BIG;
        let plus = |v: f64| v > 1.0 / BIG && v < BIG;
        let at = |p: Pt| ok(p.x) && ok(p.y);
        let source = |s: &Source| {
            let by = match &s.by {
                ScaleBy::TwoPoints { a, b, mm } => at(*a) && at(*b) && plus(*mm),
                _ => true,
            };
            let mut strokes = s.image.iter().flat_map(|i| {
                let look = i.silhouette.iter().flat_map(|b| &b.strokes);
                i.bin.strokes.iter().chain(look)
            });
            let image = s.image.iter().all(|i| {
                let tilt =
                    |t: &Tilt| t.corners.iter().all(|c| at(*c)) && plus(t.w_mm) && plus(t.h_mm);
                let lens = |l: &Lens| {
                    let v = [l.fx, l.fy, l.cx, l.cy];
                    plus(l.fx) && plus(l.fy) && v.iter().chain(&l.k).all(|v| ok(*v))
                };
                i.tilt.as_ref().is_none_or(tilt) && i.lens.as_ref().is_none_or(lens)
            });
            by && image
                && plus(s.mm)
                && strokes.all(|k| ok(k.radius) && k.points.iter().all(|p| at(*p)))
        };
        let split = |s: &Split| {
            let joints = |l: &[Joint]| {
                l.len() <= 200
                    && l.iter()
                        .all(|j| ok(j.at) && ok(j.overlap) && j.marks.iter().all(|m| ok(*m)))
            };
            joints(&s.x)
                && joints(&s.y)
                && ok(s.paper.0)
                && ok(s.paper.1)
                && ok(s.mark_len)
                && ok(s.mark_inset)
                && s.mark_count <= 200
        };
        let part = |p: &Part| {
            let line = |l: &Line| l.path.v.iter().all(|v| at(v.p) && ok(v.bulge));
            p.crop.iter().all(|q| at(*q))
                && at(p.pivot)
                && at(p.pos)
                && ok(p.rot)
                && p.own.is_none_or(|o| plus(o.0) && plus(o.1))
                && p.lines.iter().all(line)
                && ok(p.finish.outer)
                && ok(p.finish.hole)
                && p.label.as_ref().is_none_or(|l| plus(l.height) && at(l.at))
                && p.split.as_ref().is_none_or(split)
                && p.bin
                    .iter()
                    .flat_map(|b| &b.strokes)
                    .all(|k| ok(k.radius) && k.points.iter().all(|q| at(*q)))
        };
        self.print.check()?;
        for p in &self.parts {
            let Some(t) = &p.text else { continue };
            text::check(&t.body, t.height)?;
            let on = |h| {
                self.part(h)
                    .is_some_and(|h| h.id != p.id && h.text.is_none())
            };
            if !t.host.is_none_or(on) {
                return Err("文字を載せた部品がありません。".into());
            }
        }
        if self.parts.iter().any(|p| p.crop.len() > MAX_CROP) {
            return Err(TOO_FINE.into());
        }
        let fine = plus(self.sheet.0)
            && plus(self.sheet.1)
            && plus(self.global_mm)
            && plus(self.global_ratio)
            && self.sources.iter().all(source)
            && self.parts.iter().all(part);
        fine.then_some(())
            .ok_or_else(|| "大きすぎるか小さすぎる寸法が入っています。".into())
    }

    /// 開いたファイルの、形にならない線を除き、番号の重なりを調べる。
    pub fn repair(&mut self) -> Result<(), String> {
        self.check()?;
        for p in &mut self.parts {
            if p.lines.iter().any(|l| l.path.v.len() < 2) {
                Arc::make_mut(&mut p.lines).retain(|l| l.path.v.len() > 1);
            }
            if p.crop.len() < 3 {
                p.crop.clear();
            }
        }
        let ids = self.sources.iter().map(|s| s.id);
        let ids = ids.chain(self.parts.iter().map(|p| p.id));
        let mut seen = std::collections::HashSet::new();
        let mut top = 0;
        for id in ids {
            if !seen.insert(id) {
                return Err("同じ番号の物が 2 つあります。".into());
            }
            top = top.max(id);
        }
        let lines = self.parts.iter().flat_map(|p| p.lines.iter());
        let count = lines.clone().count() as u64;
        top = lines.map(|l| l.id).fold(top, Id::max);
        self.next = self.next.max(top.saturating_add(1));
        if self.next as u64 + count >= Id::MAX as u64 / 2 {
            return Err("番号が大きすぎます。".into());
        }
        // 線は番号で選ぶので、重なっていたら新しい番号に付け直す
        for p in &mut self.parts {
            for l in Arc::make_mut(&mut p.lines) {
                if !seen.insert(l.id) {
                    l.id = self.next;
                    self.next += 1;
                    seen.insert(l.id);
                }
            }
        }
        Ok(())
    }

    /// 画像の全体を、もう一度シートに置く。
    pub fn place_whole(&mut self, source: Id) -> Id {
        let (name, size) = match self.source(source) {
            Some(s) => (
                s.name.clone(),
                s.image
                    .as_ref()
                    .and_then(|i| i.pic.as_ref())
                    .map(|p| p.bounds()),
            ),
            None => return 0,
        };
        self.put(Doc::blank_part(
            source,
            name,
            size.map_or(pt(0.0, 0.0), |b| b.center()),
        ))
    }

    /// 文字の部品を、中心を `at` (シートの上) にして置く。
    pub fn add_text(&mut self, text: Text, at: Pt) -> Result<Id, String> {
        let shapes = text::shapes(&text.body, text.height)?;
        let source = self.new_id();
        self.sources.push(Source {
            id: source,
            name: "文字".into(),
            mm: 1.0,
            by: ScaleBy::Known,
            image: None,
        });
        let mut p = Doc::blank_part(source, text_name(&text.body), pt(0.0, 0.0));
        p.id = self.new_id();
        p.pos = at;
        p.lines = Arc::new(self.text_lines(text.kind, shapes));
        p.text = Some(text);
        let id = p.id;
        self.parts.push(p);
        Ok(id)
    }

    fn text_lines(&mut self, kind: TextKind, shapes: Vec<(Path, bool)>) -> Vec<Line> {
        shapes
            .into_iter()
            .map(|(path, hole)| Line {
                id: self.new_id(),
                path,
                kind: if kind == TextKind::Pen {
                    LineKind::Pen
                } else if hole {
                    LineKind::Hole
                } else {
                    LineKind::Outer
                },
                on: kind != TextKind::Print,
                traced: false,
                edited: false,
                layer: None,
            })
            .collect()
    }

    /// 文字の部品の、文字と高さを変える。中心の場所と向きは変えない。
    pub fn set_text(&mut self, part: Id, body: &str, height: f64) -> Result<(), String> {
        const NOT_TEXT: &str = "文字の部品を選んでください。";
        let p = self.part(part).ok_or(NOT_TEXT)?;
        let old = p.text.clone().ok_or(NOT_TEXT)?;
        if old.body == body && old.height == height {
            return Ok(());
        }
        let lines = text::shapes(body, height)?;
        let lines = Arc::new(self.text_lines(old.kind, lines));
        let p = self.part_mut(part).expect("ある");
        // 名前を付け替えていなければ、名前も文字に合わせる
        if p.name == text_name(&old.body) {
            p.name = text_name(body);
        }
        p.lines = lines;
        p.own = None;
        p.split = None;
        p.text = Some(Text {
            body: body.into(),
            height,
            ..old
        });
        Ok(())
    }

    /// 編集の前 (`before`) と比べて、文字の部品を合わせる。
    /// 線を手で直した文字は、ふつうの部品にする。部品を動かした・回した・反転した分は、載せた文字にも掛ける。
    /// 文字も一緒に選んで動かしていても、位置は部品から決めるので、二重には動かない。
    pub fn follow(&mut self, before: &Doc) {
        for i in 0..self.parts.len() {
            let p = &self.parts[i];
            let (Some(t), Some(old)) = (&p.text, before.part(p.id)) else {
                continue;
            };
            let Some(was) = &old.text else { continue };
            if was == t && !Arc::ptr_eq(&old.lines, &p.lines) && old.lines != p.lines {
                self.parts[i].text = None;
                continue;
            }
            let Some(host) = t.host else { continue };
            let (Some(a), Some(b)) = (before.part(host), self.part(host)) else {
                continue;
            };
            if (a.pos, a.rot, a.flip_x, a.flip_y) == (b.pos, b.rot, b.flip_x, b.flip_y) {
                continue;
            }
            let Some(back) = a.placement().inverse() else {
                continue;
            };
            let pos = b.placement().apply(back.apply(old.pos));
            // 反転では位置だけを映し、文字は裏返さない。鏡に映すと、傾きの向きは逆になる
            let mirrored = (a.flip_x ^ a.flip_y) != (b.flip_x ^ b.flip_y);
            let tilt = old.rot - a.rot;
            let rot = turned(b.rot + if mirrored { -tilt } else { tilt });
            let p = &mut self.parts[i];
            (p.pos, p.rot) = (pos, rot);
        }
    }

    /// 線の集まりを 1 つの部品としてシートに置く。長さは mm、下が y の正。`at` があればその場所に置く。
    pub fn add_lines(
        &mut self,
        name: &str,
        paths: Vec<(Path, bool)>,
        at_origin: bool,
    ) -> Option<Id> {
        let outer = |(path, on)| Placed {
            path,
            kind: LineKind::Outer,
            on,
            layer: None,
        };
        self.add_drawn(name, paths.into_iter().map(outer).collect(), at_origin)
    }

    /// `add_lines` と同じ。線の種類も決めて置く。外形と穴は、入れ子の深さで決め直す。
    pub fn add_drawn(&mut self, name: &str, paths: Vec<Placed>, at_origin: bool) -> Option<Id> {
        let b = paths
            .iter()
            .filter_map(|p| p.path.bounds())
            .reduce(Rect::union)?;
        let source = self.new_id();
        self.sources.push(Source {
            id: source,
            name: name.into(),
            mm: 1.0,
            by: ScaleBy::Known,
            image: None,
        });
        let mut lines: Vec<Line> = paths
            .into_iter()
            .map(|l| Line {
                id: self.new_id(),
                path: l.path,
                kind: l.kind,
                on: l.on,
                traced: false,
                edited: false,
                layer: l.layer,
            })
            .collect();
        classify(&mut lines);
        for l in &mut lines {
            l.on &= l.kind != LineKind::Hole;
        }
        let mut p = Doc::blank_part(source, name.into(), b.center());
        p.pos = b.center();
        p.lines = Arc::new(lines);
        if at_origin {
            p.id = self.new_id();
            let id = p.id;
            self.parts.push(p);
            Some(id)
        } else {
            Some(self.put(p))
        }
    }

    /// `region` (シートの上の多角形) で切り抜き、新しい部品にする。
    pub fn crop(&mut self, part: Id, region: &[Pt]) -> Result<Id, String> {
        let p = self.part(part).ok_or("部品がありません。")?.clone();
        let pic = self
            .picture(&p)
            .ok_or("切り抜けるのは画像だけです。")?
            .bounds();
        let back = self
            .to_sheet(&p)
            .inverse()
            .ok_or("部品の大きさが 0 です。")?;
        let whole = if p.crop.is_empty() {
            pic.corners().to_vec()
        } else {
            p.crop.clone()
        };
        let crop = clip(
            &region.iter().map(|q| back.apply(*q)).collect::<Vec<_>>(),
            &whole,
        );
        if crop.len() > MAX_CROP {
            return Err(TOO_FINE.into());
        }
        let b = Rect::of(crop.iter().copied()).filter(|b| b.w() >= 4.0 && b.h() >= 4.0);
        let b = b.ok_or("切り抜く範囲が画像に重なっていないか、小さすぎます。")?;
        let n = self
            .parts
            .iter()
            .filter(|q| q.source == p.source && !q.crop.is_empty())
            .count()
            + 1;
        let new = Part {
            name: format!("部品 {n}"),
            pos: self.to_sheet(&p).apply(b.center()),
            pivot: b.center(),
            crop,
            origin: false,
            lines: Arc::default(),
            label: None,
            split: None,
            ..p.clone()
        };
        if p.crop.is_empty() {
            self.part_mut(part).expect("ある").origin = true;
        }
        Ok(self.put(new))
    }

    /// 外形認識に使う白黒の判定。
    pub fn field(&self, p: &Part) -> Option<Field> {
        let img = self.source(p.source)?.image.as_ref()?;
        Field::new(
            img.pic.as_ref()?,
            self.binarize(p)?,
            (!p.crop.is_empty()).then_some(&p.crop[..]),
        )
    }

    /// 部品の認識の設定。部品の物がなければ、画像の物。
    pub fn binarize<'a>(&'a self, p: &'a Part) -> Option<&'a Binarize> {
        let img = self.source(p.source)?.image.as_ref()?;
        Some(p.bin.as_deref().unwrap_or(&img.bin))
    }

    /// 画像の見た目。シルエットにしていれば、その白黒の絵。
    pub fn look(&self, source: Id) -> Option<Arc<Picture>> {
        let img = self.source(source)?.image.as_ref()?;
        let pic = img.pic.as_ref()?;
        match &img.silhouette {
            None => Some(pic.clone()),
            Some(b) => {
                let f = Field::new(pic, b, None)?;
                Picture::new(pic.w(), pic.h(), f.mask()).map(Arc::new)
            }
        }
    }

    /// 外形認識。手で書いた線は残す。見つかった外形の数を返す。
    pub fn trace(&mut self, part: Id) -> Result<usize, String> {
        Ok(self.trace_all(&[part], false)?[0])
    }

    /// 複数の部品をまとめて外形認識する。部品ごとの、見つかった外形の数を返す。
    pub fn trace_all(&mut self, parts: &[Id], keep: bool) -> Result<Vec<usize>, String> {
        const NOT_PICTURE: &str =
            "外形を認識できるのは画像だけです。図面の線は、そのまま使えます。";
        let jobs = parts
            .iter()
            .map(|id| {
                let p = self.part(*id)?;
                Some((*id, self.binarize(p)?))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(NOT_PICTURE)?;
        let found = self.traced(&jobs, &vec![None; jobs.len()])?;
        parts
            .iter()
            .zip(found)
            .map(|(id, f)| self.put_traced(*id, &f.ok_or(NOT_PICTURE)?, keep))
            .collect()
    }

    /// これらの部品の画像を 2 値化し直す量が、終わらないほど多くないか。
    pub fn trace_fits<'a>(&self, parts: impl Iterator<Item = &'a Part>) -> Result<(), String> {
        let work = parts
            .filter_map(|p| Some(trace_work(p, self.picture(p)?, self.binarize(p)?)))
            .fold(0u64, u64::saturating_add);
        if work > MAX_TRACE_WORK {
            return Err(TOO_MUCH.into());
        }
        Ok(())
    }

    /// `jobs` (部品と認識の設定) の順に、認識した線を返す。`known` にある物は計算し直さない。
    /// 認識できる大きさがない部品は None。同じ画像・枠・設定の部品は、1 回だけ計算する。
    /// 計算が終わらない量なら、始める前に断る。
    pub fn traced(
        &self,
        jobs: &[(Id, &Binarize)],
        known: &[Option<Arc<Vec<Traced>>>],
    ) -> Result<Vec<Option<Arc<Vec<Traced>>>>, String> {
        // (部品、設定) のうち、実際に計算する物
        let mut own: Vec<(&Part, &Binarize)> = Vec::new();
        let mut seen: HashMap<(Id, Vec<u64>), Vec<usize>> = HashMap::new();
        let mut from: Vec<Option<usize>> = Vec::new();
        let mut work = 0u64;
        for ((id, bin), known) in jobs.iter().zip(known) {
            let p = self.part(*id).ok_or("部品がありません。")?;
            let pic = self.picture(p);
            let (None, Some(pic)) = (known, pic) else {
                from.push(None);
                continue;
            };
            let bits = p.crop.iter().flat_map(|q| [q.x.to_bits(), q.y.to_bits()]);
            let same = seen.entry((p.source, bits.collect())).or_default();
            if let Some(&k) = same.iter().find(|&&k| own[k].1 == *bin) {
                from.push(Some(k));
                continue;
            }
            work = work.saturating_add(trace_work(p, pic, bin));
            if work > MAX_TRACE_WORK {
                return Err(TOO_MUCH.into());
            }
            same.push(own.len());
            from.push(Some(own.len()));
            own.push((p, bin));
        }
        let done: Vec<Option<Arc<Vec<Traced>>>> = own
            .iter()
            .map(|(p, bin)| {
                let crop = (!p.crop.is_empty()).then_some(&p.crop[..]);
                let field = Field::new(self.picture(p)?, bin, crop)?;
                Some(Arc::new(Traced::of(&field)))
            })
            .collect();
        Ok(from
            .iter()
            .zip(known)
            .map(|(f, known)| known.clone().or_else(|| done[(*f)?].clone()))
            .collect())
    }

    /// 認識した線を部品に入れる。手で書いた線は残す。`keep` なら、手で直した線も残し、
    /// それと重なる線は入れない (二重に切らないため)。見つかった外形の数を返す。
    pub fn put_traced(&mut self, part: Id, found: &[Traced], keep: bool) -> Result<usize, String> {
        let p = self.part(part).ok_or("部品がありません。")?;
        let holes = p.finish.holes;
        let old = p.lines.clone();
        let held = |l: &Line| !l.traced || (keep && l.edited);
        let fixed: Vec<(LineKind, Rect)> = old
            .iter()
            .filter(|l| l.traced && held(l))
            .filter_map(|l| Some((l.kind, l.path.bounds()?)))
            .collect();
        // 残す線 1 本につき、いちばん重なる 1 本だけを入れない。細い枠の内側の島まで消さない
        let boxes: Vec<Option<Rect>> = found.iter().map(|t| t.path.bounds()).collect();
        let mut taken = vec![false; found.len()];
        for (kind, b) in &fixed {
            let best = (0..found.len())
                .filter(|&i| {
                    let same = found[i].hole == (*kind == LineKind::Hole);
                    !taken[i] && (same || kind.work() != Work::Cut)
                })
                .filter_map(|i| Some((i, overlap(boxes[i]?, *b))))
                .filter(|(_, share)| *share > 0.5)
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, _)) = best {
                taken[i] = true;
            }
        }
        let count = found.iter().filter(|t| !t.hole).count();
        let mut lines: Vec<Line> = found
            .iter()
            .zip(taken)
            .filter(|(_, taken)| !taken)
            .map(|(t, _)| Line {
                id: self.new_id(),
                path: t.path.clone(),
                kind: if t.hole {
                    LineKind::Hole
                } else {
                    LineKind::Outer
                },
                on: !t.inner || holes,
                traced: true,
                edited: false,
                layer: None,
            })
            .collect();
        lines.extend(old.iter().filter(|l| held(l)).cloned());
        self.part_mut(part).expect("ある").lines = Arc::new(lines);
        Ok(count)
    }

    /// 広げる・縮めるまで済ませた線。座標は部品の中心を原点とする mm (反転と回転の前)。
    pub fn finished(&self, p: &Part) -> Vec<CutLine> {
        let m = self.to_local(p);
        p.lines
            .iter()
            .filter(|l| l.on)
            .flat_map(|l| {
                let path = l.path.transform(&m, 0.01);
                let d = match l.kind {
                    LineKind::Outer => p.finish.outer,
                    LineKind::Hole => p.finish.hole,
                    LineKind::Slit | LineKind::Half | LineKind::Pen => 0.0,
                };
                offset_cached(&path, d, p.finish.round)
                    .into_iter()
                    .map(|path| CutLine {
                        line: l.id,
                        path,
                        kind: l.kind,
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// 縮尺を変える操作を通す。縮尺が変わった画像の部品は、線が大きさに合わなくなるので全部消す。
    /// 返すのは `f` の結果と、線を消した部品の数。利用者の操作だけに使う。
    pub fn rescale<T>(
        &mut self,
        f: impl FnOnce(&mut Doc) -> Result<T, String>,
    ) -> Result<(T, usize), String> {
        let before: Vec<(Id, (f64, f64))> = self
            .parts
            .iter()
            .filter(|p| !p.lines.is_empty() && self.picture(p).is_some())
            .map(|p| (p.id, self.scale_of(p)))
            .collect();
        let out = f(self)?;
        // 同じ値を入れ直したときの、計算の端数は変化と見なさない
        let same = |a: f64, b: f64| (a - b).abs() <= a.abs() * 1e-9;
        let stale: Vec<Id> = before
            .into_iter()
            .filter(|(id, was)| {
                self.part(*id).is_some_and(|p| {
                    let now = self.scale_of(p);
                    !(same(was.0, now.0) && same(was.1, now.1))
                })
            })
            .map(|b| b.0)
            .collect();
        for p in self.parts.iter_mut().filter(|p| stale.contains(&p.id)) {
            p.lines = Default::default();
        }
        Ok((out, stale.len()))
    }

    /// 全体の縮尺を変える。`k` は今の大きさに掛ける倍率。変わらなかった物の数を返す。
    pub fn scale_all(&mut self, k: f64) -> usize {
        self.global_set = true;
        self.global_mm *= k;
        self.global_ratio *= k;
        let mut kept = 0;
        let h = self.sheet.1;
        let ids: Vec<(Id, bool)> = self
            .sources
            .iter()
            .map(|s| (s.id, s.by == ScaleBy::Global))
            .collect();
        for s in self.sources.iter_mut().filter(|s| s.by == ScaleBy::Global) {
            s.mm *= k;
        }
        for p in &mut self.parts {
            if p.own.is_none() && ids.contains(&(p.source, true)) {
                // シートの左下を動かさない
                p.pos = pt(p.pos.x * k, h - (h - p.pos.y) * k);
            } else if p.text.is_none() {
                kept += 1;
            }
        }
        kept
    }

    /// 画像の縮尺を、画像の上の 2 点と実寸で決める。
    pub fn scale_source(&mut self, source: Id, a: Pt, b: Pt, mm: f64) -> Result<(), String> {
        let d = a.dist(b);
        if d <= 0.0 || !(mm > 0.0) {
            return Err("離れた 2 点を選び、0 より大きい長さを入れてください。".into());
        }
        let s = self.source_mut(source).ok_or("画像がありません。")?;
        s.mm = mm / d;
        s.by = ScaleBy::TwoPoints { a, b, mm };
        Ok(())
    }

    /// 選んだ部品だけの大きさを変える。`lock` は縦横比を保つ。
    pub fn resize(
        &mut self,
        part: Id,
        w: Option<f64>,
        h: Option<f64>,
        lock: bool,
    ) -> Result<(), String> {
        if [w, h].into_iter().flatten().any(|v| !(v > 0.0)) {
            return Err("幅と高さは、0 より大きい値にしてください。".into());
        }
        let p = self.part(part).ok_or("部品がありません。")?;
        let (now_w, now_h) = self.frame_size(p).ok_or("大きさを測れる線がありません。")?;
        // 欄に出ている値を入れ直したときは、丸めた分だけ縮尺が動かないようにする
        let k = |want: Option<f64>, now: f64| {
            want.filter(|_| now > 0.0).map(|v| {
                if crate::input::show(v) == crate::input::show(now) {
                    1.0
                } else {
                    v / now
                }
            })
        };
        let (mut kw, mut kh) = (k(w, now_w), k(h, now_h));
        // 文字は縦横の比を保ち、高さを変える
        if let Some(t) = &p.text {
            let (body, height) = (t.body.clone(), t.height * kw.or(kh).unwrap_or(1.0));
            return self.set_text(part, &body, height);
        }
        if lock {
            let k = kw.or(kh);
            (kw, kh) = (k, k);
        }
        if p.on_side() {
            (kw, kh) = (kh, kw);
        }
        let (sx, sy) = self.scale_of(p);
        let own = (sx * kw.unwrap_or(1.0), sy * kh.unwrap_or(1.0));
        self.part_mut(part).expect("ある").own = Some(own);
        Ok(())
    }

    /// 選んだ部品だけの縮尺を、シートの上の 2 点の距離で決める。
    pub fn resize_by_points(&mut self, part: Id, now: f64, mm: f64) -> Result<(), String> {
        if !(now > 0.0 && mm > 0.0) {
            return Err("離れた 2 点を選び、0 より大きい長さを入れてください。".into());
        }
        let p = self.part(part).ok_or("部品がありません。")?;
        if let Some(t) = &p.text {
            let (body, height) = (t.body.clone(), t.height * mm / now);
            return self.set_text(part, &body, height);
        }
        let (sx, sy) = self.scale_of(p);
        self.part_mut(part).expect("ある").own = Some((sx * mm / now, sy * mm / now));
        Ok(())
    }

    /// 個別の縮尺をやめて、全体の縮尺に戻す。
    pub fn follow_global(&mut self, part: Id) {
        let (mm, ratio) = (self.global_mm, self.global_ratio);
        // 文字の大きさは、高さで決まる
        let Some(p) = self.part_mut(part).filter(|p| p.text.is_none()) else {
            return;
        };
        let source = p.source;
        if p.own.take().is_some() {
            return;
        }
        if let Some(s) = self.source_mut(source) {
            s.mm = if s.image.is_some() { mm } else { ratio };
            s.by = ScaleBy::Global;
        }
    }

    /// 画像を入れ替えたとき、座標の合わなくなった部品と線を片付ける。
    pub fn reset_source(&mut self, source: Id) {
        let first = self.parts.iter().position(|p| p.source == source);
        let pos = first.map(|i| self.parts[i].pos);
        let gone: Vec<Id> = self
            .parts
            .iter()
            .filter(|p| p.source == source)
            .map(|p| p.id)
            .collect();
        self.parts.retain(|p| p.source != source);
        let id = self.place_whole(source);
        if let (Some(pos), Some(p)) = (pos, self.part_mut(id)) {
            p.pos = pos;
        }
        // 文字は置き直した画像に載せ替える
        for t in self.parts.iter_mut().filter_map(|p| p.text.as_mut()) {
            if t.host.is_some_and(|h| gone.contains(&h)) {
                t.host = Some(id);
            }
        }
    }

    pub fn remove_source(&mut self, source: Id) {
        self.drop_parts(|p| p.source == source);
        self.sources.retain(|s| s.id != source);
    }

    /// 図面の元は、部品がなくなったら一緒に消す。画像は一覧に残し、もう一度置けるようにする。
    pub fn remove_part(&mut self, part: Id) {
        self.drop_parts(|p| p.id == part);
    }

    /// 部品を消す。載せた文字も一緒に消す。
    fn drop_parts(&mut self, gone: impl Fn(&Part) -> bool) {
        let (ids, sources): (Vec<Id>, Vec<Id>) = self
            .parts
            .iter()
            .filter(|p| gone(p))
            .map(|p| (p.id, p.source))
            .unzip();
        let mut orphan = sources;
        self.parts.retain(|p| {
            let carried = p.host().is_some_and(|h| ids.contains(&h));
            if carried {
                orphan.push(p.source);
            }
            !carried && !ids.contains(&p.id)
        });
        self.sources.retain(|s| {
            s.image.is_some()
                || !orphan.contains(&s.id)
                || self.parts.iter().any(|p| p.source == s.id)
        });
    }

    pub fn duplicate(&mut self, part: Id) -> Option<Id> {
        let p = self.part(part)?.clone();
        let carried: Vec<Part> = self
            .parts
            .iter()
            .filter(|t| t.host() == Some(part))
            .cloned()
            .collect();
        let from = p.pos;
        let new = self.put_copy(p);
        let by = self.part(new)?.pos - from;
        for t in carried {
            self.carry(t, new, by);
        }
        Some(new)
    }

    /// 写した部品を置く。線は番号で選ぶので、線の番号も新しくする。
    fn put_copy(&mut self, mut p: Part) -> Id {
        self.renew(&mut p);
        self.put(p)
    }

    fn renew(&mut self, p: &mut Part) {
        p.origin = false;
        // 部品と一緒でない文字は、どこにも載せない
        if let Some(t) = &mut p.text {
            t.host = None;
        }
        for l in Arc::make_mut(&mut p.lines) {
            l.id = self.new_id();
        }
    }

    /// 写した部品に、載せていた文字の写しを同じ位置で載せる。
    fn carry(&mut self, mut t: Part, host: Id, by: Pt) {
        self.renew(&mut t);
        if let Some(text) = &mut t.text {
            text.host = Some(host);
        }
        t.id = self.new_id();
        t.pos = t.pos + by;
        self.parts.push(t);
    }

    /// 部品を、画像や寸法と一緒に写し取る。
    pub fn copy(&self, parts: &[Id]) -> Clip {
        let one = |id: &Id| {
            let p = self.part(*id)?.clone();
            let s = self.source(p.source).cloned();
            let decided = self.source_decided(p.source);
            Some((p, s, decided))
        };
        // 載せた文字も一緒に写す
        let carried = self
            .parts
            .iter()
            .filter(|t| !parts.contains(&t.id) && t.host().is_some_and(|h| parts.contains(&h)))
            .map(|t| t.id);
        let all: Vec<Id> = parts.iter().copied().chain(carried).collect();
        Clip(all.iter().filter_map(one).collect(), false)
    }

    /// 写し取った部品を置く。元の画像がこの作業にあれば使い、なければ画像も足す。
    pub fn paste(&mut self, clip: &Clip) -> Result<Vec<Id>, String> {
        let mut added: Vec<(Id, Id)> = Vec::new();
        let mut out = Vec::new();
        // (元の番号、置いた番号、動いた幅)。載せた文字は、部品を置いた後で載せる
        let mut placed: Vec<(Id, Id, Pt)> = Vec::new();
        let (carried, own): (Vec<_>, Vec<_>) = clip.0.iter().partition(|c| clip.carried(&c.0));
        for (p, source, decided) in own.into_iter().chain(carried) {
            let from = p.id;
            let mut p = p.clone();
            let here = self.source(p.source);
            p.source = match source {
                None if here.is_none() => p.source,
                None => 0,
                Some(s) if !clip.1 && here.is_some_and(|h| h.same_picture(s)) => s.id,
                Some(s) => match added.iter().find(|a| a.0 == s.id) {
                    Some(a) => a.1,
                    None => {
                        let id = self.new_id();
                        // 寸法が決まっていた物は、ほかの作業へ写しても寸法を保つ
                        let (mm, by) = match (&s.by, decided) {
                            (ScaleBy::Global, true) => (s.mm, ScaleBy::Known),
                            (ScaleBy::Global, false) => (self.global_mm, ScaleBy::Global),
                            _ => (s.mm, s.by.clone()),
                        };
                        self.sources.push(Source {
                            id,
                            mm,
                            by,
                            ..s.clone()
                        });
                        added.push((s.id, id));
                        self.fits()?;
                        id
                    }
                },
            };
            match p
                .host()
                .and_then(|h| placed.iter().find(|x| x.0 == h))
                .copied()
            {
                Some((_, host, by)) => self.carry(p, host, by),
                None => {
                    let was = p.pos;
                    let id = self.put_copy(p);
                    let now = self.part(id).map_or(was, |p| p.pos);
                    placed.push((from, id, now - was));
                    out.push(id);
                }
            }
        }
        // 同じ画像へ貼っても、部品の持つ跡は増えることがある
        self.brush_fits()?;
        Ok(out)
    }

    /// 部品の形に切り抜いた画像 (幅、高さ、RGBA)。形の外は透明。向きは作業シートで見えるとおり。
    ///
    /// 外形があれば外形で切り、カット線にした穴は抜く。なければ、切り抜いた枠で切る。
    pub fn cutout(&self, id: Id) -> Option<(u32, u32, Vec<u8>)> {
        let p = self.part(id)?;
        let pic = &self.look(p.source)?;
        let lines = |kind| {
            let on = p.lines.iter().filter(move |l| l.on && l.path.closed);
            on.filter(move |l| l.kind == kind)
                .map(|l| l.path.flatten(0.1))
        };
        let mut outer: Vec<Vec<Pt>> = lines(LineKind::Outer).collect();
        let mut holes: Vec<Vec<Pt>> = lines(LineKind::Hole).collect();
        if outer.is_empty() {
            holes.clear();
            outer.push(if p.crop.is_empty() {
                pic.bounds().corners().to_vec()
            } else {
                p.crop.clone()
            });
        }
        let to = self.to_sheet(p);
        let area = Rect::of(outer.iter().flatten().map(|q| to.apply(*q)))?;
        // 元の画像の細かさを保つ。大きすぎるときだけ縮める
        let (sx, sy) = self.scale_of(p);
        let k = (1.0 / sx.min(sy))
            .min((40e6 / (area.w() * area.h())).sqrt())
            .min(16_000.0 / area.w().max(area.h()));
        let size = |v: f64| (v * k).ceil().max(1.0) as u32;
        let (w, h) = (size(area.w()), size(area.h()));
        let m = to
            .then(&Affine::translate(area.min * -1.0))
            .then(&Affine::scale(k, k));
        let mut px = vec![0u8; w as usize * h as usize * 4];
        let mut mask = px.clone();
        Canvas { out: &mut px, w, h }.picture(pic, &m, None, None);
        let mut c = Canvas {
            out: &mut mask,
            w,
            h,
        };
        c.fill([0, 0, 0, 255]);
        for (rings, color) in [(&outer, [255; 4]), (&holes, [0, 0, 0, 255])] {
            for r in rings {
                let r: Vec<Pt> = r.iter().map(|q| m.apply(*q)).collect();
                c.polygon(&r, color);
            }
        }
        for (d, m) in px
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask.as_chunks::<4>().0)
        {
            d[3] = d[3].min(m[0]);
            if d[3] == 0 {
                *d = [0; 4];
            }
        }
        Some((w, h, px))
    }

    /// 選択枠 (切り抜いた範囲) を、そのままカット線にする。
    pub fn crop_to_line(&mut self, part: Id) -> Result<Id, String> {
        let p = self.part(part).ok_or("部品がありません。")?;
        if p.crop.is_empty() {
            return Err("この部品は切り抜いていません。先に囲んで切り抜いてください。".into());
        }
        let path = Path::poly(p.crop.iter().copied(), true);
        let id = self.new_id();
        let p = self.part_mut(part).expect("ある");
        // 枠で切るので、中で認識した線は使わない
        let mut lines: Vec<Line> = p
            .lines
            .iter()
            .cloned()
            .map(|l| Line {
                on: l.on && !l.traced,
                ..l
            })
            .collect();
        lines.push(Line {
            id,
            path,
            kind: LineKind::Outer,
            on: true,
            traced: false,
            edited: false,
            layer: None,
        });
        p.lines = Arc::new(lines);
        Ok(id)
    }

    /// 線を 1 本足す。`path` はシートの座標。閉じた線は、内側にあれば穴、閉じていない線は切り込み。
    pub fn add_line(&mut self, part: Id, path: &Path) -> Option<Id> {
        self.add_line_for(part, path, Work::Cut)
    }

    /// 道具を決めて線を 1 本足す。
    pub fn add_line_for(&mut self, part: Id, path: &Path, work: Work) -> Option<Id> {
        let id = self.new_id();
        let back = self.to_sheet(self.part(part)?).inverse()?;
        let p = self.part_mut(part)?;
        let mut lines = (*p.lines).clone();
        lines.push(Line {
            id,
            path: path.transform(&back, 1e-3),
            // すぐ下の set_work が決め直すように、カットでない種類で足す
            kind: LineKind::Pen,
            on: true,
            traced: false,
            edited: false,
            layer: None,
        });
        // 種類を決め直すのは足した線だけ。ほかの線の選び方は変えない
        set_work(&mut lines, &[id], work);
        p.lines = Arc::new(lines);
        Some(id)
    }

    /// 線の道具を変える。カットに戻した閉じた線は、内側にあれば穴になる。
    pub fn set_work(&mut self, part: Id, lines: &[Id], work: Work) {
        if let Some(p) = self.part_mut(part) {
            let all = Arc::make_mut(&mut p.lines);
            set_work(all, lines, work);
            for l in all.iter_mut().filter(|l| lines.contains(&l.id)) {
                l.on = true;
                l.edited |= l.traced;
            }
        }
    }

    /// 外形から `by` mm 内側に、道具 `work` の線を引く。広げる・縮めるを済ませた外形から測る。
    pub fn inset(&mut self, part: Id, by: f64, work: Work) -> Result<Vec<Id>, String> {
        if !(by > 0.0) {
            return Err("内側への幅は、0 より大きい値にしてください。".into());
        }
        let p = self.part(part).ok_or("部品を選んでください。")?;
        let back = self.to_local(p).inverse();
        let back = back.ok_or("部品の大きさが 0 です。")?;
        let outer: Vec<Path> = self
            .finished(p)
            .into_iter()
            .filter(|c| c.kind == LineKind::Outer && c.path.closed)
            .map(|c| c.path)
            .collect();
        if outer.is_empty() {
            return Err("この部品には、閉じた外形がありません。".into());
        }
        let made: Vec<Path> = outer
            .iter()
            .flat_map(|o| offset_cached(o, -by, p.finish.round))
            .map(|o| o.transform(&back, 1e-3))
            .collect();
        if made.is_empty() {
            return Err(format!(
                "型紙が小さくて、{by:.1} mm 内側には線を引けません。"
            ));
        }
        let kind = match work {
            Work::Cut => LineKind::Hole,
            Work::Half => LineKind::Half,
            Work::Pen => LineKind::Pen,
        };
        let new: Vec<Line> = made.into_iter().map(|l| self.drawn(l, kind)).collect();
        let ids = new.iter().map(|l| l.id).collect();
        Arc::make_mut(&mut self.part_mut(part).expect("ある").lines).extend(new);
        Ok(ids)
    }

    /// 線をミシン目 (`cut` mm 切って `keep` mm 残す) に置き換える。新しい線の番号を返す。
    /// 両端が切れるように、長さは割合を変えずに少し伸び縮みする。
    pub fn perforate(
        &mut self,
        part: Id,
        lines: &[Id],
        cut: f64,
        keep: f64,
    ) -> Result<Vec<Id>, String> {
        if !(cut > 0.0 && keep > 0.0) {
            return Err("切る長さと残す長さは、0 より大きい値にしてください。".into());
        }
        let p = self.part(part).ok_or("部品がありません。")?;
        let m = self.to_local(p);
        let back = m.inverse().ok_or("部品の大きさが 0 です。")?;
        let picked: Vec<&Line> = p.lines.iter().filter(|l| lines.contains(&l.id)).collect();
        // 外形や穴を細かく分けると、型紙の形がなくなる
        let shape = |l: &&Line| l.path.closed && l.kind.work() == Work::Cut;
        if picked.is_empty() || picked.iter().any(shape) {
            return Err("ミシン目にする、閉じていない線を選んでください。".into());
        }
        let mut made: Vec<(Path, LineKind, Name)> = Vec::new();
        for l in picked {
            let path = l.path.transform(&m, 1e-3);
            let len = path.length();
            // 閉じた線は、終わりの切れ目も入れて一周で割り切る
            let last = if path.closed { 0.0 } else { keep };
            let n = ((len + last) / (cut + keep)).round();
            if n < 2.0 {
                return Err(format!(
                    "線が短くて（{len:.1} mm）、ミシン目にできません。切る長さを短くしてください。"
                ));
            }
            if made.len() as f64 + n > MAX_MADE as f64 {
                return Err(TOO_MANY_LINES.into());
            }
            let k = len / (n * (cut + keep) - last);
            // 閉じていない線は、切り抜きの外形にはならない
            let kind = match l.kind.work() {
                Work::Cut => LineKind::Slit,
                _ => l.kind,
            };
            made.extend((0..n as usize).filter_map(|i| {
                let from = i as f64 * (cut + keep) * k;
                let dash = path.between(from, from + cut * k)?;
                Some((dash.transform(&back, 1e-3), kind, l.layer.clone()))
            }));
        }
        let new: Vec<Line> = made
            .into_iter()
            .map(|(path, kind, layer)| Line {
                layer,
                ..self.drawn(path, kind)
            })
            .collect();
        let ids = new.iter().map(|l| l.id).collect();
        let list = Arc::make_mut(&mut self.part_mut(part).expect("ある").lines);
        list.retain(|l| !lines.contains(&l.id));
        list.extend(new);
        Ok(ids)
    }

    fn drawn(&mut self, path: Path, kind: LineKind) -> Line {
        Line {
            id: self.new_id(),
            path,
            kind,
            on: true,
            traced: false,
            edited: false,
            layer: None,
        }
    }

    /// 選んだ線を、`step` (シートの上の mm) ずつずらして、元も入れて `count` 組にする。全部の線の番号を返す。
    pub fn repeat_lines(
        &mut self,
        part: Id,
        lines: &[Id],
        step: Pt,
        count: usize,
    ) -> Result<Vec<Id>, String> {
        if !(step.len() > 0.0) {
            return Err("間隔は、0 より大きい値にしてください。".into());
        }
        if count < 2 {
            return Err("本数は、元の線も入れて 2 以上にしてください。".into());
        }
        let p = self.part(part).ok_or("部品がありません。")?;
        let m = self.to_sheet(p);
        let back = m.inverse().ok_or("部品の大きさが 0 です。")?;
        let picked: Vec<Line> = p
            .lines
            .iter()
            .filter(|l| lines.contains(&l.id))
            .cloned()
            .collect();
        if picked.is_empty() {
            return Err("並べる線を選んでください。".into());
        }
        if picked.len().saturating_mul(count) > MAX_MADE {
            return Err(TOO_MANY_LINES.into());
        }
        let mut ids: Vec<Id> = picked.iter().map(|l| l.id).collect();
        let mut new = Vec::new();
        for i in 1..count {
            let by = m.then(&Affine::translate(step * i as f64)).then(&back);
            for l in &picked {
                let id = self.new_id();
                ids.push(id);
                new.push(Line {
                    id,
                    path: l.path.transform(&by, 1e-3),
                    traced: false,
                    edited: false,
                    ..l.clone()
                });
            }
        }
        Arc::make_mut(&mut self.part_mut(part).expect("ある").lines).extend(new);
        Ok(ids)
    }

    /// 線 1 本の幅と高さ (mm。部品を回す前の向き)。
    pub fn line_size(&self, part: Id, line: Id) -> Option<(f64, f64)> {
        let p = self.part(part)?;
        let b = p.line(line)?.path.bounds()?;
        let (sx, sy) = self.scale_of(p);
        Some((b.w() * sx, b.h() * sy))
    }

    /// 線 1 本だけの大きさを、真ん中を動かさずに変える。
    pub fn resize_line(
        &mut self,
        part: Id,
        line: Id,
        w: Option<f64>,
        h: Option<f64>,
        lock: bool,
    ) -> Result<(), String> {
        if [w, h].into_iter().flatten().any(|v| !(v > 0.0)) {
            return Err("幅と高さは、0 より大きい値にしてください。".into());
        }
        let (nw, nh) = self.line_size(part, line).ok_or("線がありません。")?;
        let k = |want: Option<f64>, now: f64| want.filter(|_| now > 1e-9).map(|v| v / now);
        let (mut kw, mut kh) = (k(w, nw), k(h, nh));
        if lock {
            let k = kw.or(kh);
            (kw, kh) = (k, k);
        }
        let (kw, kh) = (kw.unwrap_or(1.0), kh.unwrap_or(1.0));
        self.change_line(part, line, |path| {
            let c = path.bounds().map_or(pt(0.0, 0.0), |b| b.center());
            stretched(path, c, kw, kh, 1e-3)
        });
        Ok(())
    }

    /// 線 1 本を書き換える。
    pub fn change_line(&mut self, part: Id, line: Id, f: impl FnOnce(&Path) -> Path) {
        if let Some(p) = self.part_mut(part)
            && let Some(l) = Arc::make_mut(&mut p.lines)
                .iter_mut()
                .find(|l| l.id == line)
        {
            let new = f(&l.path);
            l.edited |= l.traced && new != l.path;
            l.path = new;
        }
    }

    /// 線を mm に直して整え、元の単位に戻す。動いた最大の幅 (mm) を返す。
    pub fn tidy(
        &mut self,
        part: Id,
        lines: &[Id],
        f: impl Fn(&Path) -> Tidied,
    ) -> Result<f64, String> {
        let p = self.part(part).ok_or("部品がありません。")?;
        if !self.decided(p) {
            return Err("先に縮尺を「切り抜き・配置」で決めてください。動いてよい幅を mm で決めるためです。".into());
        }
        let m = self.to_local(p);
        let back = m.inverse().ok_or("部品の大きさが 0 です。")?;
        let mut most = 0.0f64;
        let mut new = (*p.lines).clone();
        for l in new.iter_mut().filter(|l| lines.contains(&l.id)) {
            let t = f(&l.path.transform(&m, 1e-3));
            most = most.max(t.moved);
            let new = t.path.transform(&back, 1e-3);
            l.edited |= l.traced && t.moved > 1e-6;
            l.path = new;
        }
        self.part_mut(part).expect("ある").lines = Arc::new(new);
        Ok(most)
    }

    /// シートの上の点が、部品の上にあるか。
    pub fn hit(&self, p: &Part, at: Pt, near: f64) -> bool {
        let Some(u) = self.to_sheet(p).inverse().map(|m| m.apply(at)) else {
            return false;
        };
        // 文字は、画の間を押してもつかめる
        if p.text.is_some() {
            let (sx, sy) = self.scale_of(p);
            let reach = near / sx.min(sy).max(1e-12);
            return self.extent(p).is_some_and(|b| b.grow(reach).contains(u));
        }
        if let Some(pic) = self.picture(p) {
            let inside = if p.crop.is_empty() {
                pic.bounds().contains(u)
            } else {
                in_polygon(&p.crop, u)
            };
            if inside {
                return true;
            }
        }
        let (sx, sy) = self.scale_of(p);
        let reach = near / sx.min(sy).max(1e-12);
        p.lines.iter().any(|l| {
            l.path.bounds().is_some_and(|b| b.grow(reach).contains(u))
                && (l.path.dist(u) <= reach
                    || (l.path.closed && l.kind == LineKind::Outer && l.on && l.path.contains(u)))
        })
    }
}

/// `anchor` を動かさずに、横と縦を別々の倍率で伸ばす。円でなくなる円弧は折れ線にする。
pub fn stretched(path: &Path, anchor: Pt, kx: f64, ky: f64, tol: f64) -> Path {
    let m = Affine::translate(anchor * -1.0)
        .then(&Affine::scale(kx, ky))
        .then(&Affine::translate(anchor));
    path.transform(&m, tol)
}

/// 2 つの多角形の重なり。いくつかに分かれるときは、いちばん大きいもの。
fn clip(a: &[Pt], b: &[Pt]) -> Vec<Pt> {
    use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
    use i_overlay::float::single::SingleFloatOverlay;
    let ring = |p: &[Pt]| vec![p.iter().map(|q| [q.x, q.y]).collect::<Vec<_>>()];
    ring(a)
        .overlay_as::<i64>(&ring(b), OverlayRule::Intersect, FillRule::NonZero)
        .into_iter()
        .filter_map(|s| s.into_iter().next())
        .map(|r| r.into_iter().map(|q| pt(q[0], q[1])).collect::<Vec<_>>())
        .max_by(|a, b| {
            let area = |p: &Vec<Pt>| Path::poly(p.iter().copied(), true).area().abs();
            area(a).total_cmp(&area(b))
        })
        .unwrap_or_default()
}

/// 線ごとに、ほかの閉じた線の内側にあるか。
fn nested(lines: &[Line]) -> Vec<bool> {
    depths(lines).into_iter().map(|d| d > 0).collect()
}

/// 線ごとに、ほかの閉じた線の内側にあるか。
pub fn inside_others(paths: &[Path]) -> Vec<bool> {
    depths_of(paths).into_iter().map(|d| d > 0).collect()
}

/// 線ごとに、いくつの閉じた線に囲まれているか。
pub fn depths_of<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<usize> {
    let lines: Vec<Line> = paths
        .into_iter()
        .map(|p| Line {
            id: 0,
            path: p.clone(),
            kind: LineKind::Outer,
            on: true,
            traced: false,
            edited: false,
            layer: None,
        })
        .collect();
    depths(&lines)
}

fn depths(lines: &[Line]) -> Vec<usize> {
    let shapes: Vec<_> = lines
        .iter()
        .map(|l| {
            let b = l.path.bounds();
            let tol = b.map_or(1.0, |b| (b.w() + b.h()) * 1e-3);
            (
                b,
                l.path.closed.then(|| l.path.flatten(tol)),
                l.path.area().abs(),
            )
        })
        .collect();
    // 全部の組を比べると、線が何万本もある図面で固まる。囲めるのは同じ場所にある線だけなので、
    // 升目に分けて探す。広い線は、どこからも見る
    const CELLS: usize = 256;
    // ハーフカットとペンの線は、囲んでいても型紙の形にならない
    let closed = |k: &usize| {
        shapes[*k].1.is_some() && shapes[*k].2 > 0.0 && lines[*k].kind.work() == Work::Cut
    };
    let all = shapes.iter().filter_map(|s| s.0).reduce(Rect::union);
    let cell = |p: Pt| {
        let a = all.unwrap_or(Rect::new(p, p));
        let at = |v: f64, from: f64, len: f64| {
            ((v - from) / len.max(1e-9) * CELLS as f64).clamp(0.0, CELLS as f64 - 1.0) as usize
        };
        (at(p.x, a.min.x, a.w()), at(p.y, a.min.y, a.h()))
    };
    let mut grid: std::collections::HashMap<(usize, usize), Vec<usize>> = Default::default();
    let mut wide = Vec::new();
    for k in (0..lines.len()).filter(closed) {
        let Some(b) = shapes[k].0 else { continue };
        let (from, to) = (cell(b.min), cell(b.max));
        if (to.0 - from.0 + 1) * (to.1 - from.1 + 1) > 16 {
            wide.push(k);
            continue;
        }
        for x in from.0..=to.0 {
            for y in from.1..=to.1 {
                grid.entry((x, y)).or_default().push(k);
            }
        }
    }
    (0..lines.len())
        .map(|i| {
            let (Some(b), Some(at)) = (shapes[i].0, lines[i].path.v.first()) else {
                return 0;
            };
            let near = grid.get(&cell(at.p)).into_iter().flatten();
            near.chain(&wide)
                .filter(|k| {
                    let (o, poly, area) = &shapes[**k];
                    **k != i
                        && *area > shapes[i].2
                        && o.is_some_and(|o| o.contains_rect(&b))
                        && poly.as_ref().is_some_and(|poly| in_polygon(poly, at.p))
                })
                .count()
        })
        .collect()
}

/// 選んだ線の道具を決める。種類は、閉じているかと入れ子の深さで決める。
fn set_work(lines: &mut [Line], ids: &[Id], work: Work) {
    let kind = |closed: bool, depth: usize| match work {
        Work::Half => LineKind::Half,
        Work::Pen => LineKind::Pen,
        Work::Cut if !closed => LineKind::Slit,
        Work::Cut if depth % 2 == 1 => LineKind::Hole,
        Work::Cut => LineKind::Outer,
    };
    let picked = |l: &Line| ids.contains(&l.id);
    // もともとカットの線は、外形か穴かの選び方を変えない
    let change: Vec<bool> = lines
        .iter()
        .map(|l| picked(l) && (work != Work::Cut || l.kind.work() != Work::Cut))
        .collect();
    for (l, _) in lines.iter_mut().zip(&change).filter(|c| *c.1) {
        l.kind = kind(l.path.closed, 0);
        // 元のレイヤーのままでは、前の道具で動いてしまう
        l.layer = None;
    }
    if work == Work::Cut {
        for (i, d) in depths(lines).into_iter().enumerate() {
            if change[i] {
                lines[i].kind = kind(lines[i].path.closed, d);
            }
        }
    }
}

/// 図面や手で書いた線を、入れ子の深さで外形と穴に分ける。切り込み・ハーフカット・ペンは変えない。
pub fn classify(lines: &mut [Line]) {
    for (l, d) in depths(lines).into_iter().enumerate() {
        if !matches!(lines[l].kind, LineKind::Outer | LineKind::Hole) {
            continue;
        }
        lines[l].kind = if d % 2 == 1 {
            LineKind::Hole
        } else {
            LineKind::Outer
        };
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::raster::Stroke;
    use crate::raster::tests::paint;

    /// 直径 `d` 画素の黒い円を 1 つ写した画像。
    pub fn photo(d: f64) -> Image {
        let c = pt(300.0, 250.0);
        let pic = paint(600, 500, 30, 230, |p| p.dist(c) < d / 2.0);
        Image::new(vec![], pic, Shot::default(), Binarize::default())
    }

    fn width(d: &Doc, id: Id) -> f64 {
        d.size(d.part(id).unwrap()).unwrap().0
    }

    #[test]
    fn 縮尺が変わった画像の部品は_線を全部消し_画像のない部品の線は残す() {
        let mut d = Doc::new((1800.0, 1200.0));
        let (_, p) = d.add_image("1", photo(200.0), None);
        d.trace(p).unwrap();
        let ring = vec![(Path::rect(Rect::new(pt(0.0, 0.0), pt(100.0, 60.0))), true)];
        let q = d.add_lines("図面", ring, true).unwrap();
        // 縮尺と一緒に大きさが変わる、画像のない部品
        let s = d.part(q).unwrap().source;
        d.source_mut(s).unwrap().by = ScaleBy::Global;
        let (_, n) = d.rescale(|d| Ok(d.scale_all(2.0))).unwrap();
        assert_eq!(n, 1);
        assert!(d.part(p).unwrap().lines.is_empty());
        assert_eq!(d.part(q).unwrap().lines.len(), 1);
        assert!((width(&d, q) - 200.0).abs() < 1e-9);
    }

    #[test]
    fn 縮尺が変わらなければ_線を消さない() {
        let mut d = Doc::new((1800.0, 1200.0));
        let (_, p) = d.add_image("1", photo(200.0), None);
        d.trace(p).unwrap();
        d.rescale(|d| d.resize(p, Some(100.0), None, true)).unwrap();
        d.trace(p).unwrap();
        // 欄に出ている値 (小数 2 桁) を入れ直しても、縮尺は変えない
        let shown: f64 = crate::input::show(d.frame_size(d.part(p).unwrap()).unwrap().0)
            .parse()
            .unwrap();
        let (_, n) = d.rescale(|d| d.resize(p, Some(shown), None, true)).unwrap();
        assert_eq!(n, 0);
        let (_, n) = d.rescale(|d| Ok(d.scale_all(1.0))).unwrap();
        assert_eq!(n, 0);
        assert_eq!(d.part(p).unwrap().lines.len(), 1);
    }

    #[test]
    fn 別の作業へ貼った図面は_同じ番号と名前の図面があっても_寸法が変わらない() {
        let ring = || vec![(Path::rect(Rect::new(pt(0.0, 0.0), pt(100.0, 60.0))), true)];
        let mut a = Doc::new((1800.0, 1200.0));
        let p = a.add_lines("図面", ring(), true).unwrap();
        let clip = a.copy(&[p]).detached();
        let mut b = Doc::new((1800.0, 1200.0));
        let q = b.add_lines("図面", ring(), true).unwrap();
        assert_eq!(a.part(p).unwrap().source, b.part(q).unwrap().source);
        let s = b.part(q).unwrap().source;
        b.source_mut(s).unwrap().mm *= 2.0;
        let new = b.paste(&clip).unwrap()[0];
        assert!((width(&b, new) - 100.0).abs() < 1e-9, "{}", width(&b, new));
        assert!((width(&b, q) - 200.0).abs() < 1e-9);
    }

    #[test]
    fn 部品を写すと_画像も寸法も付いてきて_ほかの作業にも置ける() {
        let mut d = Doc::new((1800.0, 1200.0));
        let (s, p) = d.add_image("1", photo(200.0), None);
        d.trace(p).unwrap();
        d.resize(p, Some(100.0), None, true).unwrap();
        d.scale_all(2.0);
        let width = |d: &Doc, id| {
            let p = d.part(id).unwrap();
            d.finished(p)[0].path.bounds().unwrap().w()
        };
        let w = width(&d, p);
        let clip = d.copy(&[p]);
        // 同じ作業では、画像を増やさない
        let a = d.paste(&clip).unwrap()[0];
        assert_eq!(d.sources.len(), 1);
        assert!((width(&d, a) - w).abs() < 1e-9);
        let ids = |d: &Doc, id| d.part(id).unwrap().lines[0].id;
        assert_ne!(ids(&d, a), ids(&d, p));
        // 元の画像を消した後や、ほかの作業でも置ける
        d.remove_source(s);
        let b = d.paste(&clip).unwrap()[0];
        assert!((width(&d, b) - w).abs() < 1e-9 && d.decided(d.part(b).unwrap()));
        let mut other = Doc::new((1800.0, 1200.0));
        other.add_image("別", photo(100.0), None);
        let c = other.paste(&clip).unwrap()[0];
        assert!((width(&other, c) - w).abs() < 1e-9);
        assert_eq!(other.sources.len(), 2);
    }

    #[test]
    fn 画像の合計は_補正した後の画像も数えて_上限を確かめる() {
        let mut i = photo(100.0);
        let one = 600 * 500;
        assert_eq!(i.pixels(), one);
        i.tilt = Some(Tilt {
            corners: [
                pt(0.0, 0.0),
                pt(600.0, 0.0),
                pt(600.0, 500.0),
                pt(0.0, 500.0),
            ],
            w_mm: 120.0,
            h_mm: 100.0,
        });
        i.correct().unwrap();
        assert!(i.pixels() > one, "補正した後の画像を数えていない");
        // 同じ画像を何枚も入れた作業で、上限の前後を確かめる
        let mut d = Doc::new((1800.0, 1200.0));
        d.add_image("1", photo(100.0), None);
        let s = d.sources[0].clone();
        d.sources = vec![s; (MAX_TOTAL_PIXELS / one) as usize];
        assert!(d.fits().is_ok());
        d.sources.push(d.sources[0].clone());
        assert!(d.fits().is_err());
    }

    #[test]
    fn 線が非常に多い図面でも_外形と穴を数秒で見分ける() {
        let sq = |x: f64, y: f64, r: f64| {
            (
                Path::rect(Rect::new(pt(x - r, y - r), pt(x + r, y + r))),
                true,
            )
        };
        let mut all = vec![sq(500.0, 500.0, 600.0)];
        // 大きな枠の中に、穴のあいた小さな四角が 3 万個
        for i in 0..30_000 {
            let (x, y) = ((i % 200) as f64 * 5.0, (i / 200) as f64 * 5.0);
            all.extend([sq(x, y, 2.0), sq(x, y, 1.0)]);
        }
        let t = std::time::Instant::now();
        let mut d = Doc::new((1800.0, 1200.0));
        let id = d.add_lines("図面", all, true).unwrap();
        let mut lines = (*d.part(id).unwrap().lines).clone();
        classify(&mut lines);
        assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
        let holes = lines.iter().filter(|l| l.kind == LineKind::Hole).count();
        assert_eq!((lines.len(), holes), (60_001, 30_000));
    }

    #[test]
    fn 切り抜いた画像は_形の外と穴が透明になる() {
        let mut d = Doc::new((1800.0, 1200.0));
        let (_, p) = d.add_image("1", photo(200.0), None);
        d.trace(p).unwrap();
        let (w, h, px) = d.cutout(p).unwrap();
        let b = d.part(p).unwrap().lines[0].path.bounds().unwrap();
        assert!((w as f64 - b.w()).abs() < 2.0 && (h as f64 - b.h()).abs() < 2.0);
        let at = |px: &[u8], x: u32, y: u32| px[((y * w + x) * 4 + 3) as usize];
        assert_eq!(at(&px, w / 2, h / 2), 255);
        let c = b.center();
        d.add_line(p, &{
            let m = d.to_sheet(d.part(p).unwrap());
            Path::circle(m.apply(c), b.w() * m.mean_scale() * 0.2)
        });
        let lines = &mut d.part_mut(p).unwrap().lines;
        Arc::make_mut(lines).last_mut().unwrap().kind = LineKind::Hole;
        let (_, _, px) = d.cutout(p).unwrap();
        assert_eq!(at(&px, w / 2, h / 2), 0, "穴が抜けていない");
        assert_eq!(at(&px, w / 2, h / 8), 255);
    }

    #[test]
    fn 縮尺の違う_3_枚を並べて_まとめて認識しても_それぞれ実寸になる() {
        // T5
        let mut d = Doc::default();
        let mut parts = vec![];
        for (px, mm) in [(200.0, 50.0), (300.0, 50.0), (400.0, 80.0)] {
            let (s, p) = d.add_image("写真", photo(px), None);
            d.scale_source(
                s,
                pt(300.0 - px / 2.0, 250.0),
                pt(300.0 + px / 2.0, 250.0),
                mm,
            )
            .unwrap();
            parts.push((p, mm));
        }
        for (p, _) in &parts {
            assert_eq!(d.trace(*p).unwrap(), 1);
        }
        for (p, mm) in parts {
            assert!((width(&d, p) - mm).abs() < 0.1, "{} {mm}", width(&d, p));
        }
    }

    #[test]
    fn 個別に決めた寸法は_全体を変えても保たれる() {
        // T7
        let mut d = Doc::default();
        let (_, a) = d.add_image("1", photo(200.0), None);
        let (_, b) = d.add_image("2", photo(200.0), None);
        d.resize(a, Some(70.0), None, true).unwrap();
        let before = width(&d, b);
        assert_eq!(d.scale_all(1.5), 1);
        assert!((width(&d, a) - 70.0).abs() < 1e-9);
        assert!((width(&d, b) - before * 1.5).abs() < 1e-9);
        // 全体の縮尺に戻せる
        d.follow_global(a);
        assert!((width(&d, a) - width(&d, b)).abs() < 1e-9);
    }

    #[test]
    fn 画像の縮尺を_2_点で決めると_その画像だけが変わる() {
        // T22・T25
        let mut d = Doc::default();
        let (s1, p1) = d.add_image("1", photo(200.0), None);
        let (_, p2) = d.add_image("2", photo(200.0), None);
        d.trace(p1).unwrap();
        d.trace(p2).unwrap();
        let other = width(&d, p2);
        assert!(!d.decided(d.part(p1).unwrap()));
        d.scale_source(s1, pt(200.0, 250.0), pt(400.0, 250.0), 100.0)
            .unwrap();
        assert!((width(&d, p1) - 100.0).abs() < 0.2);
        assert_eq!(width(&d, p2), other);
        assert!(d.decided(d.part(p1).unwrap()) && !d.decided(d.part(p2).unwrap()));
        assert_eq!(d.scale_all(2.0), 1);
        assert!((width(&d, p1) - 100.0).abs() < 0.2);
        assert!(
            d.scale_source(s1, pt(1.0, 1.0), pt(1.0, 1.0), 100.0)
                .is_err()
        );
    }

    #[test]
    fn 縦横比を外すと_幅と高さを別々に変えられる() {
        let mut d = Doc::default();
        let (_, p) = d.add_image("1", photo(200.0), None);
        d.resize(p, Some(60.0), Some(30.0), false).unwrap();
        let (w, h) = d.frame_size(d.part(p).unwrap()).unwrap();
        assert!((w - 60.0).abs() < 1e-9 && (h - 30.0).abs() < 1e-9);
        d.resize(p, Some(120.0), None, true).unwrap();
        assert!((d.frame_size(d.part(p).unwrap()).unwrap().1 - 60.0).abs() < 1e-9);
        // 横倒しにしても、見えている向きの幅が変わる
        d.part_mut(p).unwrap().rot = 90.0;
        d.resize(p, Some(90.0), None, false).unwrap();
        let b = d.bounds(d.part(p).unwrap()).unwrap();
        assert!((b.w() - 90.0).abs() < 0.05, "{}", b.w());
        assert!(d.resize(p, Some(0.0), None, true).is_err());
    }

    #[test]
    fn 切り抜くと新しい部品になり_中の形だけを認識する() {
        let mut d = Doc::default();
        let pic = paint(600, 300, 30, 230, |p| {
            p.dist(pt(150.0, 150.0)) < 80.0 || p.dist(pt(450.0, 150.0)) < 60.0
        });
        let (_, whole) = d.add_image(
            "2 つ",
            Image::new(vec![], pic, Shot::default(), Binarize::default()),
            None,
        );
        let m = d.to_sheet(d.part(whole).unwrap());
        let region: Vec<Pt> = [(320.0, 20.0), (590.0, 20.0), (590.0, 280.0), (320.0, 280.0)]
            .map(|(x, y)| m.apply(pt(x, y)))
            .to_vec();
        let p = d.crop(whole, &region).unwrap();
        assert!(d.part(whole).unwrap().origin);
        assert_eq!(d.trace(p).unwrap(), 1);
        let mm = d.global_mm;
        assert!((width(&d, p) - 120.0 * mm).abs() < 0.6 * mm);
        // もとの部品と重ならない所に置かれる
        let (a, b) = (
            d.bounds(d.part(whole).unwrap()).unwrap(),
            d.bounds(d.part(p).unwrap()).unwrap(),
        );
        assert!(!a.touches(&b));
        // 選択枠をカット線にすると、認識した線は使わなくなる
        d.crop_to_line(p).unwrap();
        let cut = d.finished(d.part(p).unwrap());
        assert_eq!(cut.len(), 1);
        assert!((cut[0].path.bounds().unwrap().w() - 270.0 * mm).abs() < 1e-6);
        assert!(
            d.crop(
                whole,
                &[pt(-50.0, -50.0), pt(-40.0, -50.0), pt(-40.0, -40.0)]
            )
            .is_err()
        );
    }

    #[test]
    fn 反転しても寸法は同じで_左右だけが逆になる() {
        // T16
        let mut d = Doc::default();
        let l = Path::poly(
            [
                (0., 0.),
                (100., 0.),
                (100., 20.),
                (30., 20.),
                (30., 60.),
                (0., 60.),
            ]
            .map(|(x, y)| pt(x, y)),
            true,
        );
        let id = d.add_lines("L 字", vec![(l, true)], true).unwrap();
        let shape = |d: &Doc| {
            let p = d.part(id).unwrap();
            d.finished(p)[0].path.transform(&p.placement(), 0.01)
        };
        let before = shape(&d);
        d.part_mut(id).unwrap().flip_x = true;
        let after = shape(&d);
        assert_eq!(before.bounds().unwrap(), after.bounds().unwrap());
        assert!((before.area().abs() - after.area().abs()).abs() < 1e-9);
        assert!(
            before.contains(pt(10.0, 50.0))
                && !after.contains(pt(10.0, 50.0))
                && after.contains(pt(90.0, 50.0))
        );
    }

    #[test]
    fn 読み込んだ図面は_外形と穴を見分けて_外形だけを使う() {
        let mut d = Doc::default();
        let c = |r| (Path::circle(pt(100.0, 100.0), r), true);
        let id = d
            .add_lines("図面", vec![c(20.0), c(50.0), c(10.0)], false)
            .unwrap();
        let kinds: Vec<_> = d
            .part(id)
            .unwrap()
            .lines
            .iter()
            .map(|l| (l.kind, l.on))
            .collect();
        assert_eq!(
            kinds,
            [
                (LineKind::Hole, false),
                (LineKind::Outer, true),
                (LineKind::Outer, true)
            ]
        );
        assert!(d.decided(d.part(id).unwrap()));
    }

    #[test]
    fn 広げる幅は_外形と穴で別にでき_元の線は残る() {
        let mut d = Doc::default();
        let ring = vec![
            (Path::circle(pt(0.0, 0.0), 50.0), true),
            (Path::circle(pt(0.0, 0.0), 25.0), true),
        ];
        let id = d.add_lines("輪", ring, true).unwrap();
        let p = d.part_mut(id).unwrap();
        Arc::make_mut(&mut p.lines)
            .iter_mut()
            .for_each(|l| l.on = true);
        p.finish = Finish {
            outer: 5.0,
            hole: -1.0,
            ..Finish::default()
        };
        let p = d.part(id).unwrap();
        let w: Vec<f64> = d
            .finished(p)
            .iter()
            .map(|c| c.path.bounds().unwrap().w())
            .collect();
        assert!((w[0] - 110.0).abs() < 1e-6 && (w[1] - 48.0).abs() < 1e-6);
        assert!((p.lines[0].path.bounds().unwrap().w() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn 穴もカット線にする設定で認識すると_穴が選ばれる() {
        let mut d = Doc::default();
        let c = pt(200.0, 200.0);
        let pic = paint(400, 400, 30, 230, |p| p.dist(c) < 150.0 && p.dist(c) > 60.0);
        let (_, id) = d.add_image(
            "輪",
            Image::new(vec![], pic, Shot::default(), Binarize::default()),
            None,
        );
        d.trace(id).unwrap();
        assert_eq!(d.finished(d.part(id).unwrap()).len(), 1);
        d.part_mut(id).unwrap().finish.holes = true;
        d.trace(id).unwrap();
        assert_eq!(d.finished(d.part(id).unwrap()).len(), 2);
    }

    #[test]
    fn 部品は左下から_重ならずにシートの中へ並ぶ() {
        let mut d = Doc::default();
        let rect = |w: f64, h: f64| vec![(Path::rect(Rect::new(pt(0.0, 0.0), pt(w, h))), true)];
        for (w, h) in [
            (300.0, 200.0),
            (500.0, 400.0),
            (900.0, 300.0),
            (700.0, 500.0),
        ] {
            d.add_lines("形", rect(w, h), false).unwrap();
        }
        let check = |d: &Doc| {
            let b: Vec<Rect> = d.parts.iter().map(|p| d.bounds(p).unwrap()).collect();
            let sheet = Rect::new(pt(0.0, 0.0), pt(1800.0, 1200.0));
            assert!(b.iter().all(|r| sheet.contains_rect(r)), "{b:?}");
            assert!((0..4).all(|i| (0..i).all(|k| !b[i].touches(&b[k]))));
            b[0]
        };
        let first = check(&d);
        assert_eq!((first.min.x, first.max.y), (20.0, 1180.0));
        d.parts.iter_mut().for_each(|p| p.pos = pt(400.0, 400.0));
        d.arrange();
        check(&d);
        // シートと同じ大きさの型紙は、余白なしで収まる
        let mut d = Doc::default();
        let id = d.add_lines("大", rect(1800.0, 1200.0), false).unwrap();
        assert_eq!(d.bounds(d.part(id).unwrap()).unwrap().min, pt(0.0, 0.0));
    }

    #[test]
    fn 部品の中に書いた円は穴になり_線だけの大きさも変えられる() {
        // OL-5・SC-2
        let mut d = Doc::default();
        let id = d
            .add_lines(
                "板",
                vec![(Path::rect(Rect::new(pt(0.0, 0.0), pt(200.0, 100.0))), true)],
                false,
            )
            .unwrap();
        d.part_mut(id).unwrap().rot = 90.0;
        let c = d.part(id).unwrap().pos;
        let hole = d.add_line(id, &Path::circle(c, 10.0)).unwrap();
        assert_eq!(d.part(id).unwrap().line(hole).unwrap().kind, LineKind::Hole);
        d.resize_line(id, hole, Some(50.0), None, true).unwrap();
        let (w, h) = d.line_size(id, hole).unwrap();
        assert!((w - 50.0).abs() < 1e-6 && (h - 50.0).abs() < 1e-6);
        assert!((width(&d, id) - 100.0).abs() < 1e-9, "外形は変わらない");
        let out = d
            .add_line(id, &Path::circle(c + pt(500.0, 0.0), 10.0))
            .unwrap();
        assert_eq!(d.part(id).unwrap().line(out).unwrap().kind, LineKind::Outer);
    }

    #[test]
    fn 縮尺を決めるまで_形を整えられない() {
        // T24
        let mut d = Doc::default();
        let (s, p) = d.add_image("1", photo(200.0), None);
        d.trace(p).unwrap();
        let ids: Vec<Id> = d.part(p).unwrap().lines.iter().map(|l| l.id).collect();
        let go = |d: &mut Doc| d.tidy(p, &ids, |l| crate::fit::regularize(l, 0.3));
        assert!(go(&mut d).unwrap_err().contains("先に縮尺"));
        d.scale_source(s, pt(200.0, 250.0), pt(400.0, 250.0), 50.0)
            .unwrap();
        assert!(go(&mut d).unwrap() <= 0.3);
        assert!(d.part(p).unwrap().lines[0].path.as_circle(1e-6).is_some());
    }

    #[test]
    fn 塗った跡と切り抜きの枠は_多すぎると断る() {
        // 1200 万画素の写真に、太さ 100 の跡 (2000 画素ずつ) を 500 回塗っても届かない
        let usual = crate::raster::Stroke {
            points: (0..=400).map(|k| pt(k as f64 * 5.0, 1500.0)).collect(),
            radius: 50.0,
            paint: true,
        };
        assert!(usual.work(4000, 3000) * 500 < MAX_BRUSH_WORK);
        // 太さ 2000 で、画像を何度も横切る
        let huge = crate::raster::Stroke {
            points: (0..2000)
                .map(|k| pt((k % 2) as f64 * 4000.0, 1500.0))
                .collect(),
            radius: 1000.0,
            paint: true,
        };
        assert!(huge.work(4000, 3000) > MAX_BRUSH_WORK);

        let mut d = Doc::default();
        d.add_lines(
            "線",
            vec![(Path::rect(Rect::new(pt(0.0, 0.0), pt(10.0, 10.0))), true)],
            false,
        );
        d.parts[0].crop = vec![pt(0.0, 0.0); MAX_CROP];
        assert!(d.check().is_ok());
        d.parts[0].crop.push(pt(0.0, 0.0));
        assert_eq!(d.check(), Err(TOO_FINE.into()));
    }

    /// 塗った跡のある画像と、そこから切り抜いていない 1 個の部品
    fn painted() -> (Doc, Id) {
        let mut d = Doc::default();
        let mut image = photo(200.0);
        image.bin.strokes.push(Stroke {
            points: vec![pt(40.0, 40.0), pt(120.0, 40.0)],
            radius: 20.0,
            paint: true,
        });
        let (_, p) = d.add_image("写真", image, Some(1.0));
        (d, p)
    }

    #[test]
    fn 部品の設定がなければ_画像の設定で認識し_書き出さない() {
        let (mut d, p) = painted();
        assert_eq!(d.trace(p).unwrap(), 2);
        let json = serde_json::to_string(&d).unwrap();
        for key in ["\"bin\":null", "silhouette", "edited"] {
            assert!(!json.contains(key), "{key}");
        }
        // 部品の設定は、その部品だけに効く
        let copy = d.duplicate(p).unwrap();
        d.part_mut(copy).unwrap().bin = Some(Arc::new(Binarize::default()));
        assert_eq!((d.trace(p).unwrap(), d.trace(copy).unwrap()), (2, 1));
    }

    #[test]
    fn 複製と貼り付けは設定を引き継ぎ_同じ跡は_1_回だけ数える() {
        let (mut d, p) = painted();
        let own = Arc::new(
            d.source(d.part(p).unwrap().source)
                .unwrap()
                .image
                .as_ref()
                .unwrap()
                .bin
                .clone(),
        );
        d.part_mut(p).unwrap().bin = Some(own.clone());
        let copy = d.duplicate(p).unwrap();
        assert_eq!(d.part(copy).unwrap().bin.as_ref(), Some(&own));
        let clip = d.copy(&[p]);
        let mut other = Doc::default();
        let added = other.paste(&clip).unwrap();
        assert_eq!(other.part(added[0]).unwrap().bin.as_ref(), Some(&own));
        let corners = d.bounds(d.part(p).unwrap()).unwrap().corners();
        let cut = d.crop(p, &corners).unwrap();
        assert_eq!(d.part(cut).unwrap().bin.as_ref(), Some(&own));
        // 上限の手前まで塗った作業は、複製をいくら作っても開ける
        let pic = d.picture(d.part(p).unwrap()).unwrap().clone();
        let stroke = Stroke {
            points: vec![pt(0.0, 0.0), pt(600.0, 500.0)],
            radius: 1000.0,
            paint: true,
        };
        let n = (MAX_BRUSH_WORK / 2 / stroke.work(pic.w(), pic.h())) as usize;
        let mut many = (*own).clone();
        many.strokes = vec![stroke.clone(); n];
        let many = Arc::new(many);
        d.part_mut(p).unwrap().bin = Some(many.clone());
        d.part_mut(copy).unwrap().bin = Some(many.clone());
        for _ in 0..3 {
            d.duplicate(p).unwrap();
        }
        d.brush_fits().unwrap();
        // 中身の違う跡が足されれば、数える
        let mut more = (*many).clone();
        more.strokes = vec![
            Stroke {
                radius: 999.0,
                ..stroke
            };
            n * 2
        ];
        d.part_mut(copy).unwrap().bin = Some(Arc::new(more));
        assert!(d.brush_fits().is_err());
    }

    #[test]
    fn 部品の設定の使えない値は断る() {
        let (mut d, p) = painted();
        let mut bin = Binarize::default();
        bin.strokes.push(Stroke {
            points: vec![pt(f64::NAN, 0.0)],
            radius: 1.0,
            paint: true,
        });
        d.part_mut(p).unwrap().bin = Some(Arc::new(bin));
        assert!(d.check().is_err());
    }

    #[test]
    fn シルエットは見た目だけを変え_認識は変わらない() {
        let (mut d, p) = painted();
        d.trace(p).unwrap();
        let before: Vec<Path> = d
            .part(p)
            .unwrap()
            .lines
            .iter()
            .map(|l| l.path.clone())
            .collect();
        let source = d.part(p).unwrap().source;
        let img = d.source_mut(source).unwrap().image.as_mut().unwrap();
        img.silhouette = Some(Binarize {
            invert: true,
            ..Binarize::default()
        });
        assert_ne!(
            d.look(source).unwrap().px(),
            d.picture(d.part(p).unwrap()).unwrap().px()
        );
        d.trace(p).unwrap();
        let after: Vec<Path> = d
            .part(p)
            .unwrap()
            .lines
            .iter()
            .map(|l| l.path.clone())
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn 手で直した線は印が付き_残すを選べば二重にならない() {
        let (mut d, p) = painted();
        d.trace(p).unwrap();
        let line = d.part(p).unwrap().lines[0].clone();
        d.change_line(p, line.id, |path| path.clone());
        assert!(!d.part(p).unwrap().lines[0].edited, "形を変えていない");
        d.change_line(p, line.id, |path| {
            path.transform(&Affine::translate(pt(3.0, 0.0)), 0.01)
        });
        let moved = d.part(p).unwrap().lines[0].clone();
        assert!(moved.edited);
        let found = Traced::of(&d.field(d.part(p).unwrap()).unwrap());
        d.put_traced(p, &found, true).unwrap();
        let lines = &d.part(p).unwrap().lines;
        assert_eq!(lines.len(), 2);
        assert!(lines.contains(&moved));
        d.put_traced(p, &found, false).unwrap();
        let lines = &d.part(p).unwrap().lines;
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| !l.edited));
    }

    #[test]
    fn 残す線は_対応する線_1_本だけを置き換える() {
        let (mut d, p) = painted();
        let square = |a: f64, hole, inner| Traced {
            path: Path::rect(Rect::new(pt(a, a), pt(100.0 - a, 100.0 - a))),
            hole,
            inner,
        };
        // 細い枠の形: 外形、その内側の穴、穴の中の島
        let found = vec![
            square(0.0, false, false),
            square(5.0, true, true),
            square(10.0, false, true),
        ];
        d.put_traced(p, &found, false).unwrap();
        let outer = d.part(p).unwrap().lines[0].id;
        d.change_line(p, outer, |path| {
            path.transform(&Affine::translate(pt(0.5, 0.0)), 0.01)
        });
        d.put_traced(p, &found, true).unwrap();
        assert_eq!(d.part(p).unwrap().lines.len(), 3, "島が消えた");
    }

    /// 画像の全体を `n` 回塗る量の跡
    fn heavy(d: &Doc, part: Id, work: u64) -> Binarize {
        let pic = d.picture(d.part(part).unwrap()).unwrap();
        let n = work / (pic.w() as u64 * pic.h() as u64 + 64);
        let mut bin = Binarize::default();
        bin.strokes.push(Stroke {
            points: (0..=n).map(|k| pt((k % 2) as f64 * 100.0, 50.0)).collect(),
            radius: 1e6,
            paint: true,
        });
        bin
    }

    #[test]
    fn 貼り付けで塗りの量が上限を超えるときは_断る() {
        let (mut d, p) = painted();
        let mut a = heavy(&d, p, MAX_BRUSH_WORK * 6 / 10);
        d.part_mut(p).unwrap().bin = Some(Arc::new(a.clone()));
        let clip = d.copy(&[p]);
        a.strokes[0].radius = 2e6;
        d.part_mut(p).unwrap().bin = Some(Arc::new(a));
        assert!(d.brush_fits().is_ok());
        let pasted = d.paste(&clip);
        assert!(
            pasted.is_err() || d.brush_fits().is_ok(),
            "開けない作業ができる"
        );
    }

    #[test]
    fn シルエットの絵も_画素の数と塗りの量に数える() {
        let (mut d, p) = painted();
        let source = d.part(p).unwrap().source;
        let look = heavy(&d, p, MAX_BRUSH_WORK * 2);
        let before = d.source(source).unwrap().image.as_ref().unwrap().pixels();
        let img = d.source_mut(source).unwrap().image.as_mut().unwrap();
        img.silhouette = Some(look);
        let one = img
            .pic
            .as_ref()
            .map(|p| p.w() as u64 * p.h() as u64)
            .unwrap();
        assert_eq!(img.pixels(), before + one);
        assert!(d.brush_fits().is_err());
    }

    #[test]
    fn まとめての認識は_終わらない量なら始める前に断り_同じ部品は同じ結果になる() {
        let (mut d, p) = painted();
        let copy = d.duplicate(p).unwrap();
        let found = d.trace_all(&[p, copy], false).unwrap();
        assert_eq!(found[0], found[1]);
        // 枠が少しずつ違う部品は、それぞれに跡を塗り直す
        let heavy = Arc::new(heavy(&d, p, MAX_BRUSH_WORK * 6 / 10));
        let mut parts = vec![p, copy];
        for _ in 0..3 {
            parts.push(d.duplicate(p).unwrap());
        }
        for (i, id) in parts.iter().enumerate() {
            let pic = d.picture(d.part(*id).unwrap()).unwrap().bounds();
            let part = d.part_mut(*id).unwrap();
            part.crop = pic.corners().to_vec();
            part.crop[0].x += i as f64 * 0.001;
            part.bin = Some(heavy.clone());
        }
        let before = d.part(p).unwrap().lines.clone();
        assert_eq!(d.trace_all(&parts, false), Err(TOO_MUCH.into()));
        assert_eq!(d.part(p).unwrap().lines, before);
    }

    fn plate() -> (Doc, Id) {
        let mut d = Doc::default();
        let r = Path::rect(Rect::new(pt(0.0, 0.0), pt(300.0, 200.0)));
        let p = d.add_lines("板", vec![(r, true)], true).unwrap();
        (d, p)
    }

    #[test]
    fn 開いた線を足すと切り込みになり_測る寸法は変わらない() {
        let (mut d, p) = plate();
        let l = Path::poly([pt(0.0, 50.0), pt(60.0, 50.0)], false);
        let id = d.add_line(p, &l).unwrap();
        let part = d.part(p).unwrap();
        assert_eq!(part.line(id).unwrap().kind, LineKind::Slit);
        let (w, h) = d.size(part).unwrap();
        assert!((w - 300.0).abs() < 1e-9 && (h - 200.0).abs() < 1e-9);
    }

    #[test]
    fn ミシン目は両端が切れて_決めた長さに近い() {
        let (mut d, p) = plate();
        // 回した部品でも、長さは mm で決まる
        d.part_mut(p).unwrap().rot = 30.0;
        let c = d.part(p).unwrap().pos;
        let l = Path::poly([c, c + pt(100.0, 0.0)], false);
        let id = d.add_line(p, &l).unwrap();
        let new = d.perforate(p, &[id], 5.0, 2.0).unwrap();
        let part = d.part(p).unwrap();
        assert!(part.line(id).is_none());
        // (100 + 2) / 7 = 14.6 なので 15 本
        assert_eq!(new.len(), 15);
        let m = d.to_sheet(part);
        let at = |i: usize| part.line(new[i]).unwrap().path.transform(&m, 1e-3);
        assert!(at(0).v[0].p.dist(c) < 1e-6);
        assert!(at(14).v[1].p.dist(c + pt(100.0, 0.0)) < 1e-6);
        let k = 100.0 / (15.0 * 5.0 + 14.0 * 2.0);
        assert!((at(3).length() - 5.0 * k).abs() < 1e-6);
        assert!((at(3).v[1].p.dist(at(4).v[0].p) - 2.0 * k).abs() < 1e-6);
        assert!(
            new.iter()
                .all(|i| part.line(*i).unwrap().kind == LineKind::Slit)
        );
    }

    #[test]
    fn ミシン目にできない線は_何も変えずに断る() {
        let (mut d, p) = plate();
        let outer = d.part(p).unwrap().lines[0].id;
        let short = Path::poly([pt(10.0, 50.0), pt(14.0, 50.0)], false);
        let short = d.add_line(p, &short).unwrap();
        let long = Path::poly([pt(0.0, 90.0), pt(300.0, 90.0)], false);
        let long = d.add_line(p, &long).unwrap();
        let before = d.part(p).unwrap().lines.clone();
        assert!(d.perforate(p, &[outer], 5.0, 2.0).is_err());
        assert!(d.perforate(p, &[long, short], 5.0, 2.0).is_err());
        assert!(d.perforate(p, &[long], 0.0, 2.0).is_err());
        assert!(d.perforate(p, &[long], 0.01, 0.01).is_err());
        assert!(d.perforate(p, &[], 5.0, 2.0).is_err());
        assert_eq!(before, d.part(p).unwrap().lines);
    }

    #[test]
    fn 等間隔に並べると_シートの向きで_決めた間隔になる() {
        let (mut d, p) = plate();
        d.part_mut(p).unwrap().rot = 90.0;
        let c = d.part(p).unwrap().pos;
        let l = Path::poly([c, c + pt(0.0, 5.0)], false);
        let id = d.add_line(p, &l).unwrap();
        let all = d.repeat_lines(p, &[id], pt(10.0, 0.0), 4).unwrap();
        assert_eq!((all.len(), all[0]), (4, id));
        let part = d.part(p).unwrap();
        let m = d.to_sheet(part);
        for (i, id) in all.iter().enumerate() {
            let q = m.apply(part.line(*id).unwrap().path.v[0].p);
            assert!(q.dist(c + pt(10.0 * i as f64, 0.0)) < 1e-6);
        }
        assert!(d.repeat_lines(p, &[id], pt(10.0, 0.0), 1).is_err());
        assert!(d.repeat_lines(p, &[id], pt(0.0, 0.0), 3).is_err());
        assert!(d.repeat_lines(p, &[id], pt(1.0, 0.0), 100_000).is_err());
    }

    #[test]
    fn 線の道具を変えると_種類が決まり直す() {
        let (mut d, p) = plate();
        let hole = d.add_line(p, &Path::circle(pt(50.0, 50.0), 5.0)).unwrap();
        let kind = |d: &Doc| d.part(p).unwrap().line(hole).unwrap().kind;
        assert_eq!(kind(&d), LineKind::Hole);
        d.set_work(p, &[hole], Work::Pen);
        assert_eq!(kind(&d), LineKind::Pen);
        d.set_work(p, &[hole], Work::Half);
        assert_eq!(kind(&d), LineKind::Half);
        d.set_work(p, &[hole], Work::Cut);
        assert_eq!(kind(&d), LineKind::Hole);
        // もともとカットの線は、手で選んだ外形か穴かを変えない
        let lines = Arc::make_mut(&mut d.part_mut(p).unwrap().lines);
        lines.iter_mut().find(|l| l.id == hole).unwrap().kind = LineKind::Outer;
        d.set_work(p, &[hole], Work::Cut);
        assert_eq!(kind(&d), LineKind::Outer);
    }

    #[test]
    fn ミシン目と等間隔は_元の線の道具を引き継ぐ() {
        for (work, kind) in [(Work::Half, LineKind::Half), (Work::Pen, LineKind::Pen)] {
            let (mut d, p) = plate();
            let l = Path::rect(Rect::new(pt(10.0, 10.0), pt(50.0, 30.0)));
            let id = d.add_line_for(p, &l, work).unwrap();
            let two = d.repeat_lines(p, &[id], pt(0.0, 25.0), 2).unwrap();
            // 閉じた線も破線にできる。一周 120 mm を 8 mm ずつに割る
            let new = d.perforate(p, &two, 5.0, 3.0).unwrap();
            assert_eq!(new.len(), 30);
            let part = d.part(p).unwrap();
            for i in &new {
                let l = part.line(*i).unwrap();
                assert!(l.kind == kind && !l.path.closed);
                assert!((l.path.length() - 5.0).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn 外形の内側に線を引く() {
        let (mut d, p) = plate();
        let before = d.size(d.part(p).unwrap()).unwrap();
        d.part_mut(p).unwrap().finish.outer = 2.0;
        let ids = d.inset(p, 7.0, Work::Pen).unwrap();
        assert_eq!(ids.len(), 1);
        let (w, h) = d.line_size(p, ids[0]).unwrap();
        // 2 mm 広げた外形から 7 mm 内側
        assert!((w - (before.0 - 10.0)).abs() < 0.01 && (h - (before.1 - 10.0)).abs() < 0.01);
        assert_eq!(d.part(p).unwrap().line(ids[0]).unwrap().kind, LineKind::Pen);
        assert_eq!(d.size(d.part(p).unwrap()).unwrap(), before);
        assert!(d.inset(p, 0.0, Work::Pen).is_err());
        assert!(d.inset(p, 1e4, Work::Pen).is_err());
    }
}
