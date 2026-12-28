//! 名札の文字を線に変える。パソコンに入っている日本語フォントの輪郭を使い、フォントは同梱しない。

use crate::dxf::sample;
use crate::fit::fit;
use crate::geom::{Path, Pt, pt};
use ttf_parser::{Face, OutlineBuilder};

pub struct Font {
    data: Vec<u8>,
}

impl Font {
    /// 線の少ない、角張った日本語フォントから順に探す。
    pub fn system() -> Option<Font> {
        let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join("Fonts");
        [
            "msgothic.ttc",
            "YuGothR.ttc",
            "YuGothM.ttc",
            "meiryo.ttc",
            "BIZ-UDGothicR.ttc",
        ]
        .iter()
        .filter_map(|n| std::fs::read(dir.join(n)).ok())
        .find(|d| Face::parse(d, 0).is_ok())
        .map(|data| Font { data })
    }

    /// 左下を原点に、上を y の正として並べる。戻り値は (閉じた線, 全体の幅, フォントに無い文字)。
    pub fn outline(&self, text: &str, height: f64) -> (Vec<Path>, f64, String) {
        let (rings, w, missing) = self.contours(text, height);
        let paths = rings.iter().map(|r| fit(r, true, 0.02)).collect();
        (paths, w, missing)
    }

    /// `outline` の、直線と円弧にまとめる前の点の並び。
    pub fn contours(&self, text: &str, height: f64) -> (Vec<Vec<Pt>>, f64, String) {
        let Ok(face) = Face::parse(&self.data, 0) else {
            return (vec![], 0.0, text.into());
        };
        let k = height / face.units_per_em() as f64;
        let (mut x, mut out, mut missing) = (0.0, Vec::new(), String::new());
        for c in text.chars() {
            let Some(id) = face.glyph_index(c) else {
                missing.push(c);
                x += height;
                continue;
            };
            let mut b = Glyph {
                k,
                x,
                at: pt(0.0, 0.0),
                cur: vec![],
                out: vec![],
            };
            face.outline_glyph(id, &mut b);
            out.append(&mut b.out);
            x += face.glyph_hor_advance(id).unwrap_or(face.units_per_em()) as f64 * k;
        }
        (out, x, missing)
    }
}

struct Glyph {
    k: f64,
    x: f64,
    at: Pt,
    cur: Vec<Pt>,
    out: Vec<Vec<Pt>>,
}

impl Glyph {
    fn p(&self, x: f32, y: f32) -> Pt {
        pt(self.x + x as f64 * self.k, y as f64 * self.k)
    }
}

impl OutlineBuilder for Glyph {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.p(x, y);
        self.cur = vec![self.at];
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.at = self.p(x, y);
        self.cur.push(self.at);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.at, self.p(x1, y1), self.p(x, y));
        sample(
            &|t| a.lerp(b, t).lerp(b.lerp(c, t), t),
            0.0,
            1.0,
            0.005,
            &mut self.cur,
        );
        self.at = c;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c, d) = (self.at, self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        let f = |t: f64| {
            let (p, q, r) = (a.lerp(b, t), b.lerp(c, t), c.lerp(d, t));
            p.lerp(q, t).lerp(q.lerp(r, t), t)
        };
        sample(&f, 0.0, 1.0, 0.005, &mut self.cur);
        self.at = d;
    }
    fn close(&mut self) {
        let p = std::mem::take(&mut self.cur);
        if p.len() > 2 {
            self.out.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Rect;

    #[test]
    fn 日本語の文字が_指定した高さの閉じた線になる() {
        let f = Font::system().expect("日本語フォントがない");
        let (p, w, missing) = f.outline("型紙A ↑上 1/2", 10.0);
        assert!(missing.is_empty() && p.len() > 15 && p.iter().all(|p| p.closed));
        let b = p
            .iter()
            .filter_map(|p| p.bounds())
            .reduce(Rect::union)
            .unwrap();
        assert!(
            b.h() > 7.0 && b.h() < 12.0 && b.max.x <= w + 0.5 && w > 30.0,
            "{b:?} {w}"
        );
        // 上が y の正: 「上」の横棒は下にある
        let (up, _, _) = f.outline("上", 10.0);
        assert!(up[0].dist(pt(5.0, 0.0)) < 2.0);
    }

    #[test]
    fn 無い文字は知らせる() {
        let f = Font::system().unwrap();
        assert_eq!(f.outline("A\u{10FFFF}", 10.0).2, "\u{10FFFF}");
    }
}
