//! 全部の画面を自分で操作して撮る。見切れ・文字化け・英語の残りを確かめるために使う。
//! 使う人の設定や自動保存には触らない。

use crate::editor::Editor;
use crate::{Cmd, Dialog, Field, MainWindow, Shared, Step, Tool, start};
use katagami_core::geom::{Pt, Rect, pt};
use katagami_core::output;
use katagami_core::photo::{Lens, Shot};
use katagami_core::{pdf, store};
use slint::{ComponentHandle, LogicalSize, Timer, TimerMode};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

type Run = Box<dyn Fn(&mut Editor)>;

/// 見本の写真。紙の上に、角の丸い型紙と丸い型紙が写っている。
pub fn sample() -> Vec<u8> {
    let (w, h) = (1600u32, 1100u32);
    let body = |p: Pt| {
        let r = Rect::new(pt(180.0, 200.0), pt(900.0, 860.0));
        let near = pt(
            p.x.clamp(r.min.x + 60.0, r.max.x - 60.0),
            p.y.clamp(r.min.y + 60.0, r.max.y - 60.0),
        );
        near.dist(p) < 60.0 && p.dist(pt(540.0, 530.0)) > 130.0
    };
    let mut seed = 7u32;
    let px: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            let p = pt((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 28) as i32;
            let base = if body(p) || p.dist(pt(1230.0, 540.0)) < 220.0 {
                [70, 84, 120]
            } else {
                [222, 216, 204]
            };
            let shade = (p.x / w as f64 * 26.0) as i32;
            let [r, g, b] = base.map(|c: i32| (c + noise - shade).clamp(0, 255) as u8);
            [r, g, b, 255]
        })
        .collect();
    store::to_png(w, h, &px).expect("見本の画像")
}

fn at(e: &Editor, x: f64, y: f64) -> Pt {
    let p = e.part().expect("部品");
    e.doc.to_sheet(p).apply(pt(x, y))
}

fn scenes() -> Vec<(&'static str, Run)> {
    let mut v: Vec<(&'static str, Run)> = Vec::new();
    let mut add = |name, f: Run| v.push((name, f));
    add("01_始め", Box::new(|_| {}));
    add(
        "02_取り込み",
        Box::new(|e| e.import_bytes("見本の写真 ①.png", sample()).expect("画像")),
    );
    add("03_補正", Box::new(|e| e.go(Step::Correct)));
    add("04_補正_写真", Box::new(|e| e.run(Cmd::Mask, 0)));
    add(
        "05_補正_傾き",
        Box::new(|e| {
            e.pick(Tool::Tilt);
            e.corners = vec![
                pt(60.0, 60.0),
                pt(1540.0, 90.0),
                pt(1500.0, 1040.0),
                pt(90.0, 1000.0),
            ];
        }),
    );
    add(
        "06_補正_ブラシ",
        Box::new(|e| {
            e.pick(Tool::Erase);
            e.hover = pt(800.0, 500.0);
        }),
    );
    add(
        "07_配置_切り抜き",
        Box::new(|e| {
            e.go(Step::Arrange);
            e.pick(Tool::CropRect);
            e.draft = vec![at(e, 120.0, 140.0), at(e, 960.0, 920.0)];
        }),
    );
    add(
        "08_配置",
        Box::new(|e| {
            let (a, b) = (at(e, 960.0, 260.0), at(e, 1500.0, 820.0));
            for r in [(at(e, 120.0, 140.0), at(e, 960.0, 920.0)), (a, b)] {
                let v = e.view();
                e.pick(Tool::CropRect);
                e.down(
                    v.to_screen(r.0),
                    crate::editor::Button::Left,
                    Default::default(),
                );
                e.moved(v.to_screen(r.1), false);
                e.up(v.to_screen(r.1));
            }
            e.pick(Tool::Select);
        }),
    );
    add(
        "09_外形_縮尺なし",
        Box::new(|e| {
            e.go(Step::Shape);
            e.run(Cmd::TraceAll, 0);
            e.run(Cmd::Holes, 0);
        }),
    );
    add(
        "10_外形_2点",
        Box::new(|e| {
            let first = e.doc.parts[1].id;
            e.select(first, false);
            e.pick(Tool::Measure);
            e.measure = vec![at(e, 180.0, 530.0), at(e, 900.0, 530.0)];
            e.set(Field::Measure, 0, "360");
        }),
    );
    add(
        "11_外形_決定",
        Box::new(|e| {
            e.run(Cmd::MeasureAll, 0);
            e.run(Cmd::Arrange, 0);
            e.pick(Tool::Select);
            e.set(Field::Outer, 0, "5");
            e.set(Field::Name, 0, "仕切り A");
            e.run(Cmd::Label, 0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "12_外形_点",
        Box::new(|e| {
            e.pick(Tool::Points);
            e.lines = vec![e.part().expect("部品").lines[0].id];
            e.run(Cmd::FitSelected, 0);
        }),
    );
    add(
        "13_外形_線",
        Box::new(|e| {
            e.pick(Tool::Lines);
            let last = e
                .doc
                .parts
                .iter()
                .find(|p| p.name.starts_with("部品"))
                .expect("部品")
                .id;
            e.select(last, false);
            e.lines = vec![e.part().expect("部品").lines[0].id];
            e.set(Field::Width, 0, "210");
            e.lines = vec![e.part().expect("部品").lines[0].id];
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "14_出力_問題あり",
        Box::new(|e| {
            e.go(Step::Output);
            e.set(Field::RangeW, 0, "500");
        }),
    );
    add(
        "15_出力_分割",
        Box::new(|e| {
            e.set(Field::RangeW, 0, "1500");
            let id = e
                .doc
                .parts
                .iter()
                .find(|p| p.name.starts_with("仕切り"))
                .expect("部品")
                .id;
            e.select(id, false);
            e.run(Cmd::Paper, 1);
            e.run(Cmd::SplitOn, 0);
            e.run(Cmd::FitSelected, 0);
        }),
    );
    add(
        "16_出力_問題なし",
        Box::new(|e| {
            e.run(Cmd::SplitOff, 0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "17_コピーと貼り付け",
        Box::new(|e| {
            e.go(Step::Arrange);
            let (w, h, px) = e.copy().expect("コピー").expect("画像");
            let file = store::to_png(w, h, &px).expect("PNG");
            std::fs::write(std::env::temp_dir().join("katagami-cutout.png"), file).expect("保存");
            e.paste_parts().expect("貼り付け");
        }),
    );
    add(
        "18_寸法",
        Box::new(|e| {
            e.set(Field::Rot, 0, "20");
            e.run(Cmd::FitSelected, 0);
            let b = e.cut_bounds(e.parts[0]).expect("範囲");
            e.pick(Tool::Measure);
            e.measure = vec![b.min.lerp(b.max, 0.3), b.min.lerp(b.max, 0.7)];
        }),
    );
    add(
        "20_小窓_PDF",
        Box::new(|e| {
            let b = pdf::write_page(
                420.0,
                297.0,
                &[Rect::new(pt(60.0, 60.0), pt(300.0, 200.0))],
                &[(pt(20.0, 250.0), pt(400.0, 250.0))],
            );
            e.import_bytes("見本の図面.pdf", b).expect("PDF");
        }),
    );
    add(
        "21_小窓_単位",
        Box::new(|e| {
            e.close_dialog();
            let t = "0\nSECTION\n2\nENTITIES\n0\nCIRCLE\n8\n0\n10\n0\n20\n0\n40\n1\n0\nENDSEC\n0\nEOF\n";
            e.import_bytes("見本の図面.dxf", t.into()).expect("DXF");
        }),
    );
    add(
        "22_小窓_レンズ",
        Box::new(|e| {
            e.close_dialog();
            let lens = Lens {
                name: "スマホ 1 倍".into(),
                shot: Shot::default(),
                w: 4,
                h: 3,
                fx: 1.0,
                fy: 1.0,
                cx: 0.5,
                cy: 0.4,
                k: [0.0; 5],
                rest: 0.21,
                worst: 0.9,
                photos: 10,
            };
            e.set.put_lens(lens.clone());
            e.run(Cmd::LensDialog, 0);
            e.lens_result = Some(Ok(lens));
        }),
    );
    add(
        "23_小窓_補正",
        Box::new(|e| {
            e.run(Cmd::MaterialDialog, 0);
            e.set(Field::MaterialName, 0, "薄紙 0.3 mm");
            e.set(Field::GotW, 0, "99.8");
        }),
    );
    add("24_小窓_機械", Box::new(|e| e.run(Cmd::MachineDialog, 0)));
    add("25_小窓_情報", Box::new(|e| e.run(Cmd::About, 0)));
    add("26_小窓_確かめ", Box::new(|e| e.dialog = Dialog::Confirm));
    add(
        "27_小窓_復旧",
        Box::new(|e| {
            e.left_over = vec!["a".into(), "b".into()];
            e.dialog = Dialog::Restore;
        }),
    );
    v
}

fn save(ui: &MainWindow, dir: &Path, name: &str) -> Result<(), String> {
    let s = ui.window().take_snapshot().map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.png"));
    image::save_buffer(
        &path,
        s.as_bytes(),
        s.width(),
        s.height(),
        image::ColorType::Rgba8,
    )
    .map_err(|e| e.to_string())
}

pub fn run(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    let (ui, app) = start(true, &dir.join("設定"))?;
    ui.window().set_size(LogicalSize::new(1320.0, 840.0));
    let timer = Rc::new(Timer::default());
    let scenes = scenes();
    let (mut i, mut wait, mut part) = (0usize, 0u32, 0u32);
    let (weak, keep, out, shared): (_, _, _, Shared) =
        (ui.as_weak(), timer.clone(), dir.to_path_buf(), app.clone());
    // 操作 → 描画 → 右の欄を送りながら撮影、の順に進める
    timer.start(TimerMode::Repeated, Duration::from_millis(60), move || {
        let Some(ui) = weak.upgrade() else { return };
        wait += 1;
        if wait < 5 {
            return;
        }
        if wait == 5 {
            match scenes.get(i) {
                Some((name, f)) => {
                    let mut e = shared.ed.borrow_mut();
                    f(&mut e);
                    // 出力の画面では、書き出した DXF もほかのソフトで検査できるように残す
                    if name.contains("出力") && !e.job().blocked() {
                        let r = output::save(&e.job(), &out, name);
                        println!("{name}: {:?}", r.map(|l| l.len()));
                    }
                    drop(e);
                    ui.set_panel_scroll(0.0);
                    part = 0;
                    shared.refresh();
                }
                None => {
                    keep.stop();
                    let _ = slint::quit_event_loop();
                }
            }
            return;
        }
        if wait < 9 {
            return;
        }
        let name = if part == 0 {
            scenes[i].0.to_string()
        } else {
            format!("{}_下{part}", scenes[i].0)
        };
        if let Err(e) = save(&ui, &out, &name) {
            eprintln!("{name}: {e}");
        }
        // 右の欄に続きがあれば、送って撮る
        let hidden = ui.get_panel_hidden();
        let done = -ui.get_panel_scroll();
        if hidden - done > 1.0 && shared.ed.borrow().dialog == Dialog::None {
            part += 1;
            ui.set_panel_scroll(-(done + 620.0).min(hidden));
            wait = 6;
        } else {
            i += 1;
            wait = 4;
        }
    });
    ui.run()?;
    Ok(())
}

/// 大きい写真で、操作してから描き終わるまでの時間を測る。窓は出さない。
pub fn speed() {
    use crate::{draw, state};
    use std::time::Instant;
    for (w, h) in [(4000u32, 3000u32), (8000, 6000)] {
        let c = pt(w as f64 / 2.0, h as f64 / 2.0);
        let mut seed = 1u32;
        let px: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let p = pt((i % w) as f64, (i / w) as f64) - c;
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let r = h as f64 * (0.35 + 0.03 * (p.angle() * 9.0).sin());
                let g = (if p.len() < r { 60 } else { 215 }) + (seed >> 28) as u8;
                [g, g, g, 255]
            })
            .collect();
        let mut e = Editor::new(Default::default());
        e.resize(1600, 1000);
        e.paste(w, h, &px).expect("画像");
        let mut buf = vec![0u8; 1600 * 1000 * 4];
        let mut time =
            |name: &str, e: &mut Editor, n: usize, f: &mut dyn FnMut(&mut Editor, usize)| {
                let mut all: Vec<f64> = (0..n)
                    .map(|i| {
                        let t = Instant::now();
                        f(e, i);
                        let _ = (state::lists(e), state::state(e));
                        draw::draw(e, &mut buf, 1600, 1000, 1.0);
                        t.elapsed().as_secs_f64() * 1000.0
                    })
                    .collect();
                all.sort_by(f64::total_cmp);
                println!(
                    "  {name}: 真ん中 {:.0} ms、最大 {:.0} ms",
                    all[n / 2],
                    all[n - 1]
                );
            };
        println!("{} 万画素", w as u64 * h as u64 / 10_000);
        let zoom = &mut |e: &mut Editor, i: usize| {
            e.wheel(pt(700.0, 400.0), if i % 40 < 20 { 60.0 } else { -60.0 })
        };
        time("シートの拡大・縮小", &mut e, 60, zoom);
        e.go(Step::Correct);
        time("しきい値を変える", &mut e, 12, &mut |e, i| {
            e.set(Field::Threshold, 0, &(100 + i * 5).to_string())
        });
        time(
            "明るさのむらに合わせる",
            &mut e,
            2,
            &mut |e, _| e.run(Cmd::Flatten, 0),
        );
        e.go(Step::Shape);
        time("外形を認識", &mut e, 3, &mut |e, _| {
            e.run(Cmd::Trace, 0)
        });
        e.set(Field::Width, 0, "400");
        time("認識した後の拡大・縮小", &mut e, 60, zoom);
        time("5 mm 広げる", &mut e, 4, &mut |e, i| {
            e.set(Field::Outer, 0, &(i + 1).to_string())
        });
        time("点検", &mut e, 3, &mut |e, i| {
            e.go(Step::Output);
            e.set(Field::PosX, 0, &(30 + i).to_string());
        });
        time("4 枚に分ける", &mut e, 3, &mut |e, i| {
            e.set(Field::Cols, 0, &(2 + i % 2).to_string());
            e.run(Cmd::Equal, 0);
        });
        let id = e.parts[0];
        println!(
            "  点の数 {}",
            e.doc.part(id).expect("部品").lines[0].path.v.len()
        );
    }
}
