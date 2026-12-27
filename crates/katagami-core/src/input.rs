//! 使う人が入れた数の読み取り。全角の数字と、mm・cm・m の単位を受け付ける。

fn half(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '　' | ' ' | ',' | '，' | '、' => None,
            '！'..='～' => char::from_u32(c as u32 - 0xfee0),
            'ー' | '−' | '‐' | '―' => Some('-'),
            _ => Some(c),
        })
        .collect::<String>()
        .to_lowercase()
        .replace('㎜', "mm")
        .replace('㎝', "cm")
        .replace("ミリ", "mm")
        .replace("センチ", "cm")
}

/// 長さを mm で返す。単位がなければ mm とみなす。
pub fn mm(text: &str) -> Result<f64, String> {
    let t = half(text);
    let (n, k) = [("mm", 1.0), ("cm", 10.0), ("m", 1000.0)]
        .iter()
        .find_map(|(u, k)| t.strip_suffix(u).map(|n| (n, *k)))
        .unwrap_or((&t, 1.0));
    match n.parse::<f64>() {
        Ok(v) if v.is_finite() && v.abs() < 1e6 => Ok(v * k),
        _ => Err(format!(
            "「{text}」は長さとして読めません。「30」や「3cm」のように入れてください。"
        )),
    }
}

/// 単位のない数。角度や個数に使う。
pub fn number(text: &str) -> Result<f64, String> {
    match half(text).trim_end_matches(['°', '度', '%']).parse::<f64>() {
        Ok(v) if v.is_finite() && v.abs() < 1e9 => Ok(v),
        _ => Err(format!("「{text}」は数として読めません。")),
    }
}

/// 図面の縮尺。「1:2」なら、図面の長さに 2 を掛けると実寸になる。「2」だけでも 1:2 とみなす。
pub fn ratio(text: &str) -> Result<f64, String> {
    let bad = || format!("「{text}」は縮尺として読めません。「1:2」のように入れてください。");
    let t = half(text).replace('/', ":");
    let (a, b) = t.split_once(':').unwrap_or(("1", &t));
    match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(a), Ok(b)) if a > 0.0 && b > 0.0 && (b / a).is_finite() => Ok(b / a),
        _ => Err(bad()),
    }
}

/// 余分な 0 を付けずに書く。
pub fn show(v: f64) -> String {
    let t = format!("{v:.2}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" { "0".into() } else { t.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 単位と全角を読む() {
        for (t, v) in [
            ("30", 30.0),
            ("3cm", 30.0),
            ("３ｃｍ", 30.0),
            (" 1.5 ㎝", 15.0),
            ("1.8m", 1800.0),
            ("−2", -2.0),
            ("1,200 mm", 1200.0),
            ("5ミリ", 5.0),
        ] {
            assert_eq!(mm(t).unwrap(), v, "{t}");
        }
        for t in ["", "abc", "3km", "1e99", "nan", "inf"] {
            assert!(mm(t).is_err(), "{t}");
        }
        assert_eq!(number("４５°").unwrap(), 45.0);
    }

    #[test]
    fn 図面の縮尺を読む() {
        for (t, v) in [
            ("1:2", 2.0),
            ("2:1", 0.5),
            ("１：５", 5.0),
            ("10", 10.0),
            ("1/2", 2.0),
        ] {
            assert_eq!(ratio(t).unwrap(), v, "{t}");
        }
        for t in ["0:1", "1:0", "", "-1:2", "a:b"] {
            assert!(ratio(t).is_err(), "{t}");
        }
        assert_eq!(
            [show(1.50), show(100.0), show(-0.001), show(2.344)],
            ["1.5", "100", "0", "2.34"]
        );
    }
}
