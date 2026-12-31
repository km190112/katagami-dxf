//! 文字の部品を置く・直す・大きさを変える。

use super::*;

impl Editor {
    /// 文字の部品を 1 つだけ選んでいれば、その部品。
    pub fn text(&self) -> Option<&Part> {
        self.part()
            .filter(|p| self.parts.len() == 1 && p.text.is_some())
    }

    /// 欄の高さ。空なら初期値。
    fn text_height(&self) -> Result<f64, String> {
        match self.form(Field::TextHeight).trim() {
            "" => Ok(text::DEFAULT_HEIGHT),
            t => input::mm(t),
        }
    }

    /// 欄の文字を置く。「切り抜き・配置」では印字、「ペン線」ではペン線、「カット線」ではカット線。
    pub(super) fn put_new_text(&mut self) -> Result<(), String> {
        let kind = match self.step {
            Step::Arrange => TextKind::Print,
            Step::Pen => TextKind::Pen,
            Step::Shape => TextKind::Cut,
            _ => {
                return Err(
                    "文字は「切り抜き・配置」「ペン線」「カット線」で置いてください。".into(),
                );
            }
        };
        let body = self.form(Field::TextBody).trim().to_string();
        let height = self.text_height()?;
        // 選んでいる部品に載せる。文字を選んでいれば、同じ部品に
        let host = self
            .part()
            .and_then(|p| match &p.text {
                Some(t) => t.host,
                None => Some(p.id),
            })
            .and_then(|id| self.doc.part(id));
        let middle = host.and_then(|p| {
            let b = self
                .doc
                .outline_box(p)
                .or_else(|| self.doc.picture_box(p))
                .or_else(|| self.doc.extent(p))?;
            Some(self.doc.to_sheet(p).apply(b.center()))
        });
        let host = host.map(|p| p.id);
        let at = middle.unwrap_or_else(|| {
            let (w, h) = self.size;
            self.view().to_sheet(pt(w as f64 / 2.0, h as f64 / 2.0))
        });
        let text = Text {
            body,
            height,
            kind,
            host,
        };
        if let Some(id) = self.edit(|d| d.add_text(text, at)) {
            self.pick(if kind == TextKind::Print {
                Tool::Select
            } else {
                Tool::Lines
            });
            self.select(id, false);
            self.say("文字を置きました。ドラッグで動かせます。");
        }
        Ok(())
    }

    /// 次の文字を書けるように、欄を空にする。載せていた部品を選び直す。
    pub(super) fn next_text(&mut self) {
        match self.text().and_then(Part::host) {
            Some(host) => self.select(host, false),
            None => {
                self.parts.clear();
                self.lines.clear();
                self.stale();
            }
        }
        self.put(Field::TextBody, "");
    }

    /// 文字の欄と高さの欄。文字の部品を選んでいれば、その場で直す。
    pub(super) fn set_text_field(&mut self, f: Field, value: &str) -> Result<(), String> {
        let value = value.trim();
        let Some((id, mut t)) = self.text().and_then(|p| Some((p.id, p.text.clone()?))) else {
            self.put(f, value);
            return Ok(());
        };
        if f == Field::TextBody {
            t.body = value.into();
        } else {
            t.height = input::mm(value)?;
        }
        if self.text().and_then(|p| p.text.as_ref()) != Some(&t) {
            self.edit(|d| d.set_text(id, &t.body, t.height));
        }
        Ok(())
    }

    /// 文字の角のつまみをつかむ。
    pub(super) fn grab_corner(&mut self, q: Pt, near: f64) -> bool {
        let Some((frame, p)) = self.line_box().zip(self.text()) else {
            return false;
        };
        let Some((hx, hy, corner)) = frame.handle_at(q, near) else {
            return false;
        };
        let Some(t) = &p.text else { return false };
        let back = pt(-hx as f64 * frame.rect.w(), -hy as f64 * frame.rect.h()) * 0.5;
        self.drag = Drag::Grow {
            part: p.id,
            anchor: frame.to_sheet.apply(frame.rect.center() + back),
            corner,
            off: corner - q,
            pos: p.pos,
            height: t.height,
            on: false,
        };
        true
    }

    /// つかんだ角を `q` まで引く。反対の角は動かさない。
    pub(super) fn grow(
        &mut self,
        part: Id,
        (anchor, corner): (Pt, Pt),
        q: Pt,
        pos: Pt,
        height: f64,
    ) {
        let d = corner - anchor;
        let k = (q - anchor).dot(d) / d.dot(d).max(1e-12);
        let new =
            ((height * k * 10.0).round() / 10.0).clamp(*text::HEIGHT.start(), *text::HEIGHT.end());
        let Some(body) = self
            .doc
            .part(part)
            .and_then(|p| p.text.as_ref())
            .map(|t| t.body.clone())
        else {
            return;
        };
        if self.doc.set_text(part, &body, new).is_ok()
            && let Some(p) = self.doc.part_mut(part)
        {
            p.pos = anchor + (pos - anchor) * (new / height);
        }
    }
}
