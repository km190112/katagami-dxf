//! 文字の部品。フォントの輪郭を、重なりのない閉じた線にする。

use crate::doc::Id;
use crate::fit::{drop_short, fit};
use crate::geom::{Path, Pt, Rect, pt};
use crate::label::Font;
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

pub const MAX_CHARS: usize = 100;
/// 文字の高さ (mm) の範囲
pub const HEIGHT: std::ops::RangeInclusive<f64> = 1.0..=2000.0;
pub const DEFAULT_HEIGHT: f64 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextKind {
    /// 紙に黒く塗る。カット線ではない
    Print,
    /// 文字の輪郭を切る
    Cut,
    /// 文字の輪郭をペンで書く
    Pen,
}

/// 文字の部品が持つ中身。線はここから作り直す。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Text {
    pub body: String,
    /// 文字の高さ (mm)
    pub height: f64,
    pub kind: TextKind,
    /// 載せた部品。動かす・回すと文字も一緒に動く
    #[serde(default)]
    pub host: Option<Id>,
}

fn font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(Font::system).as_ref()
}

pub fn check(body: &str, height: f64) -> Result<(), String> {
    if body.trim().is_empty() {
        Err("文字を入れてください。".into())
    } else if body.chars().any(char::is_control) {
        Err("文字は 1 行で入れてください。".into())
    } else if body.chars().count() > MAX_CHARS {
        Err(format!("文字は {MAX_CHARS} 字までにしてください。"))
    } else if !HEIGHT.contains(&height) {
        Err("文字の高さは、1〜2000 mm にしてください。".into())
    } else {
        Ok(())
    }
}

/// 重なりをなくした形。1 つの形は、外側の線の後に穴の線が続く。
pub fn union(rings: &[Vec<Pt>]) -> Vec<Vec<Vec<Pt>>> {
    let rings: Vec<Vec<[f64; 2]>> = rings
        .iter()
        .map(|r| r.iter().map(|q| [q.x, q.y]).collect())
        .collect();
    let none: Vec<Vec<[f64; 2]>> = Vec::new();
    // 穴は外側と逆回りなので、回る向きはそのまま使う
    rings
        .overlay_as::<i64>(&none, OverlayRule::Subject, FillRule::NonZero)
        .into_iter()
        .map(|shape| {
            let ring = |r: Vec<[f64; 2]>| r.into_iter().map(|q| pt(q[0], q[1])).collect();
            shape.into_iter().map(ring).collect()
        })
        .collect()
}

/// 文字の線。全体の中心を原点にした mm で、下が y の正。2 つめは穴か。
pub fn shapes(body: &str, height: f64) -> Result<Vec<(Path, bool)>, String> {
    check(body, height)?;
    let f = font().ok_or("日本語フォントが見つからないので、文字を作れません。")?;
    let (rings, _, missing) = f.contours(body, height);
    if let Some(c) = missing.chars().next() {
        return Err(format!("「{c}」は、使えるフォントに無い文字です。"));
    }
    let down: Vec<Vec<Pt>> = rings
        .iter()
        .map(|r| r.iter().map(|q| pt(q.x, -q.y)).collect())
        .collect();
    let all = union(&down);
    let c = Rect::of(all.iter().flatten().flatten().copied())
        .ok_or("文字を入れてください。")?
        .center();
    Ok(all
        .into_iter()
        .flat_map(|shape| shape.into_iter().enumerate())
        .map(|(i, r)| {
            let r: Vec<Pt> = r.into_iter().map(|q| q - c).collect();
            // 重なりを取った所に残る短い線は、隣とまとめる。小さい文字の形を崩さないよう、ずれは高さに合わせる
            let slack = (height * 0.005).min(0.25);
            let line = fit(&r, true, slack.min(0.02));
            (drop_short(&line, 0.5, slack).0, i > 0)
        })
        .collect())
}

/// 内側のある文字 (「口」「A」など) を、重ねずに並べる。切ると内側が落ちる。
pub fn hollow(body: &str) -> String {
    let mut out = String::new();
    let Some(f) = font() else { return out };
    for c in body.chars() {
        let (rings, ..) = f.contours(&c.to_string(), DEFAULT_HEIGHT);
        if !out.contains(c) && union(&rings).iter().any(|s| s.len() > 1) {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, s: f64) -> Vec<Pt> {
        vec![pt(x, y), pt(x + s, y), pt(x + s, y + s), pt(x, y + s)]
    }

    #[test]
    fn 文字の線に_半ミリより短い線を残さない() {
        for h in [50.0, 200.0] {
            for (path, _) in shapes("工場A回口側板", h).unwrap() {
                let short = path.segs().filter(|s| s.len() < 0.5).count();
                assert_eq!(short, 0, "高さ {h}");
            }
        }
    }

    #[test]
    fn 重なった画は_1_つの形になる() {
        let got = union(&[square(0.0, 0.0, 10.0), square(5.0, 5.0, 10.0)]);
        assert_eq!((got.len(), got[0].len()), (1, 1));
        assert_eq!(got[0][0].len(), 8);
    }

    #[test]
    fn 口と回と_a_は_外側と穴の線になる() {
        for (body, outer, hole) in [("口", 1, 1), ("回", 2, 2), ("A", 1, 1), ("一", 1, 0)] {
            let s = shapes(body, 100.0).unwrap();
            let count = |h| s.iter().filter(|x| x.1 == h).count();
            assert_eq!((count(false), count(true)), (outer, hole), "{body}");
            assert!(s.iter().all(|x| x.0.closed));
        }
    }

    #[test]
    fn 高さは指定の_mm_で_中心が原点になる() {
        let b = |h| {
            let s = shapes("国", h).unwrap();
            s.iter()
                .filter_map(|x| x.0.bounds())
                .reduce(Rect::union)
                .unwrap()
        };
        let small = b(20.0);
        assert!(small.h() > 14.0 && small.h() <= 20.5, "{small:?}");
        assert!(small.center().len() < 0.05, "{small:?}");
        assert!((b(200.0).h() / small.h() - 10.0).abs() < 0.1);
    }

    #[test]
    fn 内側のある文字だけを挙げる() {
        assert_eq!(hollow("一口A口 十"), "口A");
    }

    #[test]
    fn 使えない文字と高さは理由を返す() {
        let why = |b: &str, h| shapes(b, h).unwrap_err();
        assert!(why("", 20.0).contains("文字を入れて"));
        assert!(why("　 ", 20.0).contains("文字を入れて"));
        assert!(why("a\nb", 20.0).contains("1 行"));
        assert!(why(&"あ".repeat(101), 20.0).contains("100 字"));
        assert!(why("あ", 0.5).contains("1〜2000"));
        assert!(why("あ", 2001.0).contains("1〜2000"));
        assert!(why("あ", f64::NAN).contains("1〜2000"));
        assert!(why("あ😀", 20.0).contains("😀"));
        assert!(shapes(&"あ".repeat(100), 1.0).is_ok());
    }

    #[test]
    fn 小さい文字でも_形のずれは高さの_1_パーセントまで() {
        let rings = |h: f64| -> Vec<Vec<Pt>> {
            let v = shapes("側板A③表回", h).unwrap();
            v.iter().map(|x| x.0.flatten(0.001 * h)).collect()
        };
        let big = rings(1000.0);
        for h in [3.0, 5.0, 10.0, 20.0, 50.0] {
            let small: Vec<Vec<Pt>> = rings(h)
                .into_iter()
                .map(|r| r.into_iter().map(|q| q * (1000.0 / h)).collect())
                .collect();
            let near = |q: Pt| {
                small
                    .iter()
                    .flat_map(|r| r.iter().zip(r.iter().cycle().skip(1)))
                    .map(|(a, b)| {
                        let d = *b - *a;
                        let t = ((q - *a).dot(d) / d.dot(d).max(1e-12)).clamp(0.0, 1.0);
                        (*a + d * t).dist(q)
                    })
                    .fold(f64::MAX, f64::min)
            };
            let worst = big.iter().flatten().map(|q| near(*q)).fold(0.0, f64::max);
            assert!(worst < 10.0, "高さ {h}: {:.2}%", worst / 10.0);
        }
    }
}
