//! 全部の画面を自分で操作して撮る。見切れ・文字化け・英語の残りを確かめるために使う。
//! 使う人の設定や自動保存には触らない。

use crate::editor::Editor;
use crate::editor::{Button, Mods, Then, tips};
use crate::update::{Check, Version};
use crate::{Cmd, Dialog, Field, MainWindow, Shared, Step, Tool, start};
use katagami_core::geom::{Affine, Pt, Rect, pt};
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
    add(
        "04_補正_シルエット",
        Box::new(|e| e.run(Cmd::Silhouette, 0)),
    );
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
        "06_補正_シルエットをやめる",
        Box::new(|e| {
            e.pick(Tool::Select);
            e.run(Cmd::Silhouette, 0);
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
    add("09_カット線_縮尺なし", Box::new(|e| e.go(Step::Shape)));
    add(
        "10_配置_2点",
        Box::new(|e| {
            e.go(Step::Arrange);
            let first = e.doc.parts[1].id;
            e.select(first, false);
            e.pick(Tool::Measure);
            e.measure = vec![at(e, 180.0, 530.0), at(e, 900.0, 530.0)];
            e.set(Field::Measure, 0, "360");
        }),
    );
    add(
        "11_配置_縮尺決定",
        Box::new(|e| {
            e.run(Cmd::MeasureAll, 0);
            e.run(Cmd::Arrange, 0);
            e.pick(Tool::Select);
            let other = e.doc.parts[0].id;
            e.select(other, false);
            e.set(Field::Width, 0, "210");
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "11b_カット線_認識",
        Box::new(|e| {
            e.go(Step::Shape);
            e.run(Cmd::TraceAll, 0);
            let first = e.doc.parts[1].id;
            e.select(first, false);
            e.run(Cmd::Holes, 0);
            e.set(Field::Outer, 0, "5");
            e.set(Field::Name, 0, "仕切り A");
            e.run(Cmd::Label, 0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "11c_カット線_部品は消せない",
        Box::new(|e| e.run(Cmd::Delete, 0)),
    );
    add(
        "12_カット線_点",
        Box::new(|e| {
            e.pick(Tool::Points);
            e.lines = vec![e.part().expect("部品").lines[0].id];
            e.run(Cmd::FitSelected, 0);
        }),
    );
    add(
        "13_カット線_線",
        Box::new(|e| {
            e.pick(Tool::Lines);
            let last = e.doc.parts[0].id;
            e.select(last, false);
            e.lines = vec![e.part().expect("部品").lines[0].id];
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "13b_配置_大きさを変えた知らせ",
        Box::new(|e| {
            e.go(Step::Arrange);
            e.set(Field::Width, 0, "200");
        }),
    );
    add(
        "14_出力_問題あり",
        Box::new(|e| {
            e.run(Cmd::Undo, 0);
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
            paper(e, "A4");
            e.run(Cmd::SplitBest, 0);
            e.run(Cmd::FitSelected, 0);
        }),
    );
    add(
        "15b_出力_分割_自動",
        Box::new(|e| {
            paper(e, "自動");
            e.run(Cmd::SplitBest, 0);
            e.run(Cmd::FitSelected, 0);
        }),
    );
    add(
        "15c_出力_分割_大きさを登録",
        Box::new(|e| {
            for (name, w, h) in [
                ("ロール紙の切り分け", "600", "450"),
                ("厚紙 B", "270", "220"),
            ] {
                e.set(Field::PaperW, 0, w);
                e.set(Field::PaperH, 0, h);
                e.set(Field::SizeName, 0, name);
                e.run(Cmd::SizeAdd, 0);
                if e.dialog == Dialog::SizeOverwrite {
                    e.run(Cmd::SizeOverwrite, 0);
                }
            }
            e.set(Field::SizeName, 0, "");
            e.run(Cmd::SplitBest, 0);
            e.run(Cmd::FitSelected, 0);
        }),
    );
    add(
        "15d_小窓_大きさの上書き",
        Box::new(|e| {
            e.set(Field::SizeName, 0, "厚紙 B");
            e.run(Cmd::SizeAdd, 0);
        }),
    );
    add(
        "16_出力_問題なし",
        Box::new(|e| {
            e.close_dialog();
            e.run(Cmd::SplitOff, 0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add("16b_出力_PDF", Box::new(|e| e.run(Cmd::OutPdf, 0)));
    add(
        "16c_出力_PDF_刷り漏れ",
        Box::new(|e| {
            e.sheet = Some(0);
            for _ in 0..12 {
                e.nudge(pt(10.0, 0.0));
            }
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
    add(
        "25b_小窓_情報_新しい版",
        Box::new(|e| {
            e.run(Cmd::About, 0);
            // 通信はしないで、見つかったことにする
            e.update = Check::Newer(Version::parse("999.0.0").expect("版"));
        }),
    );
    add("25c_小窓_情報_小さい窓", Box::new(|_| {}));
    add("26_小窓_確かめ", Box::new(|e| e.dialog = Dialog::Confirm));
    add(
        "27_小窓_復旧",
        Box::new(|e| {
            e.left_over = vec!["a".into(), "b".into()];
            e.dialog = Dialog::Restore;
        }),
    );
    add(
        "28_点を囲んで選ぶ",
        Box::new(|e| {
            fresh(e, "200", "120");
            let r = e.doc.bounds(&e.doc.parts[0]).expect("範囲");
            // 上の辺に点を足して、出っ張りを作る
            e.pick(Tool::AddPoint);
            for (x, up) in [(0.35, 0.0), (0.65, 0.0), (0.5, 25.0)] {
                let at = pt(r.min.x + r.w() * x, r.min.y);
                swipe(e, at, at - pt(0.0, up));
            }
            e.pick(Tool::Points);
            let top = pt(r.center().x, r.min.y);
            swipe(e, top + pt(-50.0, -45.0), top + pt(50.0, 12.0));
        }),
    );
    add("29_直線にした後", Box::new(|e| e.run(Cmd::Straighten, 0)));
    add(
        "30_パターンの一覧",
        Box::new(|e| {
            let register = |e: &mut Editor, name: &str| {
                e.set(Field::PatternName, 0, name);
                e.run(Cmd::PatternAdd, 0);
                if e.dialog == Dialog::PatternOverwrite {
                    e.run(Cmd::PatternOverwrite, 0);
                }
            };
            e.pick(Tool::Select);
            register(e, "ふた");
            fresh(e, "300", "60");
            register(e, "仕切り板 A (長いほう)");
            fresh(e, "100", "100");
            e.set(Field::ShapeD, 0, "40");
            e.run(Cmd::PutCircle, 0);
            e.select(e.doc.parts[1].id, false);
            register(e, "丸座");
            std::fs::write(e.pattern_dir.join("壊れた形.dxf"), "DXF ではない").expect("見本");
            e.run(Cmd::PatternReload, 0);
            fresh(e, "200", "120");
            e.run(Cmd::PatternPick, 0);
            e.set(Field::PatternName, 0, "");
        }),
    );
    add(
        "31_小窓_パターンの上書き",
        Box::new(|e| {
            e.set(Field::PatternName, 0, "ふた");
            e.run(Cmd::PatternAdd, 0);
        }),
    );
    add(
        "32_小窓_パターンを消す",
        Box::new(|e| {
            e.close_dialog();
            e.run(Cmd::PatternRemove, 0);
        }),
    );
    for (name, tab) in [
        ("40_設定_カット範囲", 0),
        ("41_設定_作業シート", 1),
        ("42_設定_出力", 2),
        ("43_設定_パターンの保存先", 3),
    ] {
        add(
            name,
            Box::new(move |e| {
                e.close_dialog();
                e.run(Cmd::SettingsOpen, tab);
                if tab == 0 && e.set.ranges.len() < 2 {
                    e.set(Field::EntryName, 0, "小さい機械");
                    e.set(Field::EntryW, 0, "900");
                    e.set(Field::EntryH, 0, "600");
                    e.run(Cmd::EntryAdd, 0);
                }
            }),
        );
    }
    add(
        "44_小窓_設定を初期値に戻す",
        Box::new(|e| e.run(Cmd::ResetAsk, 0)),
    );
    add(
        "45_寸法_45度で測る",
        Box::new(|e| {
            fresh(e, "200", "120");
            let r = e.doc.bounds(&e.doc.parts[0]).expect("範囲");
            e.pick(Tool::Measure);
            e.run(Cmd::MeasureDir, 3);
            let a = pt(r.min.x + 30.0, r.max.y - 20.0);
            swipe(e, a, a);
            swipe(e, a + pt(80.0, -60.0), a + pt(80.0, -60.0));
        }),
    );
    add(
        "46_小窓_閉じる前の確かめ",
        Box::new(|e| {
            e.then = Some(Then::Quit);
            e.dialog = Dialog::Confirm;
        }),
    );
    add(
        "47_小窓_開く前の確かめ",
        Box::new(|e| {
            e.then = Some(Then::Open(None));
            e.dialog = Dialog::Confirm;
        }),
    );
    // 外形の認識の画面
    add(
        "50_認識_写真の上の外形",
        Box::new(|e| {
            open_sample(e);
            e.go(Step::Arrange);
            e.set(Field::Width, 0, "300");
            e.go(Step::Shape);
            e.run(Cmd::Recognize, 0);
        }),
    );
    add("51_認識_白黒", Box::new(|e| e.run(Cmd::Mask, 1)));
    add(
        "52_認識_ブラシの後",
        Box::new(|e| {
            e.pick(Tool::Erase);
            e.set(Field::Brush, 0, "120");
            swipe(e, pt(420.0, 530.0), pt(100.0, 530.0));
            e.hover = pt(420.0, 530.0);
        }),
    );
    add(
        "53_小窓_認識_捨てる確かめ",
        Box::new(|e| e.run(Cmd::RecogQuit, 0)),
    );
    add(
        "54_認識_外形なし",
        Box::new(|e| {
            e.run(Cmd::RecogDiscard, 0);
            e.run(Cmd::Recognize, 0);
            e.set(Field::Threshold, 0, "1");
        }),
    );
    add(
        "55_小窓_認識_手直しの確かめ",
        Box::new(|e| {
            e.run(Cmd::Undo, 0);
            e.run(Cmd::RecogApply, 0);
            let p = &e.doc.parts[0];
            let (part, line) = (p.id, p.lines[0].id);
            e.doc.change_line(part, line, |path| {
                path.transform(&Affine::translate(pt(5.0, 0.0)), 0.01)
            });
            e.run(Cmd::Recognize, 0);
            e.run(Cmd::RecogApply, 0);
        }),
    );
    add(
        "56_認識_複数",
        Box::new(|e| {
            e.run(Cmd::CloseDialog, 0);
            e.run(Cmd::Cancel, 0);
            e.run(Cmd::Duplicate, 0);
            e.run(Cmd::SelectAll, 0);
            e.run(Cmd::Recognize, 0);
        }),
    );
    add("57_認識_小さい窓", Box::new(|e| e.run(Cmd::RecogNext, 0)));
    add(
        "58_認識_点線の穴",
        Box::new(|e| {
            e.run(Cmd::Cancel, 0);
            e.run(Cmd::RecogDiscard, 0);
            open_sample(e);
            e.go(Step::Arrange);
            e.set(Field::Width, 0, "300");
            e.go(Step::Shape);
            e.run(Cmd::Recognize, 0);
        }),
    );
    add(
        "59_小窓_全部まとめて_手直しの確かめ",
        Box::new(|e| {
            e.run(Cmd::RecogApply, 0);
            let p = &e.doc.parts[0];
            let (part, line) = (p.id, p.lines[0].id);
            e.doc.change_line(part, line, |path| {
                path.transform(&Affine::translate(pt(5.0, 0.0)), 0.01)
            });
            e.run(Cmd::TraceAll, 0);
        }),
    );
    add(
        "60_線のつまみ",
        Box::new(|e| {
            e.run(Cmd::CloseDialog, 0);
            fresh(e, "200", "120");
            e.run(Cmd::SelectAll, 0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "61_線の大きさを変える途中",
        Box::new(|e| {
            let r = e.doc.bounds(&e.doc.parts[0]).expect("範囲");
            let v = e.view();
            e.down(v.to_screen(r.max), Button::Left, Mods::default());
            e.moved(v.to_screen(r.max + pt(80.0, 40.0)), false);
        }),
    );
    add(
        "62_囲んで消す途中",
        Box::new(|e| {
            let v = e.view();
            e.up(v.to_screen(e.hover));
            open_sample(e);
            e.go(Step::Arrange);
            e.set(Field::Width, 0, "300");
            e.go(Step::Shape);
            e.run(Cmd::TraceAll, 0);
            e.pick(Tool::Sweep);
            e.run(Cmd::Fit, 0);
            let r = e.doc.bounds(&e.doc.parts[0]).expect("範囲");
            let v = e.view();
            let from = r.min - pt(10.0, 10.0);
            e.down(v.to_screen(from), Button::Left, Mods::default());
            e.moved(v.to_screen(r.min.lerp(r.max, 0.4)), false);
        }),
    );
    add(
        "63_カット線をすべて消した後",
        Box::new(|e| {
            let v = e.view();
            e.up(v.to_screen(e.hover));
            e.run(Cmd::LinesClear, 0);
        }),
    );
    add(
        "64_小窓_PDF_画像のあるページ",
        Box::new(|e| {
            e.import_bytes("見本の図面.pdf", image_pdf()).expect("PDF");
        }),
    );
    add(
        "65_PDF_中の線を除いて取り込む",
        Box::new(|e| e.run(Cmd::PdfLines, 0)),
    );
    add(
        "66_出力_PDF_画像だけ",
        Box::new(|e| {
            e.close_dialog();
            open_sample(e);
            e.go(Step::Arrange);
            e.set(Field::Width, 0, "600");
            e.go(Step::Output);
            e.run(Cmd::OutPdf, 0);
            e.run(Cmd::PrintPreset, 1);
            e.sheet = Some(0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "67_出力_PDF_初期値の_A3_横",
        Box::new(|e| {
            e.go(Step::Arrange);
            e.set(Field::Width, 0, "1000");
            e.go(Step::Output);
            e.run(Cmd::PrintPreset, 0);
            e.sheet = None;
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "68_出力_PDF_向き_縦",
        Box::new(|e| {
            e.run(Cmd::PrintFacing, 1);
            e.sheet = Some(0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "69_出力_PDF_向き_自動",
        Box::new(|e| {
            e.run(Cmd::PrintFacing, 2);
            e.sheet = None;
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "70_出力_PDF_小さい窓",
        Box::new(|e| {
            e.run(Cmd::PrintFacing, 0);
            e.sheet = Some(0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add("80_名札_混在_配置", Box::new(many));
    add("81_名札_混在_カット線", Box::new(|e| e.go(Step::Shape)));
    add(
        "82_名札_混在_出力DXF",
        Box::new(|e| {
            e.go(Step::Output);
            e.run(Cmd::OutDxf, 0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "83_名札_混在_出力PDF",
        Box::new(|e| {
            e.run(Cmd::OutPdf, 0);
            e.run(Cmd::Fit, 0);
        }),
    );
    // 左の一覧で書き換え中にするのは、撮る側で行う
    add(
        "84_名前の書き換え",
        Box::new(|e| {
            e.go(Step::Shape);
            e.select(e.doc.parts[1].id, false);
        }),
    );
    add(
        "85_部品が多い_小さい窓",
        Box::new(|e| {
            e.select(e.doc.parts[2].id, false);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "90_文字_印字_写真の上",
        Box::new(|e| {
            open_sample(e);
            e.go(Step::Arrange);
            e.measure = vec![at(e, 180.0, 530.0), at(e, 900.0, 530.0)];
            e.set(Field::Measure, 0, "360");
            e.run(Cmd::MeasureAll, 0);
            e.set(Field::TextBody, 0, "側板 A 表 ③");
            e.set(Field::TextHeight, 0, "40");
            e.run(Cmd::TextPut, 0);
            e.nudge(pt(0.0, -100.0));
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "91_文字_切る_外形の中",
        Box::new(|e| {
            e.go(Step::Shape);
            let photo = e.doc.parts[0].id;
            e.select(photo, false);
            e.run(Cmd::Trace, 0);
            e.set(Field::TextBody, 0, "工場 A回口");
            e.set(Field::TextHeight, 0, "50");
            e.run(Cmd::TextPut, 0);
            e.nudge(pt(-135.0, 90.0));
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "92_文字_出力_DXF_点検",
        Box::new(|e| {
            e.go(Step::Output);
            e.run(Cmd::OutDxf, 0);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "93_文字_出力_PDF",
        Box::new(|e| {
            e.run(Cmd::OutPdf, 0);
            e.run(Cmd::PrintTarget, 1);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "94_文字_配置_小さい窓",
        Box::new(|e| {
            e.go(Step::Arrange);
            let text = e.doc.parts.iter().find(|p| p.is_print_text());
            let text = text.expect("印字の文字").id;
            e.select(text, false);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "95_文字_カット線_小さい窓",
        Box::new(|e| {
            e.go(Step::Shape);
            let text = e.doc.parts.last().expect("切る文字").id;
            e.select(text, false);
            e.run(Cmd::Fit, 0);
        }),
    );
    add(
        "96_カット線_円弧を書く",
        Box::new(|e| {
            fresh(e, "300", "200");
            let c = e.doc.parts[0].pos;
            e.pick(Tool::Line);
            swipe(e, c + pt(-150.0, -40.0), c + pt(-90.0, -40.0));
            e.pick(Tool::Arc);
            e.draft = vec![c + pt(-60.0, 30.0), c + pt(60.0, 30.0)];
            e.aim = c + pt(0.0, -10.0);
        }),
    );
    add(
        "97_カット線_並べる",
        Box::new(|e| {
            let c = e.doc.parts[0].pos;
            e.pick(Tool::Line);
            swipe(e, c + pt(-100.0, 100.0), c + pt(-100.0, 80.0));
            e.set(Field::RepeatGap, 0, "20");
            e.run(Cmd::Repeat, 0);
        }),
    );
    add(
        "98_カット線_ミシン目",
        Box::new(|e| {
            let c = e.doc.parts[0].pos;
            e.pick(Tool::Line);
            swipe(e, c + pt(-150.0, 50.0), c + pt(150.0, 50.0));
            e.run(Cmd::Perforate, 0);
        }),
    );
    add(
        "98_出力_切り込みの分割",
        Box::new(|e| {
            e.go(Step::Output);
            e.set(Field::Cols, 0, "2");
            e.run(Cmd::Equal, 0);
        }),
    );
    add("99_小窓_画面の色", Box::new(|e| e.run(Cmd::SettingsTab, 4)));
    add(
        "99a_カット線_ハーフカット",
        Box::new(|e| {
            e.run(Cmd::CloseDialog, 0);
            fresh(e, "300", "200");
            let c = e.doc.parts[0].pos;
            e.run(Cmd::Knife, 1);
            e.pick(Tool::Line);
            swipe(e, c + pt(-150.0, 40.0), c + pt(150.0, 40.0));
        }),
    );
    add(
        "99b_ペン線",
        Box::new(|e| {
            e.go(Step::Pen);
            let c = e.doc.parts[0].pos;
            e.run(Cmd::Inset, 0);
            e.set(Field::TextBody, 0, "左 12");
            e.set(Field::TextHeight, 0, "30");
            e.run(Cmd::TextPut, 0);
            e.pick(Tool::Line);
            swipe(e, c + pt(-120.0, -60.0), c + pt(120.0, -60.0));
        }),
    );
    add(
        "99c_カット線_ペンは薄い",
        Box::new(|e| {
            e.go(Step::Shape);
            e.pick(Tool::Lines);
        }),
    );
    add("99d_出力_ペンとカット", Box::new(|e| e.go(Step::Output)));
    add("99e_出力_色で分ける", Box::new(|e| e.run(Cmd::RuleBy, 1)));
    add(
        "99f_出力_別ファイル",
        Box::new(|e| {
            e.run(Cmd::RuleBy, 2);
            e.set(Field::Cols, 0, "2");
            e.run(Cmd::Equal, 0);
        }),
    );
    add(
        "99g_出力_ペンだけ",
        Box::new(|e| {
            e.run(Cmd::SplitOff, 0);
            e.run(Cmd::OutWork, 0);
            e.run(Cmd::OutWork, 1);
        }),
    );
    add(
        "99h_小窓_線の分け方",
        Box::new(|e| {
            e.set.works = [true; 3];
            e.run(Cmd::RuleBy, 0);
            e.run(Cmd::SettingsTab, 5);
        }),
    );
    add(
        "99i_小窓_線の振り分け",
        Box::new(|e| {
            e.run(Cmd::CloseDialog, 0);
            let line = |layer: &str, color: i32, y: i32| {
                format!("0\nLINE\n8\n{layer}\n62\n{color}\n10\n0\n20\n{y}\n11\n50\n21\n{y}\n")
            };
            let list = [
                ("CUT", 1),
                ("HALF", 5),
                ("PEN", 3),
                ("外形線の長い名前のレイヤー", 7),
                ("寸法", 6),
            ];
            let body: String = list
                .iter()
                .enumerate()
                .map(|(i, (l, c))| line(l, *c, i as i32 * 10))
                .collect();
            let text = format!("0\nSECTION\n2\nENTITIES\n{body}0\nENDSEC\n0\nEOF\n");
            e.import_dxf("よその図面.dxf", text.into_bytes(), Some(1.0))
                .expect("DXF");
        }),
    );
    add(
        "99j_カット線_取り込んだレイヤー名",
        Box::new(|e| {
            e.run(Cmd::SortDo, 0);
            e.go(Step::Shape);
            e.lines = e.part().map_or(vec![], |p| vec![p.lines[0].id]);
        }),
    );
    add(
        "99k_出力_取り込んだレイヤー名",
        Box::new(|e| {
            let id = e.parts[0];
            e.run(Cmd::SelectAll, 0);
            e.run(Cmd::LineOn, 0);
            e.go(Step::Output);
            e.select(id, false);
            if !e.only_selected {
                e.run(Cmd::OnlySelected, 0);
            }
            e.run(Cmd::FitSelected, 0);
        }),
    );
    // 案内の吹き出しを、ふつうの窓と小さい窓で 1 つずつ
    for small in ["", "_小さい窓"] {
        for step in [
            Step::Import,
            Step::Correct,
            Step::Arrange,
            Step::Pen,
            Step::Shape,
            Step::Output,
        ] {
            for i in 0..tips(step).len() {
                let name = format!("99m_案内_{}_{}{small}", step as usize + 1, i + 1);
                add(
                    name.leak(),
                    Box::new(move |e| {
                        if i > 0 {
                            return e.run(Cmd::GuideNext, 0);
                        }
                        e.guide.on = true;
                        e.set.guide_seen.clear();
                        e.go(step);
                    }),
                );
            }
        }
    }
    v
}

/// 写真を切り抜いた部品と枠を合わせて 12 個。名札は付いた物と無い物を混ぜ、長い名前も入れる。
fn many(e: &mut Editor) {
    open_sample(e);
    e.go(Step::Arrange);
    let (a, b) = (at(e, 120.0, 140.0), at(e, 960.0, 920.0));
    e.pick(Tool::CropRect);
    swipe(e, a, b);
    e.pick(Tool::Select);
    e.measure = vec![at(e, 180.0, 530.0), at(e, 900.0, 530.0)];
    e.set(Field::Measure, 0, "360");
    e.run(Cmd::MeasureAll, 0);
    e.go(Step::Shape);
    for _ in 0..10 {
        e.set(Field::ShapeW, 0, "150");
        e.set(Field::ShapeH, 0, "90");
        e.run(Cmd::PutRect, 0);
    }
    let ids: Vec<_> = e.doc.parts.iter().map(|p| p.id).collect();
    e.set(
        Field::Name,
        ids[2] as i32,
        "左側の側板の内側に貼る補強の当て板 ③（予備）",
    );
    for i in [1, 2, 4, 7] {
        e.run(Cmd::Label, ids[i] as i32);
    }
    e.go(Step::Arrange);
    e.run(Cmd::Arrange, 0);
    e.select(ids[1], false);
    e.run(Cmd::Fit, 0);
}

/// 画像が 1 枚と、二重の四角が入った PDF。
fn image_pdf() -> Vec<u8> {
    let body = "q 100 0 0 60 30 30 cm /I Do Q 60 120 200 120 re S 90 150 60 40 re S";
    let image = "00FF".repeat(400) + ">";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 300] /Contents 4 0 R /Resources << /XObject << /I 5 0 R >> >> >>".into(),
        format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len() + 1),
        format!("<< /Type /XObject /Subtype /Image /Width 40 /Height 20 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >>\nstream\n{image}\nendstream", image.len() + 1),
    ];
    let mut out = String::from("%PDF-1.7\n");
    let mut at = vec![];
    for (i, o) in objects.iter().enumerate() {
        at.push(out.len());
        out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
    }
    let x = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for a in at {
        out += &format!("{a:010} 00000 n \n");
    }
    out += &format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n",
        objects.len() + 1
    );
    out.into_bytes()
}

fn open_sample(e: &mut Editor) {
    let mut new = Editor::new(e.set.clone());
    new.resize(e.size.0, e.size.1);
    new.set_pattern_home(e.pattern_home.clone());
    *e = new;
    e.import_bytes("見本の写真 ①.png", sample()).expect("画像");
}

/// 分けるときの紙を、選択欄の名前で選ぶ。
fn paper(e: &mut Editor, name: &str) {
    let i = e.paper_choices().iter().position(|c| c == name);
    e.run(Cmd::PaperChoice, i.expect("紙の名前") as i32);
}

/// 四角を 1 つ置いただけの、カット線の手順の作業にする。パターンの置き場は変えない。
fn fresh(e: &mut Editor, w: &str, h: &str) {
    let mut new = Editor::new(e.set.clone());
    new.resize(e.size.0, e.size.1);
    new.set_pattern_home(e.pattern_home.clone());
    *e = new;
    e.set(Field::ShapeW, 0, w);
    e.set(Field::ShapeH, 0, h);
    e.run(Cmd::PutRect, 0);
    e.go(Step::Shape);
    e.select(e.doc.parts[0].id, false);
    e.run(Cmd::FitSelected, 0);
}

/// シートの上の a から b まで、左ボタンで引く。
fn swipe(e: &mut Editor, a: Pt, b: Pt) {
    let (a, b) = {
        let v = e.view();
        (v.to_screen(a), v.to_screen(b))
    };
    e.down(a, Button::Left, Mods::default());
    e.moved(a.lerp(b, 0.5), false);
    e.moved(b, false);
    e.up(b);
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

/// `only` があれば、名前がそれで始まる場面だけを撮る。操作は全部通す。
pub fn run(dir: &Path, light: bool, only: &str) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    let (ui, app) = start(true, &dir.join("設定"))?;
    // パターンは撮影の保存先に置く。ソフトの横には作らない
    app.ed.borrow_mut().set_pattern_home(dir.join("パターン"));
    app.ed.borrow_mut().set.light = light;
    ui.window().set_size(LogicalSize::new(1320.0, 840.0));
    let timer = Rc::new(Timer::default());
    let scenes = scenes();
    let only = only.to_string();
    let (mut i, mut wait, mut part) = (0usize, 0u32, 0u32);
    let (weak, keep, out, shared): (_, _, _, Shared) =
        (ui.as_weak(), timer.clone(), dir.to_path_buf(), app.clone());
    // 操作 → 描画 → 右の欄を送りながら撮影、の順に進める
    timer.start(TimerMode::Repeated, Duration::from_millis(60), move || {
        let Some(ui) = weak.upgrade() else { return };
        if part == 0 && wait == 4 {
            while let Some((_, f)) = scenes.get(i).filter(|s| !s.0.starts_with(&only)) {
                f(&mut shared.ed.borrow_mut());
                i += 1;
            }
        }
        wait += 1;
        if wait < 5 {
            return;
        }
        if wait == 5 {
            match scenes.get(i) {
                Some((name, f)) => {
                    let g = ui.global::<crate::App>();
                    g.set_renaming(0);
                    // 小さい窓で撮った後は、ここで元の大きさに戻す
                    if ["26", "8", "9"].iter().any(|n| name.starts_with(n)) {
                        ui.window().set_size(LogicalSize::new(1320.0, 840.0));
                    }
                    // 右の欄が切れないかを、小さい窓でも確かめる
                    if name.ends_with("小さい窓") {
                        ui.window().set_size(LogicalSize::new(1024.0, 700.0));
                    }
                    let mut e = shared.ed.borrow_mut();
                    f(&mut e);
                    // 出力の画面では、書き出した DXF もほかのソフトで検査できるように残す
                    if e.printing() {
                        let r = e.save_pdf(&out.join(format!("{name}.pdf")));
                        println!("{name}: {r:?}");
                    } else if name.contains("出力") && !e.job().blocked() {
                        let r = output::save(&e.job(), &out, name);
                        println!("{name}: {:?}", r.map(|l| l.len()));
                    }
                    let chosen = e.parts.first().copied();
                    drop(e);
                    if name.ends_with("名前の書き換え")
                        && let Some(id) = chosen
                    {
                        g.set_renaming(id as i32);
                    }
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
        if hidden - done > 1.0
            && shared.ed.borrow().dialog == Dialog::None
            && shared.ed.borrow().tip().is_none()
        {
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
        e.run(Cmd::Silhouette, 0);
        time(
            "しきい値を変える（シルエット）",
            &mut e,
            12,
            &mut |e, i| e.set(Field::Threshold, 0, &(100 + i * 5).to_string()),
        );
        time(
            "明るさのむらに合わせる",
            &mut e,
            2,
            &mut |e, _| e.run(Cmd::Flatten, 0),
        );
        e.go(Step::Shape);
        e.run(Cmd::Recognize, 0);
        time(
            "認識の画面でしきい値を変える",
            &mut e,
            12,
            &mut |e, i| e.set(Field::Threshold, 0, &(100 + i * 5).to_string()),
        );
        e.run(Cmd::Cancel, 0);
        e.run(Cmd::RecogDiscard, 0);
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
        e.run(Cmd::OutPdf, 0);
        e.run(Cmd::PrintPicture, 1);
        println!("  紙 {} 枚", e.doc.print.sheets.len());
        time("PDF の画面の拡大・縮小", &mut e, 40, zoom);
        e.run(Cmd::Fit, 0);
        let middle = e
            .sheet_view
            .to_screen(e.doc.print.sheets[0].rect().center());
        e.down(middle, Button::Left, Mods::default());
        time("紙をドラッグ", &mut e, 40, &mut |e, i| {
            e.moved(middle + pt(10.0 + i as f64 * 3.0, i as f64), false)
        });
        e.up(middle);
        e.run(Cmd::OutDxf, 0);
        let id = e.parts[0];
        println!(
            "  点の数 {}",
            e.doc.part(id).expect("部品").lines[0].path.v.len()
        );
    }
}
