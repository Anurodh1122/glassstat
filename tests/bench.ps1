param([string]$Only = '', [string]$Exe = '', [string[]]$Renderers = @('d3d11', 'wgpu'), [string[]]$Scenes = @('stripes', 'colour'), [int]$Runs = 1)
$S = Split-Path $MyInvocation.MyCommand.Path; $D = Split-Path $S; $BgScript = "$S\bg.py"
$exe = if ($Exe) { $Exe } else { "$D\target\release\glassstat.exe" }; $dumps = "$D\docs\bench-frames"; New-Item -ItemType Directory -Force $dumps | Out-Null
Add-Type @'
using System; using System.Runtime.InteropServices;
public struct R { public int L, T, Rt, B; }
public struct P { public int X, Y; }
public static class U {
 [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(P p);
 [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint f);
 [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
}
'@
$null = [U]::SetProcessDpiAwarenessContext([IntPtr](-4))
function WindowOf($id, $min) {
  $h = [IntPtr]::Zero
  while (($h = [U]::FindWindowEx([IntPtr]::Zero, $h, [NullString]::Value, [NullString]::Value)) -ne [IntPtr]::Zero) {
    $p = 0; $null = [U]::GetWindowThreadProcessId($h, [ref]$p)
    if ($p -eq $id -and [U]::IsWindowVisible($h)) { $r = New-Object R; $null = [U]::GetWindowRect($h, [ref]$r); if ($r.Rt - $r.L -gt $min) { $script:lastHwnd = $h; return $r } }
  }
}
function OwnerAt($x, $y) { $p = New-Object P; $p.X = $x; $p.Y = $y; $h = [U]::GetAncestor([U]::WindowFromPoint($p), 2); $id = 0; $null = [U]::GetWindowThreadProcessId($h, [ref]$id); $id }
function Engines($pidFilter) {
  (Get-Counter "\GPU Engine(pid_$($pidFilter)_*)\Utilization Percentage" -SampleInterval 3 -ea 0).CounterSamples |
    Group-Object { ($_.InstanceName -replace '.*luid_0x\w+_0x(\w+)_phys.*', '$1') + ' ' + ($_.InstanceName -replace '.*engtype_', '') } |
    ForEach-Object { $v = ($_.Group | Measure-Object CookedValue -Sum).Sum; if ($v -ge 0.3) { '{0}={1:n1}%' -f $_.Name, $v } }
}
$dwm = (Get-Process dwm).Id
"baseline dwm: $((Engines $dwm) -join '  ')   nvidia-smi: $(nvidia-smi --query-gpu=utilization.gpu,power.draw --format=csv,noheader)"
$cases = @()
foreach ($scr in @(@('ext300', -770, -2080), @('lap125', 80, 80))) {
  foreach ($shape in 'column', 'strip') {
    foreach ($gpu in 'auto', 'amd') {
      if ($shape -eq 'strip' -and $gpu -eq 'amd') { continue }
      foreach ($rn in $Renderers) { foreach ($k in 1..$Runs) { $cases += ,@($scr[0], $scr[1], $scr[2], $shape, $gpu, $rn, $k) } }
    }
  }
}
foreach ($c in $cases) {
  $name = "$($c[0]) $($c[3]) $($c[4]) $($c[5]) #$($c[6])"
  if ($Only -and $name -notmatch $Only) { continue }
  foreach ($scene in $Scenes) {
    $ini = "$D\b.ini"; $log = "$D\b.log"
    Set-Content $ini "x=$($c[1])`ny=$($c[2])`nshape=$($c[3])`ngraphics=$($c[4])`nrenderer=$($c[5])`ndevices=CPU,GPU,RAM,DISK,NET,Up time"
    Remove-Item $log -ea 0
    $env:GLASSSTAT_SETTINGS = $ini; $env:GLASSSTAT_TIMING = '1'; $env:GLASSSTAT_DUMP = "$dumps\$($c[0])-$($c[3])-$($c[4])-$($c[5])-$scene-$($c[6]).bmp"
    $p = Start-Process $exe -PassThru
    Start-Sleep 4
    if ($p.HasExited) { "== $name $scene : strip exited (another -test instance?)"; continue }
    $r = WindowOf $p.Id 30; $stripHwnd = $script:lastHwnd
    $m = 40
    $bg = Start-Process python -WindowStyle Hidden -RedirectStandardError "$D\target\bg-$scene.err" -ArgumentList '-I', "`"$BgScript`"", ($r.L - $m), ($r.T - $m), ($r.Rt - $r.L + 2*$m), ($r.B - $r.T + 2*$m), '30', $scene -PassThru
    Start-Sleep 3
    $null = [U]::SetWindowPos($stripHwnd, [IntPtr](-1), 0, 0, 0, 0, 0x13); Start-Sleep -Milliseconds 300; $b = WindowOf $bg.Id 30; $bg.Refresh(); if (-not $b) { "   (bg window not found; bg exited=$($bg.HasExited))" }
    $cover = $b -and $b.L -le $r.L - 20 -and $b.T -le $r.T - 20 -and $b.Rt -ge $r.Rt + 20 -and $b.B -ge $r.B + 20
    $out = @((OwnerAt ($r.L - 10) ($r.T - 10)), (OwnerAt ($r.Rt + 10) ($r.B + 10))) | Where-Object { $_ -ne $bg.Id }
    $inside = OwnerAt (($r.L + $r.Rt) / 2) (($r.T + $r.B) / 2)
    $p.Refresh(); $t = $p.TotalProcessorTime; $sw = [Diagnostics.Stopwatch]::StartNew()
    $eng = Engines $p.Id; $deng = Engines $dwm
    $smi = nvidia-smi --query-gpu=utilization.gpu,power.draw --format=csv,noheader
    Start-Sleep 6
    $p.Refresh(); $handles = $p.HandleCount; $cpu = ($p.TotalProcessorTime - $t).TotalSeconds / $sw.Elapsed.TotalSeconds * 100
    "== $name $scene : cpu $('{0:n1}' -f $cpu)%, private $('{0:n0}' -f ($p.PrivateMemorySize64/1MB)) MB, handles $handles, strip $($r.L),$($r.T) $($r.Rt-$r.L)x$($r.B-$r.T), bg covers=$cover others-at-corners=[$($out -join ',')] centre-owner-is-strip=$($inside -eq $p.Id)"
    "   strip gpu : $($eng -join '  ')"
    "   dwm gpu   : $($deng -join '  ')"
    "   nvidia-smi: $smi"
    Stop-Process -Id $p.Id -Force; Stop-Process -Id $bg.Id -Force -ea 0
    Start-Sleep 1
    Get-Content $log | Where-Object { $_ -match 'stage |start ' } | ForEach-Object { $_ -replace '^\S+ \d+ ', '' } |
      Group-Object { $_ -replace ':.*', '' } | ForEach-Object { '   ' + $_.Group[-1] }
  }
}






