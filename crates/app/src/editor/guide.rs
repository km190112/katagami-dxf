//! 初めて使う人への案内。画面の場所を 1 つずつ指して、吹き出しで説明する。
//! 起動して初めの画面で全体の流れを、手順を初めて開いたときにその手順の説明を出す。

use super::Editor;
use crate::{Cmd, Dialog, Spot, Step};

/// 吹き出し 1 つ分。
pub struct Tip {
    pub spot: Spot,
    pub title: &'static str,
    pub text: &'static str,
}

const fn tip(spot: Spot, title: &'static str, text: &'static str) -> Tip {
    Tip { spot, title, text }
}

const START: &[Tip] = &[
    tip(
        Spot::Steps,
        "作業の流れ",
        "左の「1 取り込み」から順に進めます。使わない手順は、飛ばしてかまいません。",
    ),
    tip(
        Spot::Open,
        "ここから始めます",
        "型紙の写真、PDF、DXF を選びます。ファイルをこの画面へドラッグしても開けます。",
    ),
    tip(
        Spot::Lists,
        "画像と部品の一覧",
        "取り込んだ画像と、切り抜いた部品が並びます。クリックすると選べます。",
    ),
    tip(
        Spot::Sheet,
        "作業シート",
        "部品を並べる場所です。ホイールで拡大・縮小し、右ボタンのドラッグで動かします。",
    ),
    tip(
        Spot::Panel,
        "操作の欄",
        "選んだ手順で使うボタンが出ます。下に続くときは、ホイールで送ります。",
    ),
    tip(
        Spot::Hint,
        "迷ったら、ここを見る",
        "「次にすること」に、今やることが出ます。その下には、操作の結果が出ます。",
    ),
    tip(
        Spot::Tools,
        "元に戻す・保存・設定",
        "間違えたら「元に戻す」を押します。この案内は、「情報」からもう一度見られます。",
    ),
];
const CORRECT: &[Tip] = &[tip(
    Spot::Panel,
    "写真を直す",
    "斜めから撮った写真の傾きや、レンズのゆがみを直します。まっすぐな画像や図面なら、飛ばしてかまいません。",
)];
const ARRANGE: &[Tip] = &[
    tip(
        Spot::Crop,
        "部品を切り抜く",
        "囲み方を選び、画像の上で型紙を囲みます。囲んだ中が、1 つの部品になります。",
    ),
    tip(
        Spot::Scale,
        "実際の大きさにする",
        "部品を選び、幅か高さに実物の寸法を入れます。ここを決めないと、実寸の型紙になりません。",
    ),
];
const PEN: &[Tip] = &[tip(
    Spot::Panel,
    "ペンで描く線を作る",
    "ペンの付いた機械で、縫い線や文字を描くための手順です。ペンを使わないときは、飛ばして「カット線」へ進みます。",
)];
const SHAPE: &[Tip] = &[
    tip(
        Spot::Trace,
        "画像から線を作る",
        "部品を選んで「外形を認識…」を押すと、画像の輪郭がカット線になります。",
    ),
    tip(
        Spot::Draw,
        "自分で線を書く",
        "切り離す線は「CUT」、途中まで切る線は「HALF」を選んでから、下の形を選んで書きます。",
    ),
];
const OUTPUT: &[Tip] = &[
    tip(
        Spot::Checks,
        "切る前の点検",
        "線の切れ目や、はみ出しがあれば、ここに出ます。クリックすると、その場所を見られます。",
    ),
    tip(
        Spot::Works,
        "機械に渡す線を選ぶ",
        "出す線にチェックを付けます。制御ソフトがペンと刃を何で見分けるかは、「線の分け方の設定…」で合わせます。",
    ),
    tip(
        Spot::Export,
        "DXF を保存する",
        "「DXF を保存…」で保存し、制御ソフトで開きます。紙に刷るときは、上の「PDF（紙に印刷）」を選びます。",
    ),
];

/// 案内の名前。見たかどうかを、この名前で設定に残す。
const ALL: [&str; 6] = ["start", "correct", "arrange", "pen", "shape", "output"];

fn name_of(step: Step) -> &'static str {
    match step {
        Step::Import => "start",
        Step::Correct => "correct",
        Step::Arrange => "arrange",
        Step::Pen => "pen",
        Step::Shape => "shape",
        Step::Output => "output",
    }
}

pub fn tips(step: Step) -> &'static [Tip] {
    match step {
        Step::Import => START,
        Step::Correct => CORRECT,
        Step::Arrange => ARRANGE,
        Step::Pen => PEN,
        Step::Shape => SHAPE,
        Step::Output => OUTPUT,
    }
}

/// 案内の間に効かせる命令か。ほかは、後ろの画面を誤って動かすので効かせない。
pub fn is_guide(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::GuideNext | Cmd::GuideBack | Cmd::GuideQuit | Cmd::GuideAgain
    )
}

/// 案内の進み具合。
#[derive(Default)]
pub struct Guide {
    /// 案内を出すか。画面を開いたときに入れる
    pub on: bool,
    /// 出している手順と、何番目か
    now: Option<(Step, usize)>,
}

impl Editor {
    /// 今の画面で出す案内を決める。描く前に毎回呼ぶ。
    pub fn sync_guide(&mut self) {
        // PDF の画面には、案内で指す物がない
        let fits = self.guide.on && self.recog.is_none() && !self.printing();
        let new = !self.set.guide_seen.iter().any(|n| n == name_of(self.step));
        self.guide.now = match self.guide.now {
            _ if !fits || !new => None,
            Some((step, i)) if step == self.step => Some((step, i)),
            _ => Some((self.step, 0)),
        };
    }

    /// 出している吹き出しと、その番号と数。小窓が開いている間は、閉じるのを待つ。
    pub fn tip(&self) -> Option<(&'static Tip, usize, usize)> {
        let (step, i) = self.guide.now.filter(|_| self.dialog == Dialog::None)?;
        let list = tips(step);
        Some((list.get(i)?, i, list.len()))
    }

    pub(super) fn guide_command(&mut self, cmd: Cmd) {
        if cmd == Cmd::GuideAgain {
            self.set.guide_seen.clear();
            self.set_dirty = true;
            self.guide.on = true;
            self.guide.now = None;
            self.close_dialog();
            self.go(Step::Import);
            return self.sync_guide();
        }
        let (Some((_, i, count)), Some((step, _))) = (self.tip(), self.guide.now) else {
            return;
        };
        match cmd {
            Cmd::GuideNext if i + 1 < count => self.guide.now = Some((step, i + 1)),
            Cmd::GuideNext => self.guide_seen(&[name_of(step)]),
            Cmd::GuideBack => self.guide.now = Some((step, i.saturating_sub(1))),
            // やめた人には、ほかの手順の案内も出さない
            _ => self.guide_seen(&ALL),
        }
    }

    fn guide_seen(&mut self, names: &[&str]) {
        for n in names {
            if !self.set.guide_seen.iter().any(|s| s == n) {
                self.set.guide_seen.push(n.to_string());
            }
        }
        self.set_dirty = true;
        self.guide.now = None;
    }
}
