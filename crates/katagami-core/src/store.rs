//! 作業ファイル・自動保存・設定。

use crate::doc::{Doc, Image, LineKind};
use crate::pdf::guard;
use crate::photo::{Lens, MAX_FILE, MAX_TOTAL_BYTES, MAX_TOTAL_PIXELS, TOO_MANY, open};
use crate::print::Print;
use crate::raster::Binarize;
use crate::rule::Rule;
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const EXT: &str = "katagami";
/// 読める形式の番号。2 で切り込み、3 でハーフカットとペンを足した
const FORMAT: u32 = 3;

/// 保存する形式の番号。前の版でも開けるように、新しい物を使っていなければ上げない。
fn format_of(doc: &Doc) -> u32 {
    let lines = doc.parts.iter().flat_map(|p| p.lines.iter());
    lines
        .map(|l| match l.kind {
            LineKind::Outer | LineKind::Hole => 1,
            LineKind::Slit => 2,
            LineKind::Half | LineKind::Pen => 3,
        })
        .max()
        .unwrap_or(1)
}

/// 材料ごとの実測補正。出力の長さに掛ける倍率。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub name: String,
    pub x: f64,
    pub y: f64,
}

impl Material {
    pub fn plain() -> Material {
        Material {
            name: "補正なし".into(),
            x: 1.0,
            y: 1.0,
        }
    }
    /// この補正で切った物の、正しい寸法と実測値から、新しい補正を作る。
    pub fn measured(
        &self,
        name: &str,
        want: (f64, f64),
        got: (f64, f64),
    ) -> Result<Material, String> {
        if name.trim().is_empty() {
            return Err("材料の名前を入れてください。".into());
        }
        if [want.0, want.1, got.0, got.1].iter().any(|v| !(*v > 0.0)) {
            return Err("寸法は、0 より大きい値を mm で入れてください。".into());
        }
        let (x, y) = (self.x * want.0 / got.0, self.y * want.1 / got.1);
        if [x, y].iter().any(|k| (k - 1.0).abs() > 0.05) {
            return Err("実測値が 5% より大きく違います。測り間違いか、制御ソフトの単位（mm）を確かめてください。".into());
        }
        Ok(Material {
            name: name.trim().into(),
            x,
            y,
        })
    }
}

/// 登録した紙の大きさ。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaperSize {
    pub name: String,
    pub w: f64,
    pub h: f64,
}

/// 登録できる大きさ (mm)、数、名前の長さ
pub const SIZE_SIDE: std::ops::RangeInclusive<f64> = 20.0..=5_000.0;
pub const MAX_SIZES: usize = 30;
pub const MAX_SIZE_NAME: usize = 40;
/// カット範囲と作業シートに登録できる大きさ (mm)。作業シートは、狭いほうを 50 からにする
pub const AREA_SIDE: std::ops::RangeInclusive<f64> = 20.0..=20_000.0;
pub const SHEET_SIDE: std::ops::RangeInclusive<f64> = 50.0..=20_000.0;
/// 初めにある登録の名前
pub const STANDARD: &str = "標準";

/// DXF の出力の、新しい作業での初期値。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DxfDefault {
    pub paper: (f64, f64),
    pub paper_choice: String,
    pub overlap: f64,
    pub mark_len: f64,
    pub mark_count: usize,
    pub mark_inset: f64,
    pub material: String,
    pub only_selected: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 機械が切れる範囲 (幅、高さ)
    pub range: (f64, f64),
    pub sheet: (f64, f64),
    pub paper: (f64, f64),
    /// 分けるときに選んでいる紙の名前。空なら `paper` の大きさから決める
    pub paper_choice: String,
    /// 登録した紙の大きさ
    pub sizes: Vec<PaperSize>,
    /// 「自動」で使わない紙の名前
    pub auto_skip: Vec<String>,
    pub overlap: f64,
    pub mark_len: f64,
    pub mark_count: usize,
    pub mark_inset: f64,
    pub min_len: f64,
    pub bin: Binarize,
    pub label_height: f64,
    pub lock_ratio: bool,
    /// シートに寸法線を出すか
    pub show_dims: bool,
    /// 明るい画面にするか。決めていなければ暗い画面
    pub light: bool,
    pub materials: Vec<Material>,
    pub material: String,
    pub lenses: Vec<Lens>,
    pub folder: PathBuf,
    /// 登録したカット範囲と作業シート。`range` と `sheet` は、今の作業で使っている大きさ
    pub ranges: Vec<PaperSize>,
    pub range_default: String,
    pub sheets: Vec<PaperSize>,
    pub sheet_default: String,
    /// パターンの保存先。空なら、ソフトと同じ場所
    pub pattern_dir: PathBuf,
    /// 出力の初期値。決めていなければ、DXF は最後に使った値、PDF は決まった値で始まる
    pub dxf_default: Option<DxfDefault>,
    pub pdf_default: Option<Print>,
    /// 線の分け方と、DXF に出す線 (カット、ハーフカット、ペン)
    pub rule: Rule,
    pub works: [bool; 3],
    /// 見終えた案内の名前
    pub guide_seen: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            range: (1500.0, 1200.0),
            sheet: (1800.0, 1200.0),
            paper: (1500.0, 1200.0),
            paper_choice: String::new(),
            sizes: Vec::new(),
            auto_skip: vec!["A2".into()],
            overlap: 10.0,
            mark_len: 5.0,
            mark_count: 2,
            mark_inset: 20.0,
            min_len: 0.5,
            bin: Binarize::default(),
            label_height: 15.0,
            lock_ratio: true,
            show_dims: true,
            light: false,
            materials: vec![],
            material: String::new(),
            lenses: vec![],
            folder: PathBuf::new(),
            ranges: vec![],
            range_default: String::new(),
            sheets: vec![],
            sheet_default: String::new(),
            pattern_dir: PathBuf::new(),
            dxf_default: None,
            pdf_default: None,
            rule: Rule::default(),
            works: [true; 3],
            guide_seen: vec![],
        }
    }
}

impl Settings {
    pub fn material(&self) -> Material {
        self.materials
            .iter()
            .find(|m| m.name == self.material)
            .cloned()
            .unwrap_or_else(Material::plain)
    }
    /// 同じ名前があれば置き換える。
    pub fn put_material(&mut self, m: Material) {
        self.material = m.name.clone();
        self.materials.retain(|x| x.name != m.name);
        self.materials.push(m);
    }
    pub fn put_lens(&mut self, l: Lens) {
        self.lenses.retain(|x| x.name != l.name);
        self.lenses.push(l);
    }
    /// 読めないときは初期値にする。壊れたファイルは、別の名前で残す。
    pub fn load(path: &Path) -> (Settings, Option<String>) {
        let Ok(text) = std::fs::read(path) else {
            return (Settings::default(), None);
        };
        match serde_json::from_slice::<Settings>(&text) {
            Ok(mut s) => {
                s.tidy();
                (s, None)
            }
            Err(_) => {
                let mut bak = path.as_os_str().to_os_string();
                bak.push(".bak");
                let kept = std::fs::rename(path, &bak).is_ok();
                let tail = if kept {
                    "壊れたファイルは、settings.json.bak として残しています。"
                } else {
                    "壊れたファイルは、残せませんでした。"
                };
                (
                    Settings::default(),
                    Some(format!(
                        "設定ファイルが壊れていたので、初期値で始めました。{tail}"
                    )),
                )
            }
        }
    }
    /// 手で書き換えた値のうち、使えない物を捨てる。範囲は、登録するときと同じかそれより広い。
    fn tidy(&mut self) {
        // 相対の場所は、起動した場所しだいで別のフォルダになる。初めの場所に戻す
        if !self.pattern_dir.is_absolute() {
            self.pattern_dir = PathBuf::new();
        }
        // このソフトは跡を設定に残さない。あれば、取り込む画像すべてに塗られる
        self.bin.strokes.clear();
        self.sizes.retain(|s| {
            SIZE_SIDE.contains(&s.w)
                && SIZE_SIDE.contains(&s.h)
                && s.name.chars().count() <= MAX_SIZE_NAME
        });
        self.sizes.truncate(MAX_SIZES);
        self.guide_seen.truncate(20);
        // 補正の倍率が 0 などだと、寸法のつぶれた型紙ができる
        let fine = |v: f64| v > 0.5 && v < 2.0;
        self.materials.retain(|m| fine(m.x) && fine(m.y));
        let factory = Settings::default();
        let side = |v: (f64, f64), of: &std::ops::RangeInclusive<f64>| {
            of.contains(&v.0) && of.contains(&v.1)
        };
        // 今の大きさは、数の欄で入れられる値をそのまま残し、つぶれた値だけを戻す
        let plus = |v: (f64, f64)| v.0 > 0.0 && v.1 > 0.0 && v.0 < 1e9 && v.1 < 1e9;
        if !plus(self.range) {
            self.range = factory.range;
        }
        if !side(self.sheet, &SHEET_SIDE) {
            self.sheet = factory.sheet;
        }
        for (list, of) in [
            (&mut self.ranges, AREA_SIDE),
            (&mut self.sheets, SHEET_SIDE),
        ] {
            let mut names: Vec<String> = Vec::new();
            list.retain(|s| {
                let fine = side((s.w, s.h), &of)
                    && !s.name.trim().is_empty()
                    && s.name.chars().count() <= MAX_SIZE_NAME
                    && !names.contains(&s.name);
                names.push(s.name.clone());
                fine
            });
            list.truncate(MAX_SIZES);
        }
        if self.dxf_default.as_ref().is_some_and(|d| {
            !(plus(d.paper) && (0.0..=1000.0).contains(&d.overlap) && d.mark_len >= 0.5)
                || !(2..=20).contains(&d.mark_count)
                || !(0.0..1e9).contains(&d.mark_inset)
        }) {
            self.dxf_default = None;
        }
        if self.rule.check().is_err() {
            self.rule = factory.rule;
        }
        if let Some(p) = &mut self.pdf_default {
            p.sheets.clear();
            p.moved = false;
            if p.check().is_err() {
                self.pdf_default = None;
            }
        }
    }
    /// カット範囲と作業シートの登録が 1 つはあり、初期値がその中の 1 つになるようにする。
    /// 登録のない設定 (古い版の物) は、今の大きさを「標準」にする。
    pub fn normalize(&mut self) {
        for (list, default, now) in [
            (&mut self.ranges, &mut self.range_default, self.range),
            (&mut self.sheets, &mut self.sheet_default, self.sheet),
        ] {
            if list.is_empty() {
                list.push(PaperSize {
                    name: STANDARD.into(),
                    w: now.0,
                    h: now.1,
                });
            }
            if !list.iter().any(|s| s.name == *default) {
                default.clone_from(&list[0].name);
            }
        }
    }
    /// 新しい作業を始めるときに、初期値を今の値へ写す。
    pub fn start_new(&mut self) {
        self.normalize();
        let size = |list: &[PaperSize], name: &str| {
            list.iter().find(|s| s.name == name).map(|s| (s.w, s.h))
        };
        if let Some(v) = size(&self.ranges, &self.range_default) {
            self.range = v;
        }
        if let Some(v) = size(&self.sheets, &self.sheet_default) {
            self.sheet = v;
        }
        if let Some(d) = self.dxf_default.clone() {
            self.paper = d.paper;
            self.paper_choice = d.paper_choice;
            self.overlap = d.overlap;
            self.mark_len = d.mark_len;
            self.mark_count = d.mark_count;
            self.mark_inset = d.mark_inset;
            self.material = d.material;
        }
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        write_file(path, &text)
    }
}

/// 設定と自動保存を置くフォルダ。
pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("katagami-dxf")
}

/// 別の名前で書いてから入れ替える。途中で止まっても、前のファイルが残る。
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let say = |e: std::io::Error| {
        let reason = match e.kind() {
            std::io::ErrorKind::PermissionDenied => {
                "書き込みが許されていないか、ほかのソフトで開いています。".to_string()
            }
            std::io::ErrorKind::NotFound => "保存先のフォルダがありません。".into(),
            std::io::ErrorKind::StorageFull => "ディスクの空きが足りません。".into(),
            _ => format!("({e})"),
        };
        format!(
            "「{}」を保存できませんでした。{reason}",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    };
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(say)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        say(e)
    })
}

#[derive(Serialize, Deserialize)]
struct Head {
    format: u32,
    doc: Doc,
}

/// 作業の全部を 1 つのファイルにまとめる。元の画像もそのまま入れる。
pub fn pack(doc: &Doc) -> Result<Vec<u8>, String> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let fail = |e: &dyn std::fmt::Display| format!("作業ファイルを作れませんでした。({e})");
    doc.check().map_err(|e| fail(&e))?;
    let opt = |m| {
        zip::write::SimpleFileOptions::default()
            .compression_method(m)
            .large_file(true)
    };
    zip.start_file("doc.json", opt(zip::CompressionMethod::Deflated))
        .map_err(|e| fail(&e))?;
    let head = Head {
        format: format_of(doc),
        doc: doc.clone(),
    };
    let text = serde_json::to_vec(&head).map_err(|e| fail(&e))?;
    if text.len() as u64 > MAX_FILE {
        return Err(fail(&"線が多すぎます"));
    }
    zip.write_all(&text).map_err(|e| fail(&e))?;
    for s in &doc.sources {
        if let Some(i) = &s.image {
            // 写真はもう圧縮されているので、そのまま入れる
            zip.start_file(
                format!("image/{}", s.id),
                opt(zip::CompressionMethod::Stored),
            )
            .map_err(|e| fail(&e))?;
            zip.write_all(&i.file).map_err(|e| fail(&e))?;
        }
    }
    Ok(zip.finish().map_err(|e| fail(&e))?.into_inner())
}

pub fn unpack(bytes: &[u8]) -> Result<Doc, String> {
    guard(|| unpack_inner(bytes))
}

fn unpack_inner(bytes: &[u8]) -> Result<Doc, String> {
    let bad = || {
        "作業ファイルを開けませんでした。壊れているか、このソフトのファイルではありません。"
            .to_string()
    };
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| bad())?;
    let mut left = MAX_TOTAL_BYTES;
    let mut entry = |name: &str| {
        let out = entry(&mut zip, name, MAX_FILE.min(left)).ok_or_else(bad)?;
        // 線のデータは合計に数えない (取り込むときの上限と合わせる)
        if name != "doc.json" {
            left -= out.len() as u64;
        }
        Ok::<_, String>(out)
    };
    let text = entry("doc.json")?;
    #[derive(Deserialize)]
    struct Version {
        format: u32,
    }
    let v: Version = serde_json::from_slice(&text).map_err(|_| bad())?;
    if v.format > FORMAT {
        return Err("新しい版で保存した作業ファイルです。このソフトを新しくしてください。".into());
    }
    let mut doc = serde_json::from_slice::<Head>(&text)
        .map_err(|_| bad())?
        .doc;
    doc.repair().map_err(|e| format!("{}({e})", bad()))?;
    let mut pixels = 0;
    for s in &mut doc.sources {
        let id = s.id;
        let Some(i) = &mut s.image else { continue };
        let file = entry(&format!("image/{id}"))?;
        restore(i, file).map_err(|e| {
            format!(
                "作業ファイルの中の画像「{}」を開けませんでした。{e}",
                s.name
            )
        })?;
        pixels += i.pixels();
        if pixels > MAX_TOTAL_PIXELS {
            return Err(TOO_MANY.into());
        }
    }
    doc.brush_fits()?;
    Ok(doc)
}

/// 中身を 1 つ読む。小さなファイルが、開くと何十 GB にもふくらむ細工があるので、`limit` を超えたら断る。
fn entry(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str, limit: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let file = zip.by_name(name).ok()?;
    file.take(limit + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= limit).then_some(out)
}

fn restore(i: &mut Image, file: Vec<u8>) -> Result<(), String> {
    let (pic, _) = open(&file)?;
    i.file = Arc::new(file);
    i.raw = Some(Arc::new(pic));
    i.correct().map(|_| ())
}

/// 貼り付けた画像など、ファイルのない画像を PNG にする。
pub fn to_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    image::write_buffer_with_format(
        &mut Cursor::new(&mut out),
        rgba,
        w,
        h,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|_| "画像を保存できる形にできませんでした。".to_string())?;
    Ok(out)
}

/// 自動保存。動いている間は印のファイルを置き、正常に終わったら消す。
pub struct AutoSave {
    dir: PathBuf,
    name: String,
    /// 使っている間は開いたままにして、ほかの窓から消せないようにする
    lock: Option<std::fs::File>,
}

impl AutoSave {
    /// 前に異常終了した作業があれば、一緒に返す。
    pub fn start(dir: &Path) -> (AutoSave, Vec<PathBuf>) {
        let _ = std::fs::create_dir_all(dir);
        let mut left = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "lock") {
                // まだ使っている窓の印は、消せない。ウイルス対策などが一瞬つかんでいるだけのこともあるので、少し待って試し直す
                let gone = (0..6).any(|i| {
                    if i > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(40));
                    }
                    std::fs::remove_file(&p).is_ok()
                });
                if gone {
                    let saved = p.with_extension(EXT);
                    if saved.exists() {
                        left.push(saved);
                    }
                }
            } else if p.extension().is_some_and(|x| x == EXT)
                && !p.with_extension("lock").exists()
                && !left.contains(&p)
            {
                left.push(p);
            }
        }
        left.sort();
        left.dedup();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let name = format!("{stamp}-{}", std::process::id());
        let path = dir.join(format!("{name}.lock"));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.share_mode(0);
        }
        (
            AutoSave {
                dir: dir.into(),
                name,
                lock: o.open(path).ok(),
            },
            left,
        )
    }
    pub fn file(&self) -> PathBuf {
        self.dir.join(format!("{}.{EXT}", self.name))
    }
    /// 正常に終わるとき。自分の分だけを消す。
    pub fn finish(&mut self) {
        self.lock = None;
        let _ = std::fs::remove_file(self.dir.join(format!("{}.lock", self.name)));
        let _ = std::fs::remove_file(self.file());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cut::Split;
    use crate::geom::pt;
    use crate::photo::{Shot, Tilt};
    use crate::print::{Facing, Paper};
    use crate::rule::Work;

    /// ソフトの名前が変わっても、前の版の設定と自動保存をそのまま使う
    #[test]
    fn 設定の場所は_名前を変えても動かさない() {
        assert!(data_dir().ends_with("katagami-dxf"));
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("katagami_store_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn work() -> Doc {
        let mut d = Doc::default();
        let px: Vec<u8> = (0..200 * 150)
            .flat_map(|i| {
                let p = pt((i % 200) as f64, (i / 200) as f64);
                let g = if p.dist(pt(100.0, 75.0)) < 40.0 {
                    30
                } else {
                    230
                };
                [g, g, g, 255]
            })
            .collect();
        let file = to_png(200, 150, &px).unwrap();
        let (pic, shot) = open(&file).unwrap();
        let mut image = Image::new(file, pic, shot, Binarize::default());
        image.tilt = Some(Tilt {
            corners: [
                pt(10.0, 10.0),
                pt(190.0, 12.0),
                pt(188.0, 140.0),
                pt(12.0, 138.0),
            ],
            w_mm: 90.0,
            h_mm: 64.0,
        });
        let mm = image.correct().unwrap();
        let (_, p) = d.add_image("写真 髙", image, mm);
        d.trace(p).unwrap();
        let part = d.part_mut(p).unwrap();
        part.rot = 30.0;
        part.split = Some(Split {
            x: vec![],
            y: vec![],
            paper: (10.0, 10.0),
            mark_len: 5.0,
            mark_count: 2,
            mark_inset: 1.0,
        });
        d
    }

    #[test]
    fn 作業を保存して開くと_元の画像も含めて同じに戻る() {
        let d = work();
        let r = unpack(&pack(&d).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            serde_json::to_string(&d).unwrap()
        );
        let img = |d: &Doc| d.sources[0].image.clone().unwrap();
        assert_eq!(img(&r).file, img(&d).file);
        // 補正後の画像も作り直される
        assert_eq!(img(&r).pic.unwrap().px(), img(&d).pic.unwrap().px());
        let _ = Shot::default();
    }

    #[test]
    fn 文字の部品は保存でき_文字の無い古い作業も開ける() {
        use crate::text::{Text, TextKind};
        let mut d = work();
        let host = d.parts[0].id;
        let text = Text {
            body: "口".into(),
            height: 20.0,
            kind: TextKind::Cut,
            host: Some(host),
        };
        d.add_text(text.clone(), pt(10.0, 10.0)).unwrap();
        let r = unpack(&pack(&d).unwrap()).unwrap();
        assert_eq!(r.parts.last().unwrap().text, Some(text));
        // 文字の部品が無ければ、作業ファイルの中身は前の版と同じ形
        let old = serde_json::to_string(&work()).unwrap();
        assert!(!old.contains("\"text\":{") && old.contains("\"parts\""));
        let back: Doc = serde_json::from_str(&old).unwrap();
        assert!(back.parts.iter().all(|p| p.text.is_none()));

        // 壊した値は、理由を返す
        let broken = |change: &dyn Fn(&mut Text)| {
            let mut d = d.clone();
            change(d.parts.last_mut().unwrap().text.as_mut().unwrap());
            d.check().unwrap_err()
        };
        assert!(broken(&|t| t.body = "あ".repeat(101)).contains("100 字"));
        assert!(broken(&|t| t.body = " ".into()).contains("文字を入れて"));
        assert!(broken(&|t| t.height = 1e9).contains("1〜2000"));
        assert!(broken(&|t| t.height = f64::NAN).contains("1〜2000"));
        assert!(broken(&|t| t.host = Some(9999)).contains("載せた部品"));
        let own = d.parts.last().unwrap().id;
        assert!(broken(&|t| t.host = Some(own)).contains("載せた部品"));
    }

    #[test]
    fn 塗った跡を細工して増やした作業は_理由を示して開かない() {
        let mut d = work();
        let i = d.sources[0].image.as_mut().unwrap();
        i.bin.strokes.push(crate::raster::Stroke {
            points: (0..700_000)
                .map(|k| pt((k % 2) as f64 * 200.0, 50.0))
                .collect(),
            radius: 1e6,
            paint: true,
        });
        let e = unpack(&pack(&d).unwrap()).unwrap_err();
        assert!(e.contains("塗った跡"), "{e}");
    }

    #[test]
    fn 画像やレンズや傾きや印刷の値を細工しても_数秒で開くか理由を返す() {
        use serde_json::Value;
        let d = work();
        let image = &d.sources[0].image.as_ref().unwrap().file;
        let file = |change: &dyn Fn(&mut Value), bytes: Option<&[u8]>| {
            let mut v = serde_json::to_value(Head {
                format: FORMAT,
                doc: d.clone(),
            })
            .unwrap();
            change(&mut v["doc"]);
            let opt = zip::write::SimpleFileOptions::default();
            let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
            z.start_file("doc.json", opt).unwrap();
            z.write_all(v.to_string().as_bytes()).unwrap();
            if let Some(b) = bytes {
                z.start_file(format!("image/{}", d.sources[0].id), opt)
                    .unwrap();
                z.write_all(b).unwrap();
            }
            z.finish().unwrap().into_inner()
        };
        let one = to_png(1, 1, &[0; 4]).unwrap();
        let thin = to_png(1, 4000, &[9; 16_000]).unwrap();
        // 画像がない・途中で切れた・画像でない
        for bytes in [None, Some(&image[..image.len() / 2]), Some(&b"abc"[..])] {
            let e = unpack(&file(&|_| {}, bytes)).unwrap_err();
            assert!(e.contains("開け"), "{e}");
        }
        let lens = serde_json::json!({
            "name": "x", "shot": {"camera": "", "focal": null}, "w": 0, "h": 0,
            "fx": 1e-8, "fy": 1e8, "cx": 1e8, "cy": -1e8,
            "k": [1e8, -1e8, 1e8, 1e8, 1e8], "rest": 0.0, "worst": 0.0, "photos": 0
        });
        let changes: [&dyn Fn(&mut Value); 8] = [
            &|_| {},
            &|v| v["sources"][0]["image"]["lens"] = lens.clone(),
            &|v| {
                v["sources"][0]["image"]["tilt"]["w_mm"] = 1e-8.into();
                v["sources"][0]["image"]["tilt"]["h_mm"] = 1e8.into();
            },
            &|v| {
                v["sources"][0]["image"]["tilt"]["corners"] = serde_json::json!(
                    [{"x":0.0,"y":0.0},{"x":0.0,"y":0.0},{"x":0.0,"y":0.0},{"x":0.0,"y":0.0}]
                )
            },
            &|v| v["print"]["margin"] = 1e300.into(),
            &|v| {
                v["print"]["sheets"] =
                    serde_json::json!([{"at":{"x":1e300,"y":0.0},"paper":[0.0,-1.0]}])
            },
            &|v| v["print"]["kind"] = serde_json::json!({"Custom":[1e300, 1e-300]}),
            &|v| v["print"]["material"] = "ない補正".into(),
        ];
        for (n, change) in changes.iter().enumerate() {
            for bytes in [&image[..], &one, &thin] {
                let at = std::time::Instant::now();
                match unpack(&file(change, Some(bytes))) {
                    Ok(doc) => doc.check().unwrap(),
                    Err(e) => assert!(!e.is_empty() && !e.is_ascii(), "{n}: {e}"),
                }
                assert!(at.elapsed().as_secs() < 8, "{n}: {:?}", at.elapsed());
            }
        }
    }

    #[test]
    fn 開くとふくらむ中身は_上限で断る() {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        z.start_file("a", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(&[b' '; 100_000]).unwrap();
        let b = z.finish().unwrap().into_inner();
        let mut zip = zip::ZipArchive::new(Cursor::new(&b[..])).unwrap();
        assert_eq!(entry(&mut zip, "a", 100_000).unwrap().len(), 100_000);
        assert!(entry(&mut zip, "a", 99_999).is_none());
    }

    #[test]
    fn 細工した作業ファイルは_落ちずに直すか断る() {
        use serde_json::Value;
        let mut d = work();
        let id = d.parts[0].id;
        d.add_line(id, &crate::geom::Path::circle(pt(50.0, 50.0), 10.0));
        let file = |change: &dyn Fn(&mut Value)| {
            let mut v = serde_json::to_value(Head {
                format: FORMAT,
                doc: d.clone(),
            })
            .unwrap();
            change(&mut v["doc"]);
            let opt = zip::write::SimpleFileOptions::default();
            let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
            z.start_file("doc.json", opt).unwrap();
            z.write_all(v.to_string().as_bytes()).unwrap();
            z.start_file(format!("image/{}", d.sources[0].id), opt)
                .unwrap();
            z.write_all(&d.sources[0].image.as_ref().unwrap().file)
                .unwrap();
            z.finish().unwrap().into_inner()
        };
        let n = |d: &Doc| d.parts.iter().map(|p| p.lines.len()).sum::<usize>();
        assert_eq!(n(&unpack(&file(&|_| {})).unwrap()), n(&d));
        // 点のない線は除く。残りは使え、点検しても落ちない
        let part = d.parts.iter().position(|p| !p.lines.is_empty()).unwrap();
        let r = unpack(&file(&|v| {
            let line = &mut v["parts"][part]["lines"][0]["path"]["v"];
            assert!(line.is_array(), "{line}");
            *line = Value::Array(vec![]);
        }))
        .unwrap();
        assert_eq!(n(&r) + 1, n(&d));
        // 計算できない値と、番号の重なりは断る
        let bad: [&dyn Fn(&mut Value); 6] = [
            &|v| v["sheet"][0] = 0.0.into(),
            &|v| v["global_mm"] = 1e300.into(),
            &|v| v["sources"][0]["mm"] = (-1.0).into(),
            &|v| v["sources"][0]["image"]["tilt"]["w_mm"] = 0.0.into(),
            &|v| v["sources"][0]["image"]["tilt"]["corners"][0]["x"] = 1e200.into(),
            &|v| {
                let s = v["sources"][0].clone();
                v["sources"].as_array_mut().unwrap().push(s);
            },
        ];
        for f in bad {
            assert!(unpack(&file(f)).unwrap_err().contains("開けませんでした"));
        }
    }

    #[test]
    fn 壊れたファイルや新しい版は_理由を返す() {
        for b in [&b""[..], b"abc"] {
            assert!(unpack(b).unwrap_err().contains("開けませんでした"));
        }
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        z.start_file("doc.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(br#"{"format": 99, "doc": {}}"#).unwrap();
        assert!(
            unpack(&z.finish().unwrap().into_inner())
                .unwrap_err()
                .contains("新しい版")
        );
    }

    #[test]
    fn 設定は次に開いたときも残る() {
        // T27
        let path = temp("設定").join("settings.json");
        let mut s = Settings {
            range: (1234.0, 987.0),
            overlap: 22.0,
            ..Settings::default()
        };
        s.put_material(Material {
            name: "薄紙".into(),
            x: 1.001,
            y: 0.999,
        });
        s.put_material(Material {
            name: "薄紙".into(),
            x: 1.002,
            y: 0.998,
        });
        s.save(&path).unwrap();
        let (r, note) = Settings::load(&path);
        assert_eq!((&r, note), (&s, None));
        assert_eq!((r.materials.len(), r.material().x), (1, 1.002));
        // 項目が足りない古い設定でも、残りは初期値で読める
        std::fs::write(&path, r#"{"overlap": 7.5}"#).unwrap();
        let (r, _) = Settings::load(&path);
        assert_eq!((r.overlap, r.range), (7.5, (1500.0, 1200.0)));
        std::fs::write(&path, "{こわれた").unwrap();
        assert!(Settings::load(&path).1.is_some());
    }

    #[test]
    fn 保存に失敗しても_前のファイルが残る() {
        let dir = temp("保存");
        let f = dir.join("作業.katagami");
        write_file(&f, b"old").unwrap();
        // 保存先がフォルダと同じ名前
        std::fs::create_dir(dir.join("x")).unwrap();
        assert!(
            write_file(&dir.join("x"), b"new")
                .unwrap_err()
                .contains("保存できませんでした")
        );
        write_file(&f, b"new").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            2,
            "一時ファイルが残った"
        );
    }

    #[test]
    fn 異常終了した作業だけが_次の起動で見つかる() {
        let dir = temp("自動");
        let (mut a, left) = AutoSave::start(&dir);
        assert!(left.is_empty());
        std::fs::write(a.file(), b"work").unwrap();
        // 動いている間は、ほかの窓から見つからない
        let (mut b, left) = AutoSave::start(&dir);
        assert!(left.is_empty(), "{left:?}");
        b.finish();
        // 印を残したまま止まる
        a.lock = None;
        let (mut c, left) = AutoSave::start(&dir);
        assert_eq!(left, [a.file()]);
        c.finish();
        a.finish();
        assert!(AutoSave::start(&dir).1.is_empty());
    }

    #[test]
    fn 書き換えられた設定の_使えない値は捨てる() {
        let file =
            std::env::temp_dir().join(format!("katagami-settings-{}.json", std::process::id()));
        let size = |n: usize, w: f64| format!(r#"{{"name":"紙{n}","w":{w},"h":200}}"#);
        let mut sizes: Vec<String> = (0..100).map(|n| size(n, 300.0)).collect();
        sizes.insert(0, size(999, -1.0));
        let text = format!(
            r#"{{"sizes":[{}],"materials":[{{"name":"零","x":0,"y":1}},{{"name":"布","x":1.005,"y":1}}],"material":"零"}}"#,
            sizes.join(",")
        );
        std::fs::write(&file, text).unwrap();
        let (s, warn) = Settings::load(&file);
        let _ = std::fs::remove_file(&file);
        assert!(warn.is_none());
        assert_eq!(s.sizes.len(), MAX_SIZES);
        assert_eq!((s.materials.len(), s.material()), (1, Material::plain()));
    }

    #[test]
    fn ロール紙のある版の設定と作業も_開ける() {
        // 0.13.0 が書いた形
        let print = r#"{"sheets":[{"at":{"x":1.0,"y":2.0},"paper":[850.0,111.0]}],"kind":{"Roll":850.0},"overlap":10.0,"margin":5.0,"all":false,"picture":"Original","outline":false,"cut":true,"label":true,"number":true,"frame":true,"cross":true,"ruler":true,"moved":true,"material":""}"#;
        let path = temp("ロール").join("settings.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"rolls":[{{"name":"帆布","w":1100.0}}],"roll_choice":"帆布","overlap":7.0,"pdf_default":{print}}}"#
            ),
        )
        .unwrap();
        let (s, warn) = Settings::load(&path);
        assert!(warn.is_none(), "{warn:?}");
        assert_eq!(s.overlap, 7.0);
        let p = s.pdf_default.unwrap();
        assert_eq!((p.kind, p.facing), (Paper::A3, Facing::Landscape));
        assert!(p.sheets.is_empty());
        let mut doc = serde_json::to_value(Doc::new((100.0, 100.0))).unwrap();
        doc["print"] = serde_json::from_str(print).unwrap();
        let again: Doc = serde_json::from_str(&doc.to_string()).unwrap();
        assert_eq!((again.print.kind, again.print.moved), (Paper::A3, false));
        assert!(again.print.sheets.is_empty());
    }

    #[test]
    fn 古い設定の範囲とシートは_標準の登録になる() {
        let path = temp("引き継ぎ").join("settings.json");
        std::fs::write(&path, r#"{"range":[900.0,800.0],"sheet":[1000.0,700.0]}"#).unwrap();
        let (mut s, warn) = Settings::load(&path);
        assert!(warn.is_none(), "{warn:?}");
        s.normalize();
        let one = |l: &[PaperSize]| (l.len(), l[0].name.clone(), l[0].w, l[0].h);
        assert_eq!(one(&s.ranges), (1, STANDARD.into(), 900.0, 800.0));
        assert_eq!(one(&s.sheets), (1, STANDARD.into(), 1000.0, 700.0));
        assert_eq!(s.range_default, STANDARD);
        // 新しい作業は、初期値の大きさで始まる
        s.range = (1.0, 1.0);
        s.start_new();
        assert_eq!((s.range, s.sheet), ((900.0, 800.0), (1000.0, 700.0)));
    }

    #[test]
    fn 使えない登録と初期値は捨てる() {
        let path = temp("使えない値").join("settings.json");
        let size = |name: &str, w: f64| PaperSize {
            name: name.into(),
            w,
            h: 500.0,
        };
        let mut s = Settings {
            range: (-1.0, 5.0),
            ranges: (0..40).map(|i| size(&format!("{i}"), 100.0)).collect(),
            sheets: vec![
                size("小", 30.0),
                size("", 100.0),
                size("良", 100.0),
                size("良", 200.0),
            ],
            range_default: "ない".into(),
            ..Settings::default()
        };
        s.ranges.insert(0, size("大きすぎ", 30_000.0));
        s.pdf_default = Some(Print {
            margin: -1.0,
            ..Print::default()
        });
        s.save(&path).unwrap();
        let (mut s, _) = Settings::load(&path);
        s.normalize();
        assert_eq!(s.range, Settings::default().range);
        assert_eq!((s.ranges.len(), s.range_default.as_str()), (MAX_SIZES, "0"));
        assert_eq!(s.sheets, [size("良", 100.0)]);
        assert!(s.pdf_default.is_none());
    }

    #[test]
    fn 壊れた設定は_bak_に残す() {
        let path = temp("壊れた控え").join("settings.json");
        std::fs::write(&path, "{ こわれている").unwrap();
        let (s, warn) = Settings::load(&path);
        assert!(warn.unwrap().contains("settings.json.bak"));
        assert_eq!(s, Settings::default());
        let bak = path.with_file_name("settings.json.bak");
        assert_eq!(std::fs::read_to_string(bak).unwrap(), "{ こわれている");
    }

    #[test]
    fn 設定の相対のパターンの保存先と_塗った跡は捨てる() {
        let mut s = Settings {
            pattern_dir: "  ".into(),
            ..Settings::default()
        };
        s.bin.strokes.push(crate::raster::Stroke {
            points: vec![pt(0.0, 0.0)],
            radius: 5.0,
            paint: true,
        });
        s.tidy();
        assert!(s.pattern_dir.as_os_str().is_empty());
        assert!(s.bin.strokes.is_empty());
        s.pattern_dir = "型".into();
        s.tidy();
        assert!(s.pattern_dir.as_os_str().is_empty());
        let full = std::env::temp_dir();
        s.pattern_dir = full.clone();
        s.tidy();
        assert_eq!(s.pattern_dir, full);
    }

    #[test]
    fn 切り込みのある作業だけ_新しい形式で保存する() {
        let mut d = Doc::default();
        let r = crate::geom::Path::rect(crate::geom::Rect::new(pt(0.0, 0.0), pt(100.0, 100.0)));
        let p = d.add_lines("板", vec![(r, true)], true).unwrap();
        // 前の版でも開けるように、使っていなければ番号を上げない
        assert_eq!(format_of(&d), 1);
        let l = crate::geom::Path::poly([pt(0.0, 50.0), pt(60.0, 50.0)], false);
        d.add_line(p, &l).unwrap();
        assert_eq!(format_of(&d), 2);
        let back = unpack(&pack(&d).unwrap()).unwrap();
        assert_eq!(back.part(p).unwrap().lines, d.part(p).unwrap().lines);
        for work in [Work::Half, Work::Pen] {
            let mut d = d.clone();
            d.add_line_for(p, &l, work).unwrap();
            assert_eq!(format_of(&d), 3);
            let back = unpack(&pack(&d).unwrap()).unwrap();
            assert_eq!(back.part(p).unwrap().lines, d.part(p).unwrap().lines);
        }
    }

    #[test]
    fn 使えない線の分け方は_初めの設定に戻す() {
        let dir = temp("rule");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let load = |text: &str| {
            std::fs::write(&path, text).unwrap();
            Settings::load(&path).0.rule
        };
        // 線の分け方のない、前の版の設定
        assert_eq!(load(r#"{"overlap": 7.5}"#), Rule::default());
        assert_eq!(
            load(r#"{"rule": {"layers": ["A", "", "C", "D", "E", "F", "G", "H"]}}"#),
            Rule::default()
        );
        assert_eq!(
            load(r#"{"rule": {"by": "Color", "colors": [3, 5, 3]}}"#),
            Rule::default()
        );
        assert!(!load(r#"{"rule": {"keep": false}}"#).keep);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
