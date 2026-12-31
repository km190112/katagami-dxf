//! 最新版の確かめ。ボタンを押したときだけ、GitHub に訊く。版の番号や端末の情報は送らない。

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub const REPO: &str = "https://github.com/km190112/katagami-dxf";
/// この版を公開する日。版を上げるたびに直す。配布物を作る日と違うと、build-release.ps1 が止まる
pub const RELEASED: &str = "2027-01-01";
const API: &str = "https://api.github.com/repos/km190112/katagami-dxf/releases/latest";
/// 応答として読む大きさの上限
const LIMIT: u64 = 1_000_000;
/// 黒い窓を出さない
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Windows の部品は、ここからの場所で呼ぶ。名前だけで呼ぶと、ソフトの横に置かれた偽物が先に動く。
pub fn windows_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .unwrap_or_else(|| "C:\\Windows".into())
        .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    /// 「v」はあってもなくてもよい。数字 3 つのほかは受け付けない。
    pub fn parse(s: &str) -> Option<Version> {
        let mut n = s.strip_prefix('v').unwrap_or(s).split('.').map(|x| {
            // parse だけだと「+1」も通る
            x.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| x.parse().ok())
                .flatten()
        });
        let v = Version(n.next()??, n.next()??, n.next()??);
        n.next().is_none().then_some(v)
    }

    pub fn current() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("版の番号")
    }

    /// ダウンロードのページ。応答の URL は使わず、数字から組み立てる。
    pub fn page(self) -> String {
        format!("{REPO}/releases/tag/v{self}")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// 「このソフトについて」に出す、確かめの状態。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    #[default]
    Idle,
    Busy,
    Latest,
    Newer(Version),
    Failed,
}

impl Check {
    /// 小窓を開き直したら結果は消す。確かめている途中なら、そのまま待つ。
    pub fn reopen(&mut self) {
        if *self != Check::Busy {
            *self = Check::Idle;
        }
    }

    /// 問い合わせを始めてよければ true。
    pub fn start(&mut self) -> bool {
        let ok = *self != Check::Busy;
        *self = Check::Busy;
        ok
    }

    pub fn finish(&mut self, latest: Option<Version>) {
        *self = match latest {
            None => Check::Failed,
            Some(v) if v > Version::current() => Check::Newer(v),
            Some(_) => Check::Latest,
        };
    }

    pub fn text(self) -> String {
        match self {
            Check::Idle => String::new(),
            Check::Busy => "確かめています…".into(),
            Check::Latest => format!("最新版です ({})。", Version::current()),
            Check::Newer(v) => format!("新しい版 {v} があります。"),
            Check::Failed => {
                "確かめられませんでした。インターネットの接続を確かめてください。".into()
            }
        }
    }
}

/// 応答の中の、版の番号だけを使う。
fn tag(body: &[u8]) -> Option<Version> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    Version::parse(v.get("tag_name")?.as_str()?)
}

/// GitHub に、公開している最新版を訊く。時間がかかるので、別のスレッドで呼ぶ。
pub fn latest() -> Option<Version> {
    let mut child = Command::new(windows_dir().join("System32").join("curl.exe"))
        // -q は先頭に置く。使う人の .curlrc を読まない
        .args(["-q", "-sS", "--fail", "--proto", "=https"])
        .args(["--max-time", "10", "--max-filesize", "1000000"])
        .args(["-A", "katagami-dxf"])
        .args(["-H", "Accept: application/vnd.github+json", API])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut body = Vec::new();
    let read = child
        .stdout
        .take()
        .map(|out| out.take(LIMIT + 1).read_to_end(&mut body));
    if !matches!(read, Some(Ok(_))) || body.len() as u64 > LIMIT {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    if !child.wait().ok()?.success() {
        return None;
    }
    tag(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn リリース日は_年月日の形で書く() {
        let n: Vec<u32> = RELEASED.split('-').map(|x| x.parse().unwrap()).collect();
        assert_eq!(RELEASED.len(), 10);
        assert!(n.len() == 3 && n[0] >= 2027, "{RELEASED}");
        assert!(
            (1..=12).contains(&n[1]) && (1..=31).contains(&n[2]),
            "{RELEASED}"
        );
    }

    #[test]
    fn 版の番号を読む() {
        assert_eq!(Version::parse("v0.11.0"), Some(Version(0, 11, 0)));
        assert_eq!(Version::parse("1.2.3"), Some(Version(1, 2, 3)));
        for bad in [
            "",
            "v",
            "1.2",
            "1.2.3.4",
            "1..3",
            "1.2.",
            "vv1.2.3",
            "V1.2.3",
            "+1.2.3",
            "-1.2.3",
            " 1.2.3",
            "1.2.3 ",
            "1.2.3-beta",
            "1.2.x",
            "１.2.3",
            "4294967296.0.0",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn 版は数値で比べる() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("0.9.0") < v("0.11.0"));
        assert!(v("0.11.9") < v("0.11.10"));
        assert!(v("0.99.99") < v("1.0.0"));
    }

    #[test]
    fn 開くページは数字から組み立てる() {
        assert_eq!(
            Version::parse("v00.012.0").unwrap().page(),
            "https://github.com/km190112/katagami-dxf/releases/tag/v0.12.0"
        );
    }

    #[test]
    fn 応答から版の番号を読む() {
        let body = br#"{"tag_name":"v0.12.0","html_url":"https://example.com/"}"#;
        assert_eq!(tag(body), Some(Version(0, 12, 0)));
        for bad in [
            &br#"{"name":"v0.12.0"}"#[..],
            br#"{"tag_name":12}"#,
            br#"{"tag_name":"latest"}"#,
            br#"{"tag_name":"v0.12.0""#,
            b"<html></html>",
            b"",
        ] {
            assert_eq!(tag(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn 確かめた結果を分ける() {
        let mut c = Check::Busy;
        let now = Version::current();
        c.finish(Some(now));
        assert_eq!(c, Check::Latest);
        c.finish(Some(Version(0, 0, 1)));
        assert_eq!(c, Check::Latest);
        let new = Version(now.0, now.1 + 1, 0);
        c.finish(Some(new));
        assert_eq!(c, Check::Newer(new));
        c.finish(None);
        assert_eq!(c, Check::Failed);
    }

    #[test]
    fn 確かめている間は二度問い合わせない() {
        let mut c = Check::default();
        assert!(c.start());
        assert!(!c.start());
        // 閉じて開き直しても同じ
        c.reopen();
        assert_eq!(c, Check::Busy);
        assert!(!c.start());
        c.finish(None);
        c.reopen();
        assert_eq!(c, Check::Idle);
        assert!(c.start());
    }

    #[test]
    #[ignore = "GitHub に接続する"]
    fn 公開している最新版を訊く() {
        let v = latest().expect("応答");
        println!("最新版 {v}");
        assert!(v >= Version(0, 11, 0));
    }
}
