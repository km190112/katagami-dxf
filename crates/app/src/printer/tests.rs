use super::*;
use katagami_core::doc::Doc;
use katagami_core::geom::{Path as Line, Rect, pt};
use katagami_core::print::{self, Print, Sheet, Shown};
use katagami_core::store::Material;
use std::time::{Duration, Instant};

/// 実際の機械に送らない、Windows に付いている PDF 出力だけを使う
const PDF_PRINTER: &str = "Microsoft Print to PDF";

#[test]
fn 対応しない用紙は_替える先を示して止める() {
    assert_eq!(
        unsupported((420.0, 297.0)),
        "このプリンタは A3 に対応していません。紙を A4 に替えるか、別のプリンタを選んでください。"
    );
    assert_eq!(
        unsupported((210.0, 297.0)),
        "このプリンタは A4 に対応していません。紙を A3 に替えるか、別のプリンタを選んでください。"
    );
    assert_eq!(
        unsupported((850.0, 111.5)),
        "このプリンタは 850 × 111.5 mm に対応していません。紙を A4 か A3 に替えるか、別のプリンタを選んでください。"
    );
}

/// 100 mm の四角が、どの紙でも左上から (30, 40) mm に来る PDF。
fn square(papers: &[(f64, f64)]) -> Vec<u8> {
    let mut doc = Doc::new((3000.0, 2000.0));
    let side = Line::rect(Rect::new(pt(100.0, 100.0), pt(200.0, 200.0)));
    let id = doc.add_lines("型", vec![(side, true)], true).unwrap();
    let o = Print {
        sheets: papers
            .iter()
            .map(|p| Sheet {
                at: pt(70.0, 60.0),
                paper: *p,
            })
            .collect(),
        picture: Shown::None,
        label: false,
        number: false,
        frame: false,
        cross: false,
        ruler: false,
        ..Print::default()
    };
    print::write(&doc, &[id], &o, &Material::plain()).unwrap()
}

/// 1 列の濃い画素のまとまりの、真ん中の位置。
fn centers(dark: impl Iterator<Item = bool>) -> Vec<f64> {
    let mut out = Vec::new();
    let mut from = None;
    for (i, d) in dark.chain([false]).enumerate() {
        match (from, d) {
            (None, true) => from = Some(i),
            (Some(a), false) => {
                out.push((a + i) as f64 / 2.0);
                from = None;
            }
            _ => {}
        }
    }
    out
}

/// 書き出しは後から終わるので、読めるようになるまで待つ。
fn wait_for(file: &std::path::Path) -> Vec<u8> {
    let start = Instant::now();
    loop {
        if let Ok(b) = std::fs::read(file)
            && b.len() > 100
            && b[b.len() - 32..].windows(5).any(|w| w == b"%%EOF")
        {
            return b;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "書き出されない");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn pdf_出力へ刷ると_紙ごとの大きさと向きで_等倍になる() {
    let Ok(choice) = named(PDF_PRINTER) else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("katagami_print_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("out.pdf");
    // 3 つめは自由な大きさ。この出力先は一覧にない大きさを受け付けないので、一覧にある 257 × 364 mm
    let papers = [(420.0, 297.0), (210.0, 297.0), (364.0, 257.0)];
    print(&choice, &square(&papers), &papers, "型紙", Some(&file)).unwrap();
    let out = wait_for(&file);
    let pages = pdf::pages(&out).unwrap();
    assert_eq!(pages.len(), papers.len());
    // 10 画素 = 1 mm で画像にして測る
    for (i, (page, paper)) in pages.iter().zip(papers).enumerate() {
        assert!(
            (page.w_mm - paper.0).abs() < 1.0 && (page.h_mm - paper.1).abs() < 1.0,
            "{i}: {page:?}"
        );
        let (pic, _) = pdf::render(&out, i, 254.0).unwrap();
        let w = pic.w() as usize;
        let dark = |x: usize, y: usize| pic.px()[y * w + x][0] < 128;
        let across = centers((0..w).map(|x| dark(x, 900)));
        let down = centers((0..pic.h() as usize).map(|y| dark(800, y)));
        assert_eq!(
            (across.len(), down.len()),
            (2, 2),
            "{i}: {across:?} {down:?}"
        );
        let mm = |v: f64| v / 10.0;
        let (width, height) = (mm(across[1] - across[0]), mm(down[1] - down[0]));
        let (left, top) = (mm(across[0]), mm(down[0]));
        println!(
            "{}: ページ {:.2} × {:.2} mm、四角 {width:.2} × {height:.2} mm、左上 ({left:.2}, {top:.2})",
            i + 1,
            page.w_mm,
            page.h_mm
        );
        assert!((width - 100.0).abs() <= 0.3 && (height - 100.0).abs() <= 0.3);
        assert!((left - 30.0).abs() <= 0.5 && (top - 40.0).abs() <= 0.5);
    }
    // 扱えない大きさは、刷り始める前に止める。黙って別の紙にしない
    for odd in [(300.0, 500.0), (4000.0, 4000.0)] {
        let list = [(420.0, 297.0), odd];
        let none = dir.join("none.pdf");
        let why = print(&choice, &square(&list), &list, "型紙", Some(&none)).unwrap_err();
        assert_eq!(why, unsupported(odd));
        assert!(!none.exists());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
