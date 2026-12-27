"""使っている部品のライセンス表示 (THIRD-PARTY-NOTICES.txt) を作る。

    python scripts/make-notices.py

依存を足したり版を上げたりしたら実行する。使えないライセンスが混ざったら止まる。
"""
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"
# どれか 1 つを選べばよいもの。上にあるほど優先する
OK = [
    "MIT", "MIT-0", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib",
    "BSL-1.0", "0BSD", "Unlicense", "CC0-1.0", "Unicode-3.0", "LicenseRef-Slint-Royalty-free-2.0", "MPL-2.0", "OFL-1.1", "NCSA", "bzip2-1.0.6",
]


def run(*args: str) -> str:
    return subprocess.run(args, cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8").stdout


def choose(expr: str) -> list[str]:
    """ライセンスの式から、守るべきライセンスの組を選ぶ。"""
    def split(e: str, word: str) -> list[str]:
        out, depth, cur = [], 0, []
        for t in re.findall(r"\(|\)|[^\s()]+", e):
            depth += (t == "(") - (t == ")")
            if t == word and depth == 0:
                out.append(" ".join(cur))
                cur = []
            else:
                cur.append(t)
        return out + [" ".join(cur)]

    e = expr.replace("/", " OR ").strip()
    while e.startswith("(") and e.endswith(")") and len(split(e[1:-1], ")")) >= 1 and balanced(e[1:-1]):
        e = e[1:-1].strip()
    ands = split(e, "AND")
    if len(ands) > 1 and len(split(e, "OR")) == 1:
        return sorted({x for a in ands for x in choose(a)})
    ors = split(e, "OR")
    if len(ors) > 1:
        found = [r for r in (choose(o) for o in ors) if r]
        return min(found, key=lambda r: max(OK.index(x) for x in r)) if found else []
    return [e] if e in OK else []


def balanced(s: str) -> bool:
    d = 0
    for c in s:
        d += (c == "(") - (c == ")")
        if d < 0:
            return False
    return d == 0


def main() -> None:
    meta = json.loads(run("cargo", "metadata", "--format-version", "1", "--filter-platform", TARGET))
    pkgs = {f"{p['name']} v{p['version']}": p for p in meta["packages"]}
    tree = run("cargo", "tree", "-p", "katagami-dxf", "-e", "normal", "--target", TARGET, "--prefix", "none", "-f", "{p}")
    names = sorted({" ".join(line.split()[:2]) for line in tree.splitlines() if line.strip()}, key=str.lower)
    rows, texts, bad = [], {}, []
    for n in names:
        p = pkgs[n]
        if p["source"] is None:
            continue
        expr = p["license"] or ""
        picked = choose(expr)
        if not picked:
            bad.append(f"{n}: {expr or '(記載なし)'}")
            continue
        rows.append(f"{n}  —  {' AND '.join(picked)}" + (f"  {p['repository']}" if p["repository"] else ""))
        folder = pathlib.Path(p["manifest_path"]).parent
        files = [f for f in sorted(folder.rglob("*")) if f.is_file() and len(f.relative_to(folder).parts) <= 3
                 and re.match(r"(?i)(licen[cs]e|copying|notice|copyright)", f.name) and f.suffix.lower() not in {".rs", ".py", ".html"}]
        for f in files:
            # 選ばなかったライセンスの全文は載せない
            key = (f.name + " " + f.parent.name).lower()
            if "gpl" in key or ("apache" in key and "Apache-2.0" not in " ".join(picked) and any("mit" in g.name.lower() for g in files)):
                continue
            t = f.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
            if t:
                texts.setdefault(re.sub(r"\s+", " ", t), (t, []))[1].append(n)
    if bad:
        sys.exit("使ってよいか確かめていないライセンスがあります:\n" + "\n".join(bad))
    out = ["このソフトは、次の部品を使っています。それぞれの作者に感謝します。", "", *rows, ""]
    for t, users in sorted(texts.values(), key=lambda x: -len(x[1])):
        out += ["=" * 72, "対象: " + ", ".join(dict.fromkeys(users)), "=" * 72, "", t, ""]
    (ROOT / "THIRD-PARTY-NOTICES.txt").write_text("\n".join(out), encoding="utf-8", newline="\n")
    print(f"部品 {len(rows)} 個、ライセンス文 {len(texts)} 種類")
    kinds = {}
    for r in rows:
        k = r.split("—")[1].split("  ")[1].strip()
        kinds[k] = kinds.get(k, 0) + 1
    print(kinds)


main()
