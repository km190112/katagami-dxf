# アプリを実際のマウス・キー・クリップボードで確かめる。
#   pwsh -File scripts/check-real-input.ps1 -Exe target/release/katagami-dxf.exe -OutDir <保存先>
# 実行中の約 25 秒はマウスとキーボードに触らないこと。
# クリップボードは空か文字だけのときに使い、終わったら元に戻す。画像などが入っていれば貼り付けの確認を飛ばす。
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$OutDir)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public class W {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int d, IntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint f, IntPtr e);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int ht, bool r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool GetLastInputInfo(ref LII i);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int ht, uint f);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out int p);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint f);
  delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each f, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
  public static string Title(IntPtr h) { var s = new System.Text.StringBuilder(200); GetWindowText(h, s, 200); return s.ToString(); }
  public static IntPtr Find(int pid, string part) {
    IntPtr hit = IntPtr.Zero;
    EnumWindows((h, l) => { int p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h) && Title(h).Contains(part)) hit = h; return true; }, IntPtr.Zero);
    return hit;
  }
  public struct LII { public uint cbSize, dwTime; }
  public struct RECT { public int L, T, R, B; } public struct POINT { public int X, Y; }
}
"@
[void][W]::SetProcessDPIAware()
# 使う人が操作しているときは、マウスを奪わずに終わる
$li = New-Object W+LII; $li.cbSize = 8; [void][W]::GetLastInputInfo([ref]$li)
$idle = ([uint32][Environment]::TickCount64 % 4294967296 - $li.dwTime) / 1000
if ($idle -lt 20) { Write-Output "中止: $([math]::Round($idle)) 秒前に操作があります。手を離してからもう一度実行してください"; exit 2 }
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$old = New-Object W+POINT; [void][W]::GetCursorPos([ref]$old)

function Save-Window([IntPtr]$h, [string]$name) {
  # 対象の窓が前にあるときだけ、窓の範囲だけを撮る
  if ([W]::GetForegroundWindow() -ne $h) { throw "アプリの窓が前にないので撮影しません ($name)" }
  $r = New-Object W+RECT; [void][W]::GetWindowRect($h, [ref]$r)
  $b = New-Object Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
  $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($r.L, $r.T, 0, 0, $b.Size)
  $b.Save((Join-Path $OutDir $name)); $g.Dispose(); $b.Dispose()
}
function Send-Key([byte]$vk) { [W]::keybd_event($vk, 0, 0, 0); Start-Sleep -Milliseconds 30; [W]::keybd_event($vk, 0, 2, 0); Start-Sleep -Milliseconds 70 }
function Invoke-Click([int]$x, [int]$y) {
  $pt = New-Object W+POINT; $pt.X = $x; $pt.Y = $y
  if ([W]::GetAncestor([W]::WindowFromPoint($pt), 2) -ne $h) { throw "($x, $y) にアプリの窓がないのでクリックしません" }
  [void][W]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 100
  [W]::mouse_event(2, 0, 0, 0, 0); Start-Sleep -Milliseconds 50; [W]::mouse_event(4, 0, 0, 0, 0); Start-Sleep -Milliseconds 150
}

# 確認用の画像 (日本語のファイル名)
$png = Join-Path $OutDir 'ドロップ 確認用.png'
$bmp = New-Object Drawing.Bitmap 1600, 1200
$g = [Drawing.Graphics]::FromImage($bmp); $g.Clear([Drawing.Color]::MistyRose); $g.FillEllipse([Drawing.Brushes]::DarkGreen, 300, 200, 1000, 800); $g.Dispose()
$bmp.Save($png)

# 使う人の設定と自動保存に触れないように、保存先を分ける
$env:LOCALAPPDATA = Join-Path $OutDir 'appdata'; New-Item -ItemType Directory -Force $env:LOCALAPPDATA | Out-Null
$p = Start-Process $Exe -PassThru
$src = $null
try {
  $limit = (Get-Date).AddSeconds(10)
  while (($h = [W]::Find($p.Id, '型紙DXF')) -eq 0) { if ((Get-Date) -gt $limit) { throw '窓が開きません' }; Start-Sleep -Milliseconds 100 }
  [void][W]::SetWindowPos($h, [IntPtr](-1), 260, 40, 1500, 900, 0x40); Start-Sleep -Milliseconds 800   # 最前面
  # 窓の題名の帯を押して前に出す
  Invoke-Click 800 52
  Save-Window $h '3_実際の窓.png'

  # 1) ファイルのドラッグ&ドロップ。エクスプローラーと同じ形式 (ファイルの一覧) を渡す小さな窓を使う
  $log = Join-Path $OutDir 'drag.log'; Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
  $src = Start-Process pwsh -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-STA', '-File', "`"$PSScriptRoot/drag-source.ps1`"", '-File', "`"$png`"", '-Log', "`"$log`""
  $limit = (Get-Date).AddSeconds(10)
  while (-not (Test-Path -LiteralPath $log)) { if ((Get-Date) -gt $limit) { throw 'ドラッグ元の窓が開きません' }; Start-Sleep -Milliseconds 100 }
  Start-Sleep -Milliseconds 400
  $pt = New-Object W+POINT; $pt.X = 100; $pt.Y = 250; $own = 0
  [void][W]::GetWindowThreadProcessId([W]::WindowFromPoint($pt), [ref]$own)
  if ($own -ne $src.Id) { throw 'ドラッグ元の窓が前にないので押しません' }
  [void][W]::SetCursorPos(100, 250); Start-Sleep -Milliseconds 200
  [W]::mouse_event(2, 0, 0, 0, 0); Start-Sleep -Milliseconds 200
  foreach ($i in 1..30) { [void][W]::SetCursorPos(100 + $i * 20, 250 + $i * 8); [W]::mouse_event(1, 1, 0, 0, 0); Start-Sleep -Milliseconds 20 }
  Start-Sleep -Milliseconds 200; [W]::mouse_event(4, 0, 0, 0, 0); Start-Sleep -Milliseconds 900
  Invoke-Click 800 52
  Save-Window $h '4_ドロップの後.png'
  Write-Output "ドラッグの結果: $((Get-Content -LiteralPath $log) -join ' / ')"

  # 「切り抜き・配置」へ移り、部品をつかんで動かし、ホイールで拡大する
  Invoke-Click 513 97
  Save-Window $h '4b_切り抜き配置.png'
  [void][W]::SetCursorPos(720, 660); Start-Sleep -Milliseconds 100
  [W]::mouse_event(2, 0, 0, 0, 0); Start-Sleep -Milliseconds 60
  foreach ($i in 1..20) { [void][W]::SetCursorPos(720 + $i * 10, 660 - $i * 8); [W]::mouse_event(1, 1, 0, 0, 0); Start-Sleep -Milliseconds 15 }
  [W]::mouse_event(4, 0, 0, 0, 0); Start-Sleep -Milliseconds 200
  foreach ($i in 1..3) { [W]::mouse_event(0x800, 0, 0, 120, 0); Start-Sleep -Milliseconds 80 }
  Start-Sleep -Milliseconds 200; Save-Window $h '4c_動かして拡大.png'

  # 2) 日本語入力。名前の欄を選び、IME を入れて katagami と打ち、変換して確定する
  Invoke-Click 1612 290
  [W]::keybd_event(0x11, 0, 0, 0); Send-Key 0x41; [W]::keybd_event(0x11, 0, 2, 0)   # 全部選ぶ
  [W]::keybd_event(0x16, 0, 0, 0); [W]::keybd_event(0x16, 0, 2, 0); Start-Sleep -Milliseconds 300   # IME オン
  foreach ($c in 'KATAGAMI'.ToCharArray()) { Send-Key ([byte][char]$c) }
  Start-Sleep -Milliseconds 400; Save-Window $h '6_入力中.png'
  Send-Key 0x20; Start-Sleep -Milliseconds 500; Save-Window $h '7_変換中.png'
  Send-Key 0x0D; Start-Sleep -Milliseconds 300
  [W]::keybd_event(0x1A, 0, 0, 0); [W]::keybd_event(0x1A, 0, 2, 0); Start-Sleep -Milliseconds 200   # IME オフ
  Save-Window $h '8_確定後.png'

  # 3) 貼り付け
  $data = [Windows.Forms.Clipboard]::GetDataObject()
  $formats = if ($data) { @($data.GetFormats($false)) } else { @() }
  $textOnly = @($formats | Where-Object { $_ -notmatch '^(System\.String|UnicodeText|Text|Locale|OEMText|Chromium internal source .*)$' }).Count -eq 0
  if ($textOnly) {
    $keep = if ([Windows.Forms.Clipboard]::ContainsText()) { [Windows.Forms.Clipboard]::GetText() } else { $null }
    try {
      $cap = New-Object Drawing.Bitmap 900, 500
      $g = [Drawing.Graphics]::FromImage($cap); $g.Clear([Drawing.Color]::LightSkyBlue); $g.FillRectangle([Drawing.Brushes]::Navy, 200, 100, 500, 300); $g.Dispose()
      $o = New-Object Windows.Forms.DataObject; $o.SetImage($cap); $o.SetData('ExcludeClipboardContentFromMonitorProcessing', $true)   # 履歴に残さない
      [Windows.Forms.Clipboard]::SetDataObject($o, $true); Start-Sleep -Milliseconds 200
      Invoke-Click 800 52
      [W]::keybd_event(0x11, 0, 0, 0); Send-Key 0x56; [W]::keybd_event(0x11, 0, 2, 0); Start-Sleep -Milliseconds 700
      Save-Window $h '5_貼り付けの後.png'
      # 貼った物は選ばれているので、そのまま部品としてコピーし、2 回貼る
      Invoke-Click 513 97
      [W]::keybd_event(0x11, 0, 0, 0); Send-Key 0x43; Start-Sleep -Milliseconds 500; Send-Key 0x56; Start-Sleep -Milliseconds 300; Send-Key 0x56; [W]::keybd_event(0x11, 0, 2, 0); Start-Sleep -Milliseconds 500
      Save-Window $h '5b_部品のコピーの後.png'
      $got = [Windows.Forms.Clipboard]::GetImage()
      Write-Output "ほかのソフトへ渡る画像: $(if ($got) { "$($got.Width) x $($got.Height)" } else { 'なし' })"
    } finally {
      if ($null -ne $keep) { [Windows.Forms.Clipboard]::SetText($keep); if ([Windows.Forms.Clipboard]::GetText() -cne $keep) { Write-Output '注意: クリップボードの文字が元と違います' } } else { [Windows.Forms.Clipboard]::Clear() }
    }
    Write-Output '貼り付け: 実施。クリップボードは元に戻した'
  } else { Write-Output "貼り付け: 飛ばした (クリップボードに文字以外がある: $($formats.Count) 形式)" }
  # 4) 保存。ファイル選択の小窓に名前を入れて、保存してから窓を閉じる
  $file = Join-Path $OutDir 'real.katagami'; Remove-Item -LiteralPath $file -ErrorAction SilentlyContinue
  Invoke-Click 800 52
  [W]::keybd_event(0x11, 0, 0, 0); Send-Key 0x53; [W]::keybd_event(0x11, 0, 2, 0); Start-Sleep -Milliseconds 1500
  $top = [W]::GetForegroundWindow(); $own = 0; [void][W]::GetWindowThreadProcessId($top, [ref]$own)
  if ($own -ne $p.Id -or $top -eq $h) { throw '保存の小窓が前にありません' }
  Write-Output "保存の小窓: $([W]::Title($top))"
  [Windows.Forms.SendKeys]::SendWait($file); Start-Sleep -Milliseconds 300; [Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep -Milliseconds 1200
  Save-Window $h '9_保存の後.png'
  Write-Output "保存したファイル: $(if (Test-Path -LiteralPath $file) { "$((Get-Item -LiteralPath $file).Length) バイト" } else { 'できていない' })、題名: $([W]::Title($h))"
  $p.Refresh(); Write-Output "メモリ $([math]::Round($p.WorkingSet64 / 1MB)) MB"
} finally {
  if ($src -and -not $src.HasExited) { $src.Kill() }
  if (-not $p.HasExited) { [void][W]::PostMessage($h, 0x10, 0, 0); if ($p.WaitForExit(3000)) { Write-Output '閉じるボタンで終わった' } else { $p.Kill(); Write-Output '閉じなかったので止めた' } }
  [void][W]::SetCursorPos($old.X, $old.Y)
}
