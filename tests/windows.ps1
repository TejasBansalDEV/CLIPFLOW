# Installs the real installer, starts the app, checks that data survives an upgrade, and measures memory.
$ErrorActionPreference = "Stop"
$report = New-Item -ItemType Directory -Force windows-report
$log = @()
function Say($m) { Write-Host $m; $script:log += $m; $script:log | Set-Content "$report/report.txt" }
function Tree($id) { $all = Get-CimInstance Win32_Process; $ids = @($id); do { $n = $ids.Count; $ids += ($all | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId }).ProcessId; $ids = $ids | Where-Object { $_ } | Select-Object -Unique } while ($ids.Count -ne $n); $ids }
# Private memory is what the app itself needs; shared pages would be counted several times.
function Mem($id) { $s = 0; $script:parts = @(); foreach ($i in (Tree $id)) { $c = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$i" -ErrorAction SilentlyContinue; if ($c) { $s += [int64]$c.WorkingSetPrivate; $script:parts += "$($c.Name -replace '#.*') $([math]::Round($c.WorkingSetPrivate / 1MB))" } }; [math]::Round($s / 1MB) }
function Shot($name) { Add-Type -AssemblyName System.Windows.Forms, System.Drawing; $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen(0, 0, 0, 0, $i.Size); $i.Save("$report/$name.png") }

# Waits until the welcome text is really visible: bright pixels in the left half, below the header.
function WaitText($from, $name) {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  while (((Get-Date) - $from).TotalSeconds -lt 90) {
    $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen(0, 0, 0, 0, $i.Size); $g.Dispose()
    $n = 0; for ($x = 60; $x -lt 480; $x += 3) { for ($y = 130; $y -lt 420; $y += 3) { $c = $i.GetPixel($x, $y); if ($c.R -gt 225 -and $c.G -gt 220 -and $c.B -gt 205) { $n++ } } }
    $i.Dispose()
    if ($n -gt 150 -and $n -lt 6000) { $t = [math]::Round(((Get-Date) - $from).TotalSeconds, 1); Start-Sleep 1; Shot $name; return $t }
    Start-Sleep -Milliseconds 300
  }
  Shot $name; throw "The welcome text never appeared ($name)"
}

$setup = (Get-ChildItem target/release/bundle/nsis/*-setup.exe | Select-Object -First 1).FullName
Say "Installer: $([math]::Round((Get-Item $setup).Length / 1MB)) MB"
Start-Process $setup -ArgumentList "/S" -Wait
$exe = Get-ChildItem "$env:LOCALAPPDATA/Clipflow" -Filter clipflow.exe -Recurse | Select-Object -First 1
if (!$exe) { throw "Clipflow was not installed" }
foreach ($f in "ffmpeg.exe", "ffprobe.exe") { if (!(Test-Path "$($exe.DirectoryName)/bin/$f")) { throw "$f is missing from the installation" } }
Say "Installed to $($exe.DirectoryName)"

Add-Type -AssemblyName System.Drawing
$icon = [System.Drawing.Icon]::ExtractAssociatedIcon($exe.FullName).ToBitmap(); $icon.Save("$report/icon.png")
$yellow = 0; foreach ($x in 0..($icon.Width - 1)) { foreach ($y in 0..($icon.Height - 1)) { $c = $icon.GetPixel($x, $y); if ($c.R -gt 200 -and $c.G -gt 160 -and $c.B -lt 90) { $yellow++ } } }
if ($yellow -lt 10) { throw "The program file does not carry the Clipflow icon" }

$t0 = Get-Date; $p = Start-Process $exe.FullName -PassThru
Say "First start, until the text is visible: $(WaitText $t0 'first-start') s"
Start-Sleep 5
if ($p.HasExited) { throw "Clipflow closed right after starting" }
$p.Refresh(); if ($p.MainWindowTitle -ne "Clipflow") { throw "The window did not open: '$($p.MainWindowTitle)'" }
$data = "$env:APPDATA/app.clipflow.desktop"
if (!(Test-Path "$data/clipflow.db")) { throw "No data was created" }
Say "Memory with the window open: $(Mem $p.Id) MB ($($parts -join ', '))"
if (!($parts -match "webview")) { throw "The window's own processes were not counted" }

# A second start must bring up the same app, not a second engine.
Start-Process $exe.FullName; Start-Sleep 3
if ((Get-Process clipflow).Count -ne 1) { throw "A second copy is running" }
[void]$p.CloseMainWindow(); Start-Sleep 6
if ($p.HasExited) { throw "Closing the window ended the app instead of keeping it in the tray" }
Say "Memory in the tray: $(Mem $p.Id) MB"
Stop-Process -Id $p.Id -Force; Start-Sleep 2

# Upgrade in place: the data must stay.
"kept" | Set-Content "$data/marker.txt"; $before = (Get-Item "$data/clipflow.db").Length
Start-Process $setup -ArgumentList "/S" -Wait
if (!(Test-Path "$data/marker.txt") -or (Get-Item "$data/clipflow.db").Length -lt $before) { throw "Data was lost in the upgrade" }
$p = Start-Process $exe.FullName -ArgumentList "--hidden" -PassThru; Start-Sleep 8
if ($p.HasExited) { throw "Clipflow does not start after the upgrade" }
Stop-Process -Id $p.Id -Force; Start-Sleep 2
$t0 = Get-Date; $p = Start-Process $exe.FullName -PassThru
Say "Second start, until the text is visible: $(WaitText $t0 'second-start') s"
Stop-Process -Id $p.Id -Force
Say "Upgrade kept the data"
Say "All Windows checks passed"
