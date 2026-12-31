//! 外形のパターン。1 つを 1 ファイルの DXF (実寸 mm、左下が原点) にして、フォルダに置く。
//! フォルダのファイルを渡せば、ほかの人も同じ形を使える。

use crate::doc::{Line, LineKind, classify};
use crate::dxf::{self, DxfError, Layer};
use crate::geom::{Affine, Path, Pt, Rect};
use crate::{output, store};
use std::path::{Path as FilePath, PathBuf};

/// 読むファイルの大きさの上限と、一覧に出す数の上限
pub const MAX_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_FILES: usize = 200;
/// 一覧で読む大きさの合計の上限。超えた分は、理由を付けて一覧に出す
const MAX_TOTAL: u64 = 100 * 1024 * 1024;
/// ファイル名にする文字の数の上限
const MAX_NAME: usize = 80;

/// パターンの中身。mm、上が y の正の向き、左下が原点。
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub w: f64,
    pub h: f64,
    /// 線と、穴かどうか
    pub paths: Vec<(Path, bool)>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub file: PathBuf,
    /// 読めないファイルは、理由
    pub result: Result<Shape, String>,
}

#[derive(Clone, Debug, Default)]
pub struct List {
    pub entries: Vec<Entry>,
    /// 上限を超えて読まなかった数
    pub dropped: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SaveError {
    /// 同じ名前がある。上書きしてよいか、確かめる
    Exists(PathBuf),
    /// フォルダに書けない
    Denied(PathBuf),
    Other(String),
}

/// 名前から作るファイルの場所。
pub fn file_of(dir: &FilePath, name: &str) -> PathBuf {
    let mut t: String = output::safe_name(name).chars().take(MAX_NAME).collect();
    t.truncate(t.trim_end_matches([' ', '.']).len());
    let head = t.split('.').next().unwrap_or_default().trim_end();
    let head = head.to_ascii_uppercase();
    let device = matches!(head.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (head.chars().count() == 4
            && (head.starts_with("COM") || head.starts_with("LPT"))
            && head.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c)));
    if device {
        t.insert(0, '_');
    }
    dir.join(format!("{t}.dxf"))
}

fn bounds<'a>(paths: impl Iterator<Item = &'a Path>) -> Option<Rect> {
    paths.filter_map(Path::bounds).reduce(Rect::union)
}

/// 左下を原点に寄せる。
fn shape(paths: Vec<(Path, bool)>) -> Result<Shape, String> {
    let b = bounds(paths.iter().map(|p| &p.0)).ok_or("読める線がありません。")?;
    let fine = |v: f64| v.is_finite() && v.abs() < 1e7;
    if ![b.min.x, b.min.y, b.max.x, b.max.y].into_iter().all(fine) {
        return Err("線の座標が大きすぎます。".into());
    }
    let to = Affine::translate(Pt {
        x: -b.min.x,
        y: -b.min.y,
    });
    Ok(Shape {
        w: b.w(),
        h: b.h(),
        paths: paths
            .into_iter()
            .map(|(p, hole)| (p.transform(&to, 0.001), hole))
            .collect(),
    })
}

/// `paths` は mm、上が y の正の向き。
pub fn save(
    dir: &FilePath,
    name: &str,
    paths: &[(Path, bool)],
    overwrite: bool,
) -> Result<PathBuf, SaveError> {
    let shape = shape(paths.to_vec()).map_err(SaveError::Other)?;
    let shapes: Vec<(Layer, Path)> = shape
        .paths
        .into_iter()
        .map(|(p, hole)| (if hole { Layer::Hole } else { Layer::Outer }, p))
        .collect();
    let text = dxf::write(&shapes);
    // 渡した相手のソフトでも読めることを、書く前に確かめる
    if text.len() as u64 > MAX_BYTES || dxf::read(text.as_bytes(), None).is_err() {
        return Err(SaveError::Other(
            "線が多すぎて登録できません。「形を整える」などで点を減らしてください。".into(),
        ));
    }
    let file = file_of(dir, name);
    std::fs::create_dir_all(dir).map_err(|_| SaveError::Denied(dir.into()))?;
    let there = file.exists();
    if there && !overwrite {
        return Err(SaveError::Exists(file));
    }
    store::write_file(&file, text.as_bytes()).map_err(|e| {
        // 新しいファイルも作れないのは、フォルダに書けないとき
        if there {
            SaveError::Other(e)
        } else {
            SaveError::Denied(dir.into())
        }
    })?;
    Ok(file)
}

pub fn load(file: &FilePath) -> Result<Shape, String> {
    let fail = |_| "ファイルを読めませんでした。".to_string();
    if std::fs::metadata(file).map_err(fail)?.len() > MAX_BYTES {
        return Err("ファイルが大きすぎます (上限 20 MB)。".into());
    }
    let bytes = std::fs::read(file).map_err(fail)?;
    // 単位の情報がないファイルは、mm とみなす
    let read = match dxf::read(&bytes, None) {
        Err(DxfError::NoUnit) => dxf::read(&bytes, Some(1.0)),
        r => r,
    };
    let read = match read {
        Ok(r) => r,
        Err(DxfError::Broken(m)) => return Err(m),
        Err(DxfError::NoUnit) => return Err("単位が分かりません。".into()),
    };
    let ours = |l: &str| l == Layer::Outer.name() || l == Layer::Hole.name();
    let paths = if read.layers.iter().any(|l| ours(l)) {
        read.paths
            .into_iter()
            .zip(read.layers)
            .filter(|(_, l)| ours(l))
            .map(|(p, l)| (p, l == Layer::Hole.name()))
            .collect()
    } else {
        // よそで作った DXF は、入れ子の深さで外形と穴に分ける
        let mut lines: Vec<Line> = read
            .paths
            .into_iter()
            .map(|path| Line {
                id: 0,
                path,
                kind: LineKind::Outer,
                on: true,
                traced: false,
                edited: false,
                layer: None,
            })
            .collect();
        classify(&mut lines);
        lines
            .into_iter()
            .map(|l| (l.path, l.kind == LineKind::Hole))
            .collect()
    };
    shape(paths)
}

/// 名前順の一覧。読めないファイルも理由つきで残す。フォルダがなければ空。
pub fn list(dir: &FilePath) -> List {
    let Ok(read) = std::fs::read_dir(dir) else {
        return List::default();
    };
    let mut files: Vec<(String, PathBuf)> = read
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dxf")) && p.is_file())
        .filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), p)))
        .collect();
    files.sort();
    let dropped = files.len().saturating_sub(MAX_FILES);
    // 大きいファイルが何百もあると、読むだけでメモリを使い切る
    let mut total = 0;
    let entries = files
        .into_iter()
        .take(MAX_FILES)
        .map(|(name, file)| {
            let len = std::fs::metadata(&file).map_or(0, |m| m.len());
            let result = if len <= MAX_BYTES && total + len > MAX_TOTAL {
                Err("フォルダの DXF が合計 100 MB を超えるので、読んでいません。".into())
            } else {
                total += if len <= MAX_BYTES { len } else { 0 };
                load(&file)
            };
            Entry { result, name, file }
        })
        .collect();
    List { entries, dropped }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::pt;

    /// 名前ごとに空の一時フォルダ
    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("katagami-pattern-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 80×50 の角丸でない外形と、直径 20 の穴。置き場所は原点から離れている
    fn part() -> Vec<(Path, bool)> {
        let r = Rect::new(pt(100.0, 200.0), pt(180.0, 250.0));
        vec![
            (Path::rect(r), false),
            (Path::circle(pt(130.0, 225.0), 10.0), true),
        ]
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.01
    }

    fn check(s: &Shape) {
        assert!(near(s.w, 80.0) && near(s.h, 50.0), "{} {}", s.w, s.h);
        let holes: Vec<&Path> = s.paths.iter().filter(|p| p.1).map(|p| &p.0).collect();
        assert_eq!((s.paths.len(), holes.len()), (2, 1));
        let b = holes[0].bounds().unwrap();
        assert!(near(b.min.x, 20.0) && near(b.min.y, 15.0) && near(b.w(), 20.0));
    }

    #[test]
    fn 保存して読むと_寸法と穴が同じで_写した先でも読める() {
        let dir = folder("round");
        let file = save(&dir, "ふた 大", &part(), false).unwrap();
        assert_eq!(file.file_name().unwrap(), "ふた 大.dxf");
        check(&load(&file).unwrap());
        let other = folder("copy").join("もらった形.DXF");
        std::fs::copy(&file, &other).unwrap();
        let l = list(other.parent().unwrap());
        assert_eq!(l.entries[0].name, "もらった形");
        check(l.entries[0].result.as_ref().unwrap());
    }

    #[test]
    fn 同じ名前は_上書きを指定しないと書かない() {
        let dir = folder("same");
        let file = save(&dir, "a", &part(), true).unwrap();
        let other = [(Path::circle(pt(0.0, 0.0), 5.0), false)];
        assert_eq!(
            save(&dir, "a", &other, false),
            Err(SaveError::Exists(file.clone()))
        );
        check(&load(&file).unwrap());
        save(&dir, "a", &other, true).unwrap();
        assert!(near(load(&file).unwrap().w, 10.0));
    }

    #[test]
    fn 使えない文字と予約された名前は_置き換える() {
        let dir = folder("names");
        for (name, expect) in [
            ("a/b:c*?", "a_b_c__.dxf"),
            ("con", "_con.dxf"),
            ("con .x", "_con .x.dxf"),
            ("com¹", "_com¹.dxf"),
            ("  ", "型紙.dxf"),
            ("..\\x", ".._x.dxf"),
        ] {
            let file = save(&dir, name, &part(), true).unwrap();
            assert_eq!(file.file_name().unwrap().to_str(), Some(expect));
            assert_eq!(file.parent(), Some(dir.as_path()));
        }
        let long = "あ".repeat(200);
        assert!(save(&dir, &long, &part(), true).is_ok());
    }

    #[test]
    fn 壊れたファイルは理由つきで残し_ほかは読める() {
        let dir = folder("broken");
        save(&dir, "良い", &part(), true).unwrap();
        std::fs::write(dir.join("壊れた.dxf"), "これは DXF ではない").unwrap();
        std::fs::write(dir.join("説明.txt"), "対象外").unwrap();
        let l = list(&dir);
        assert_eq!((l.entries.len(), l.dropped), (2, 0));
        let of = |n: &str| &l.entries.iter().find(|e| e.name == n).unwrap().result;
        assert!(of("良い").is_ok());
        assert!(!of("壊れた").as_ref().unwrap_err().is_empty());
        assert!(list(&dir.join("ない")).entries.is_empty());
    }

    #[test]
    fn 数と大きさの上限を超えた分は読まない() {
        let dir = folder("many");
        for i in 0..MAX_FILES + 3 {
            std::fs::write(dir.join(format!("{i:04}.dxf")), "x").unwrap();
        }
        let l = list(&dir);
        assert_eq!((l.entries.len(), l.dropped), (MAX_FILES, 3));
        let big = folder("big").join("big.dxf");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_BYTES + 1).unwrap();
        assert!(load(&big).unwrap_err().contains("大きすぎ"));
    }

    #[test]
    fn フォルダを作れないときは_書けないと知らせる() {
        let file = folder("denied").join("ただのファイル");
        std::fs::write(&file, "x").unwrap();
        let dir = file.join("パターン");
        assert_eq!(
            save(&dir, "a", &part(), false),
            Err(SaveError::Denied(dir.clone()))
        );
    }

    #[test]
    fn レイヤーの違う_dxf_は_内側を穴とみなす() {
        // 単位の情報がない、レイヤー 0 の DXF
        let mut text = String::from("0\nSECTION\n2\nENTITIES\n");
        for (c, r) in [(pt(0.0, 0.0), 30.0), (pt(5.0, 0.0), 5.0)] {
            let Pt { x, y } = c;
            text += &format!("0\nCIRCLE\n8\n0\n10\n{x}\n20\n{y}\n40\n{r}\n");
        }
        text += "0\nENDSEC\n0\nEOF\n";
        let file = folder("foreign").join("a.dxf");
        std::fs::write(&file, text).unwrap();
        let s = load(&file).unwrap();
        assert!(near(s.w, 60.0), "{}", s.w);
        let holes: Vec<bool> = s.paths.iter().map(|p| p.1).collect();
        assert_eq!(holes, [false, true]);
    }

    #[test]
    fn 外形を直線に分けて直した_dxf_でも_外形が欠けない() {
        // ほかの CAD で開いて直すと、外形が 4 本の LINE になることがある
        let mut text = String::from("0\nSECTION\n2\nENTITIES\n");
        let c = [(0.0, 0.0), (80.0, 0.0), (80.0, 50.0), (0.0, 50.0)];
        for i in 0..4 {
            let (a, b) = (c[i], c[(i + 1) % 4]);
            text += &format!(
                "0\nLINE\n8\nCUT_OUTER\n10\n{}\n20\n{}\n11\n{}\n21\n{}\n",
                a.0, a.1, b.0, b.1
            );
        }
        text += "0\nCIRCLE\n8\nCUT_HOLE\n10\n30\n20\n25\n40\n10\n0\nENDSEC\n0\nEOF\n";
        let file = folder("lines").join("a.dxf");
        std::fs::write(&file, text).unwrap();
        check(&load(&file).unwrap());
    }

    #[test]
    fn 合計が大きすぎる分は_読まずに理由を出す() {
        let dir = folder("total");
        // 中身のない大きなファイル (ディスクはほとんど使わない)
        for i in 0..6 {
            let f = std::fs::File::create(dir.join(format!("{i}.dxf"))).unwrap();
            f.set_len(MAX_BYTES - 1).unwrap();
        }
        let l = list(&dir);
        let last = l.entries[5].result.as_ref().unwrap_err();
        assert!(last.contains("合計"), "{last}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
