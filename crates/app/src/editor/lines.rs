//! 線をマウスとキーで動かす、大きさを変える、まとめて消す。

use super::*;
use katagami_core::doc::stretched;
use std::collections::{HashMap, HashSet};

/// つかんだときの線の形。引いている間は、ここから作り直す
pub(super) type Held = Arc<Vec<(Id, Path)>>;

/// 選んでいる線を囲む枠。部品の向きに沿う。
#[derive(Clone, Copy)]
pub struct LineBox {
    /// 元の単位
    pub rect: Rect,
    /// 元の単位 → 作業シート
    pub to_sheet: Affine,
    /// 文字の枠。縦横の比を保つので、角のつまみだけを出す
    pub corners_only: bool,
}

impl LineBox {
    /// 端の位置。-1 は小さい側、0 は真ん中、1 は大きい側
    fn at(&self, hx: i8, hy: i8) -> Pt {
        let (c, r) = (self.rect.center(), self.rect);
        let half = pt(r.w() * hx as f64, r.h() * hy as f64) * 0.5;
        self.to_sheet.apply(c + half)
    }
    pub fn corners(&self) -> [Pt; 4] {
        self.rect.corners().map(|c| self.to_sheet.apply(c))
    }
    /// つまみ。幅か高さがない向きには出さない
    pub fn handles(&self) -> impl Iterator<Item = (i8, i8, Pt)> + '_ {
        let (w, h) = (self.rect.w(), self.rect.h());
        let corners = self.corners_only;
        [-1i8, 0, 1]
            .into_iter()
            .flat_map(|hy| [-1i8, 0, 1].map(|hx| (hx, hy)))
            .filter(move |&(hx, hy)| {
                (hx, hy) != (0, 0)
                    && (!corners || hx != 0 && hy != 0)
                    && (hx == 0 || w > 1e-9)
                    && (hy == 0 || h > 1e-9)
            })
            .map(|(hx, hy)| (hx, hy, self.at(hx, hy)))
    }
    /// `q` でつかめるつまみ。枠の内側は 4 分の 1 までにして、小さい枠でも真ん中で動かせるようにする
    pub(super) fn handle_at(&self, q: Pt, near: f64) -> Option<(i8, i8, Pt)> {
        let c = self.rect.center();
        let o = self.to_sheet.apply(c);
        // 画面の向きでの、枠の軸の向きと長さ
        let axis = |unit: Pt, len: f64| {
            let d = self.to_sheet.apply(c + unit) - o;
            (d.unit(), len * d.len())
        };
        let (ex, w) = axis(pt(1.0, 0.0), self.rect.w());
        let (ey, h) = axis(pt(0.0, 1.0), self.rect.h());
        let dot = |a: Pt, b: Pt| a.x * b.x + a.y * b.y;
        let (x, y) = (dot(q - o, ex), dot(q - o, ey));
        let ok = |d: f64, side: i8, len: f64| {
            // 画面で 1 画素もない向きは、ただの線として扱う
            let inward = if len <= near / REACH {
                near
            } else {
                near.min(len / 4.0)
            };
            if side == 0 {
                d.abs() <= inward
            } else {
                (-inward..=near).contains(&(d * side as f64))
            }
        };
        self.handles()
            .filter_map(|(hx, hy, at)| {
                let (dx, dy) = (x - w / 2.0 * hx as f64, y - h / 2.0 * hy as f64);
                (ok(dx, hx, w) && ok(dy, hy, h)).then_some((dx.hypot(dy), (hx, hy, at)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|f| f.1)
    }
}

/// 折れ線が、四角に掛かるか。
fn crosses(points: &[Pt], closed: bool, r: &Rect) -> bool {
    // 線分を四角で切り詰めて、残るかを見る
    let cut = |a: Pt, b: Pt| {
        let d = b - a;
        let (mut from, mut to) = (0.0f64, 1.0f64);
        for (p, q) in [
            (-d.x, a.x - r.min.x),
            (d.x, r.max.x - a.x),
            (-d.y, a.y - r.min.y),
            (d.y, r.max.y - a.y),
        ] {
            if p == 0.0 {
                if q < 0.0 {
                    return false;
                }
            } else if p < 0.0 {
                from = from.max(q / p);
            } else {
                to = to.min(q / p);
            }
        }
        from <= to
    };
    let last = closed.then(|| points.last().zip(points.first())).flatten();
    points.windows(2).any(|w| cut(w[0], w[1])) || last.is_some_and(|(a, b)| cut(*a, *b))
}

impl Editor {
    pub fn line_box(&self) -> Option<LineBox> {
        if self.in_image() || self.printing() {
            return None;
        }
        // 文字を 1 つだけ選んでいれば、文字全体の枠
        if let Some(t) = self.text()
            && self.step != Step::Output
            && (self.tool == Tool::Select || self.tool == Tool::Lines && self.lines.is_empty())
        {
            return Some(LineBox {
                rect: self.doc.extent(t)?,
                to_sheet: self.doc.to_sheet(t),
                corners_only: true,
            });
        }
        if self.tool != Tool::Lines || self.lines.is_empty() {
            return None;
        }
        let p = self.part()?;
        let picked: HashSet<&Id> = self.lines.iter().collect();
        let rect = p
            .lines
            .iter()
            .filter(|l| picked.contains(&l.id))
            .filter_map(|l| l.path.bounds())
            .reduce(Rect::union)?;
        Some(LineBox {
            rect,
            to_sheet: self.doc.to_sheet(p),
            corners_only: false,
        })
    }

    fn held(&self) -> Option<(Id, Held)> {
        let p = self.part()?;
        let picked: HashSet<&Id> = self.lines.iter().collect();
        let list: Vec<(Id, Path)> = p
            .lines
            .iter()
            .filter(|l| picked.contains(&l.id))
            .map(|l| (l.id, l.path.clone()))
            .collect();
        (!list.is_empty()).then(|| (p.id, Arc::new(list)))
    }

    fn grab_lines(&mut self, q: Pt, click: Option<Id>) {
        if let Some((part, start)) = self.held() {
            self.drag = Drag::Lines {
                part,
                from: q,
                start,
                click,
                on: false,
            };
        }
    }

    pub(super) fn down_lines(&mut self, q: Pt, near: f64, mods: Mods) {
        let add = mods.ctrl || mods.shift;
        if self.grab_corner(q, near) {
            return;
        }
        // 文字は丸ごと選んで動かす
        let on_text = self
            .doc
            .parts
            .iter()
            .any(|p| p.text.is_some() && !self.other_text(p) && self.doc.hit(p, q, near));
        if on_text {
            self.lines.clear();
            self.points.clear();
            return self.down_select(q, near, mods);
        }
        let frame = self.line_box();
        // つまみは、Shift を押しながらでもつかめる
        if let Some(b) = frame
            && let Some((hx, hy, at)) = b.handle_at(q, near)
            && let Some((part, start)) = self.held()
        {
            self.drag = Drag::Size {
                part,
                hx,
                hy,
                rect: b.rect,
                off: at - q,
                start,
                k: pt(1.0, 1.0),
                on: false,
            };
            return;
        }
        match self.line_at(q, near) {
            Some((part, line)) if add => self.pick_line(part, line, true),
            Some((part, line)) => {
                if self.parts.first() == Some(&part) && self.lines.contains(&line) {
                    // 動かさずに離したら、その 1 本だけにする
                    self.grab_lines(q, Some(line));
                } else {
                    self.pick_line(part, line, false);
                    self.grab_lines(q, None);
                }
            }
            None if !add && frame.is_some_and(|b| self.in_frame(&b, q)) => self.grab_lines(q, None),
            None => {
                if !add {
                    self.lines.clear();
                }
                self.drag = Drag::Band { from: q, add };
            }
        }
    }

    /// 閉じた線を選んでいれば、枠の内側でもつかめる。
    fn in_frame(&self, b: &LineBox, q: Pt) -> bool {
        let closed = self.part().is_some_and(|p| {
            p.lines
                .iter()
                .any(|l| l.path.closed && self.lines.contains(&l.id))
        });
        closed
            && b.to_sheet
                .inverse()
                .is_some_and(|m| b.rect.contains(m.apply(q)))
    }

    /// 線も枠もない所をクリックした。画像の上ならその部品を選び、何もなければ選択を外す。
    pub(super) fn click_blank(&mut self, q: Pt) {
        let hit = |origin: bool| {
            self.doc.parts.iter().rev().find(|p| {
                p.origin == origin && self.doc.picture(p).is_some() && self.doc.hit(p, q, 0.0)
            })
        };
        match hit(false).or_else(|| hit(true)).map(|p| p.id) {
            Some(id) => self.select(id, false),
            None => {
                self.parts.clear();
                self.lines.clear();
                self.stale();
            }
        }
    }

    /// つかんだときの形を `f` で変えて、書き戻す。
    fn put_lines(&mut self, part: Id, start: &[(Id, Path)], f: impl Fn(&Path) -> Path) {
        let from: HashMap<Id, &Path> = start.iter().map(|(id, p)| (*id, p)).collect();
        let Some(p) = self.doc.part_mut(part) else {
            return;
        };
        for l in Arc::make_mut(&mut p.lines) {
            if let Some(src) = from.get(&l.id) {
                let new = f(src);
                l.edited |= l.traced && new != l.path;
                l.path = new;
            }
        }
    }

    pub(super) fn move_lines(&mut self, part: Id, start: &[(Id, Path)], by: Pt) {
        let Some(back) = self
            .doc
            .part(part)
            .and_then(|p| self.doc.to_sheet(p).inverse())
        else {
            return;
        };
        let d = back.apply(by) - back.apply(pt(0.0, 0.0));
        self.put_lines(part, start, |p| p.transform(&Affine::translate(d), 1e-3));
    }

    /// つまみを `q` まで引いたときの、横と縦の倍率。
    pub(super) fn ratio_to(
        &self,
        part: Id,
        (hx, hy): (i8, i8),
        rect: Rect,
        q: Pt,
        shift: bool,
    ) -> Option<Pt> {
        let p = self.doc.part(part)?;
        let u = self.doc.to_sheet(p).inverse()?.apply(q);
        let (sx, sy) = self.doc.scale_of(p);
        let one = |side: i8, u: f64, lo: f64, hi: f64, scale: f64| {
            let len = hi - lo;
            if side == 0 || len <= 1e-9 {
                return (1.0, 0.0);
            }
            let anchor = if side > 0 { lo } else { hi };
            // 1 mm より小さくしない。初めから小さい線は、今より小さくしない
            let least = (1.0 / scale / len).min(1.0);
            ((u - anchor) * side as f64 / len, least)
        };
        let (kx, lx) = one(hx, u.x, rect.min.x, rect.max.x, sx);
        let (ky, ly) = one(hy, u.y, rect.min.y, rect.max.y, sy);
        Some(if shift && hx != 0 && hy != 0 {
            let k = kx.max(ky).max(lx).max(ly);
            pt(k, k)
        } else {
            pt(kx.max(lx), ky.max(ly))
        })
    }

    /// 反対側の角・辺を動かさずに、大きさを変える。`tol` は円弧を折れ線にするときの細かさ。
    pub(super) fn size_lines(
        &mut self,
        part: Id,
        (hx, hy): (i8, i8),
        rect: Rect,
        start: &[(Id, Path)],
        k: Pt,
        tol: f64,
    ) {
        let side = |s: i8, lo: f64, hi: f64| if s < 0 { hi } else { lo };
        let anchor = pt(
            side(hx, rect.min.x, rect.max.x),
            side(hy, rect.min.y, rect.max.y),
        );
        self.put_lines(part, start, |p| stretched(p, anchor, k.x, k.y, tol));
    }

    /// 引いている間の細かさ。画面の半画素でよい。点の多い線でも重くならないようにする。
    pub(super) fn rough(&self, part: Id) -> f64 {
        let scale = self.doc.part(part).map_or(1.0, |p| {
            let (sx, sy) = self.doc.scale_of(p);
            sx.min(sy)
        });
        (0.5 / (self.view().zoom * scale).max(1e-12)).max(1e-3)
    }

    /// 大きさを変えている間の、幅と高さ。縮尺が決まっていなければ None。
    pub fn sizing(&self) -> Option<(f64, f64)> {
        if let Drag::Grow { part, on: true, .. } = self.drag {
            return self.doc.frame_size(self.doc.part(part)?);
        }
        let Drag::Size {
            part,
            rect,
            k,
            on: true,
            ..
        } = &self.drag
        else {
            return None;
        };
        let p = self.doc.part(*part).filter(|p| self.doc.decided(p))?;
        let now = Rect::new(pt(0.0, 0.0), pt(rect.w() * k.x, rect.h() * k.y));
        Some(self.doc.size_of_box(p, now))
    }

    /// 矢印キーで線を動かす。
    pub(super) fn nudge_lines(&mut self, by: Pt) {
        let Some((part, start)) = self.held() else {
            return;
        };
        let Some(back) = self
            .doc
            .part(part)
            .and_then(|p| self.doc.to_sheet(p).inverse())
        else {
            return;
        };
        let d = back.apply(by) - back.apply(pt(0.0, 0.0));
        let picked: HashSet<Id> = start.iter().map(|s| s.0).collect();
        self.edit_run(Field::LineW, |doc| {
            let Some(p) = doc.part_mut(part) else { return };
            for l in Arc::make_mut(&mut p.lines)
                .iter_mut()
                .filter(|l| picked.contains(&l.id))
            {
                l.path = l.path.transform(&Affine::translate(d), 1e-3);
                l.edited |= l.traced;
            }
        });
    }

    /// 四角に掛かる線。(部品, 線)。広げた後の線に掛かっても数える。
    pub(super) fn lines_in(&mut self, r: Rect) -> Vec<(Id, Id)> {
        let ids: Vec<Id> = self.doc.parts.iter().map(|p| p.id).collect();
        let mut found = Vec::new();
        for id in ids {
            let cuts = self.cuts(id);
            let Some(p) = self.doc.part(id).filter(|p| !p.is_print_text()) else {
                continue;
            };
            let hit = |path: &Path, m: &Affine| {
                let Some(b) = path.bounds() else { return false };
                Rect::of(b.corners().map(|c| m.apply(c))).is_some_and(|b| r.touches(&b))
                    && crosses(&path.transform(m, 0.1).flatten(0.1), path.closed, &r)
            };
            let (own, placed) = (self.doc.to_sheet(p), p.placement());
            let wide: HashSet<Id> = cuts
                .iter()
                .filter(|c| hit(&c.path, &placed))
                .map(|c| c.line)
                .collect();
            let lines = p.lines.iter();
            found.extend(
                lines
                    .filter(|l| self.touches(l.kind))
                    .filter(|l| wide.contains(&l.id) || hit(&l.path, &own))
                    .map(|l| (id, l.id)),
            );
        }
        found
    }

    /// 「囲んで消す」で、今引いている四角に掛かる線。
    pub fn swept(&self) -> &[(Id, Id)] {
        match &self.drag {
            Drag::Sweep { hit, .. } => hit,
            _ => &[],
        }
    }

    /// 線を消す。画像がなく線もなくなった部品は、部品ごと消す。戻り値は消した本数。
    pub(super) fn erase(&mut self, list: &[(Id, Id)]) -> Option<usize> {
        let mut by: HashMap<Id, HashSet<Id>> = HashMap::new();
        for (part, line) in list {
            by.entry(*part).or_default().insert(*line);
        }
        let n = by.values().map(HashSet::len).sum();
        self.edit(|d| {
            for (part, lines) in &by {
                let p = d.part_mut(*part).ok_or("部品がありません。")?;
                Arc::make_mut(&mut p.lines).retain(|l| !lines.contains(&l.id));
                if p.lines.is_empty() {
                    let source = p.source;
                    if d.source(source).is_none_or(|s| s.image.is_none()) {
                        d.remove_part(*part);
                    }
                }
            }
            Ok(n)
        })
    }

    pub(super) fn sweep(&mut self, r: Rect) {
        // ただのクリックでは消さない
        if r.w().max(r.h()) * self.sheet_view.zoom < 4.0 {
            return;
        }
        let list = self.lines_in(r);
        if list.is_empty() {
            return self.say("囲みに掛かる線がありません。");
        }
        if let Some(n) = self.erase(&list) {
            self.say(format!("線を {n} 本消しました。"));
        }
        self.clean();
        self.sync_print();
    }

    /// 選んでいる部品の、なければ全部の部品の線を消す。
    pub(super) fn clear_lines(&mut self) {
        let picked = &self.parts;
        let list: Vec<(Id, Id)> = self
            .doc
            .parts
            .iter()
            .filter(|p| !p.is_print_text() && (picked.is_empty() || picked.contains(&p.id)))
            .flat_map(|p| {
                let lines = p.lines.iter().filter(|l| self.touches(l.kind));
                lines.map(|l| (p.id, l.id))
            })
            .collect();
        if list.is_empty() {
            return self.say("消す線がありません。");
        }
        if let Some(n) = self.erase(&list) {
            self.say(format!("線を {n} 本消しました。「元に戻す」で戻せます。"));
        }
    }
}
