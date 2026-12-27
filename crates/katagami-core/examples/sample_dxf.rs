//! 書き出した DXF を別のソフトで確かめるための見本を作る。
use katagami_core::dxf::{Layer, write};
use katagami_core::geom::{Path, Rect, Vertex, pt};

fn main() {
    let out = std::env::args().nth(1).expect("保存先を指定してください");
    let b = (std::f64::consts::PI / 8.0).tan();
    let slot = Path {
        v: [
            (20.0, 20.0, 1.0),
            (20.0, 40.0, 0.0),
            (60.0, 40.0, 1.0),
            (60.0, 20.0, 0.0),
        ]
        .map(|(x, y, bulge)| Vertex {
            p: pt(x, y),
            bulge: -bulge,
        })
        .to_vec(),
        closed: true,
    };
    let shapes = [
        (
            Layer::Outer,
            Path::rect(Rect::new(pt(0.0, 0.0), pt(100.0, 100.0))),
        ),
        (Layer::Hole, Path::circle(pt(75.0, 75.0), 12.5)),
        (Layer::Joint, slot),
        (
            Layer::Mark,
            Path::poly([pt(0.0, 50.0), pt(5.0, 50.0)], false),
        ),
        (
            Layer::Label,
            Path {
                v: vec![
                    Vertex {
                        p: pt(10.0, 80.0),
                        bulge: -b,
                    },
                    Vertex {
                        p: pt(20.0, 90.0),
                        bulge: 0.0,
                    },
                ],
                closed: false,
            },
        ),
    ];
    std::fs::write(out, write(&shapes)).expect("保存できません");
}
