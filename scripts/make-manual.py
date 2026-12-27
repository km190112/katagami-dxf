"""取扱説明書 (docs/取扱説明書.html) を、原稿と画面の撮影から 1 つのファイルに組み立てる。

使い方:
    SLINT_SCALE_FACTOR=2 を環境変数に入れてから (文字がくっきりする)
    cargo run --release -p katagami-dxf -- --shots target/shots
    python scripts/make-manual.py [撮影のフォルダ]

原稿は scripts/manual/原稿.html。画像は {{図 名前|説明|切り出し}} と書く。切り出しは「左,上,右,下」の画素で、省ける。
要る部品: Pillow (pip install pillow)
"""

import base64
import html
import io
import re
import sys
import tomllib
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent


def main() -> None:
    shots = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target" / "shots"
    text = (ROOT / "scripts" / "manual" / "原稿.html").read_text(encoding="utf-8")
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    count = 0

    def figure(m: re.Match) -> str:
        nonlocal count
        count += 1
        name, note, crop, marks = (m[1].split("|") + ["", "", ""])[:4]
        image = Image.open(shots / f"{name}.png").convert("RGB")
        # 位置は、幅 1320 の画面での画素で書く。細かく撮った画像では、その倍率を掛ける
        k = image.width / 1320
        if crop:
            image = image.crop(tuple(round(int(v) * k) for v in crop.split(",")))
        w, h = round(image.width / k), round(image.height / k)
        out = io.BytesIO()
        image.save(out, "WEBP", quality=88, method=6)
        data = base64.b64encode(out.getvalue()).decode("ascii")
        spots = ""
        # 番号の印: 「横:縦」の画素を空白で並べる
        for i, at in enumerate(marks.split(), 1):
            x, y = (int(v) for v in at.split(":"))
            spots += f'<b class="spot" style="left:{x / w:.2%};top:{y / h:.2%}">{i}</b>'
        # 切り出した図は、画面で見る大きさより大きくしない
        size = f' style="max-width:{w}px"' if crop else ""
        return (
            f'<figure{size}><div class="shot"><img width="{w}" height="{h}" loading="lazy" '
            f'alt="{html.escape(note)}" src="data:image/webp;base64,{data}">{spots}</div>'
            f"<figcaption>図 {count}　{html.escape(note)}</figcaption></figure>"
        )

    page = re.sub(r"\{\{図 (.+?)\}\}", figure, text).replace("{{版}}", version)
    if "{{" in page:
        raise SystemExit("置き換えていない所が残っています: " + page[page.index("{{") :][:40])
    ids = set(re.findall(r'id="([^"]+)"', page))
    lost = [a for a in re.findall(r'href="#([^"]+)"', page) if a not in ids]
    if lost:
        raise SystemExit(f"行き先のないリンクがあります: {lost}")
    out = ROOT / "docs" / "取扱説明書.html"
    out.write_text(page, encoding="utf-8", newline="\n")
    print(f"{out.name}: 図 {count} 枚、{out.stat().st_size / 1e6:.1f} MB、版 {version}")


main()
