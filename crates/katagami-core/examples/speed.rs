//! 大きい写真での速さを測る。`cargo run --release -p katagami-core --example speed`
use katagami_core::doc::{Doc, Image};
use katagami_core::geom::pt;
use katagami_core::photo::Shot;
use katagami_core::raster::{Binarize, Picture};
use std::time::Instant;

fn main() {
    for (w, h) in [(4000u32, 3000u32), (8000, 6000)] {
        // 紙のざらつきと影のある写真を想定する
        let mut seed = 1u32;
        let px = (0..w * h)
            .map(|i| {
                let p = pt((i % w) as f64, (i / w) as f64);
                let c = pt(w as f64 / 2.0, h as f64 / 2.0);
                let a = (p - c).angle();
                let r = h as f64 * (0.35 + 0.03 * (a * 9.0).sin() + 0.004 * (a * 150.0).sin());
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let base = if p.dist(c) < r { 60 } else { 215 };
                let g = (base + (seed >> 27) as i32 - 16 - (p.x / w as f64 * 25.0) as i32)
                    .clamp(0, 255) as u8;
                [g, g, g, 255]
            })
            .collect();
        let t = Instant::now();
        let pic = Picture::new(w, h, px).expect("画像");
        print!(
            "{:.0} 万画素: 準備 {} ms",
            w as f64 * h as f64 / 1e4,
            t.elapsed().as_millis()
        );
        let mut d = Doc::default();
        let (_, id) = d.add_image(
            "写真",
            Image::new(vec![], pic, Shot::default(), Binarize::default()),
            None,
        );
        let t = Instant::now();
        let field = d.field(d.part(id).expect("部品")).expect("判定");
        print!("、2値化 {} ms", t.elapsed().as_millis());
        drop(field);
        let t = Instant::now();
        let n = d.trace(id).expect("認識");
        println!(
            "、外形認識 {} ms（{n} 個、点 {}）",
            t.elapsed().as_millis(),
            d.part(id).expect("部品").lines[0].path.v.len()
        );
    }
}
