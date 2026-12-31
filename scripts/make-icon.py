"""アプリのアイコン (crates/app/assets/icon.ico) を、2 つの SVG から作る。

    pip install resvg_py pillow
    python scripts/make-icon.py

SVG を直したときだけ実行する。ico も git に入れるので、ビルドに Python は要らない。
"""
import io
import pathlib
import struct

import resvg_py
from PIL import Image

ASSETS = pathlib.Path(__file__).resolve().parent.parent / "crates/app/assets"
# 小さい物は、線がにじまないように描き直した形を使う
SIZES = {16: "icon-small", 20: "icon-small", 24: "icon-small", 32: "icon", 40: "icon", 48: "icon", 64: "icon", 256: "icon"}


def draw(size: int) -> bytes:
    svg = (ASSETS / f"{SIZES[size]}.svg").read_text(encoding="utf-8")
    png = bytes(resvg_py.svg_to_bytes(svg_string=svg, width=size, height=size))
    im = Image.open(io.BytesIO(png)).convert("RGBA")
    assert im.size == (size, size), im.size
    out = io.BytesIO()
    if size == 256:
        im.save(out, "PNG", optimize=True)
        return out.getvalue()
    # 小さい物は、どの Windows の部品でも読める BMP の形で入れる。下の行から、BGRA の順に並ぶ
    row = (size + 31) // 32 * 4
    head = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, size * size * 4 + row * size, 0, 0, 0, 0)
    return head + im.transpose(Image.Transpose.FLIP_TOP_BOTTOM).tobytes("raw", "BGRA") + bytes(row * size)


def main() -> None:
    images = [(s, draw(s)) for s in SIZES]
    at = 6 + 16 * len(images)
    head = struct.pack("<HHH", 0, 1, len(images))
    for size, data in images:
        head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), at)
        at += len(data)
    # README から見せる分
    (ASSETS.parent.parent.parent / "docs/images/icon.svg").write_bytes((ASSETS / "icon.svg").read_bytes())
    path = ASSETS / "icon.ico"
    path.write_bytes(head + b"".join(d for _, d in images))
    print(f"{path.name}: {len(images)} 枚、{path.stat().st_size:,} バイト")


if __name__ == "__main__":
    main()
