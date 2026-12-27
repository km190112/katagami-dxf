# check-real-input.ps1 が使う、ファイルを 1 つドラッグできるだけの窓。
param([string]$File, [string]$Log)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDPIAware();' -Name Dpi -Namespace P
[void][P.Dpi]::SetProcessDPIAware()
$f = New-Object Windows.Forms.Form -Property @{ FormBorderStyle = 'None'; StartPosition = 'Manual'; TopMost = $true; ShowInTaskbar = $false; BackColor = 'Orange' }
$f.Location = New-Object Drawing.Point 20, 200; $f.Size = New-Object Drawing.Size 200, 120
$f.Add_Shown({ "窓を表示 ($([Threading.Thread]::CurrentThread.GetApartmentState()))" | Add-Content -LiteralPath $Log })
$f.Add_MouseDown({
  $d = New-Object Windows.Forms.DataObject; $c = New-Object Collections.Specialized.StringCollection; [void]$c.Add($File); $d.SetFileDropList($c)
  "結果 $($f.DoDragDrop($d, 'Copy'))" | Add-Content -LiteralPath $Log
})
$t = New-Object Windows.Forms.Timer -Property @{ Interval = 15000 }; $t.Add_Tick({ $f.Close() }); $t.Start()
[void]$f.ShowDialog()
