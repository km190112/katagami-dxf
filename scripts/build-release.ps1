# 配る実行ファイルを dist に作る。
#   pwsh -File scripts/build-release.ps1
# そのまま cargo build すると、エラー用の文字に、作った人のフォルダ名が残る。ここではそれを消す。
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$root = Split-Path $PSScriptRoot
$home_ = [Environment]::GetFolderPath('UserProfile')
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $home_ '.cargo' }
# 後に書いたものが優先される
$env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$home_=home --remap-path-prefix=$cargo=cargo --remap-path-prefix=$root=katagami-dxf"
Push-Location $root
try {
  cargo build --release -p katagami-dxf --target-dir target/dist
  if ($LASTEXITCODE -ne 0) { throw 'ビルドに失敗しました' }
  New-Item -ItemType Directory -Force dist | Out-Null
  foreach ($f in 'target/dist/release/katagami-dxf.exe', 'README.md', 'docs/取扱説明書.html', 'LICENSE', 'THIRD-PARTY-NOTICES.txt') { Copy-Item -LiteralPath $f dist }
  Copy-Item -LiteralPath docs dist -Recurse -Force   # README からのリンク先
  # 取扱説明書は、すぐ見つかる一番上だけに置く。README のリンクも、そちらへ向ける
  Remove-Item -LiteralPath 'dist/docs/取扱説明書.html'
  $readme = Join-Path $root 'dist/README.md'
  $text = [IO.File]::ReadAllText($readme).Replace('(docs/取扱説明書.html)', '(取扱説明書.html)')
  [IO.File]::WriteAllText($readme, $text)
  # 同じ物が 2 つないか、README のリンク先が全部あるかを確かめる
  $manuals = @(Get-ChildItem dist -Recurse -Filter '取扱説明書.html')
  if ($manuals.Count -ne 1) { throw "取扱説明書が $($manuals.Count) 個あります" }
  foreach ($m in [regex]::Matches($text, '\]\((?!https?:)([^)#]+)\)')) {
    if (-not (Test-Path -LiteralPath (Join-Path 'dist' $m.Groups[1].Value))) { throw "README のリンク先がありません: $($m.Groups[1].Value)" }
  }
  # 作った人の名前が残っていないかを確かめる
  $text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes((Join-Path $root 'dist/katagami-dxf.exe')))
  $n = [regex]::Matches($text, [regex]::Escape($env:USERNAME), 'IgnoreCase').Count
  if ($n -gt 0) { throw "実行ファイルに利用者名が $n か所残っています" }
  Get-ChildItem dist | ForEach-Object { "$($_.Name)  $($_.Length) バイト" }
} finally { Pop-Location }
