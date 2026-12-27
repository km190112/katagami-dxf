//! 作業ファイル・自動保存・設定。

use crate::doc::{Doc, Image};
use crate::pdf::guard;
use crate::photo::{Lens, MAX_FILE, MAX_TOTAL_BYTES, MAX_TOTAL_PIXELS, TOO_MANY, open};
use crate::raster::Binarize;
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const EXT: &str = "katagami";
const FORMAT: u32 = 1;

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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 機械が切れる範囲 (幅、高さ)
    pub range: (f64, f64),
    pub sheet: (f64, f64),
    pub paper: (f64, f64),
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
    pub materials: Vec<Material>,
    pub material: String,
    pub lenses: Vec<Lens>,
    pub folder: PathBuf,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            range: (1500.0, 1200.0),
            sheet: (1800.0, 1200.0),
            paper: (1500.0, 1200.0),
            overlap: 10.0,
            mark_len: 5.0,
            mark_count: 2,
            mark_inset: 20.0,
            min_len: 0.5,
            bin: Binarize::default(),
            label_height: 15.0,
            lock_ratio: true,
            show_dims: true,
            materials: vec![],
            material: String::new(),
            lenses: vec![],
            folder: PathBuf::new(),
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
        match serde_json::from_slice(&text) {
            Ok(s) => (s, None),
            Err(_) => {
                let _ = std::fs::rename(path, path.with_extension("壊れた設定.json"));
                (
                    Settings::default(),
                    Some("設定ファイルが壊れていたので、初期値で始めました。".into()),
                )
            }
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
        format: FORMAT,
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
}
