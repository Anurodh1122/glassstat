# Handles and private memory of an own strip every 10 s for 70 s, things
# moving behind it (or still), to show nothing grows per frame.
param([string]$Renderer = 'd3d11', [int]$X = -770, [int]$Y = -2080, [string]$Scene = 'stripes', [string]$Shape = 'column')
$D = Split-Path (Split-Path $MyInvocation.MyCommand.Path)
$ini = "$D\l.ini"
Set-Content $ini "x=$X`ny=$Y`nshape=$Shape`nrenderer=$Renderer`ndevices=CPU,GPU,RAM,DISK,NET,Up time"
$env:GLASSSTAT_SETTINGS = $ini; Remove-Item Env:GLASSSTAT_TIMING, Env:GLASSSTAT_DUMP -ea 0
$p = Start-Process "$D\target\release\glassstat.exe" -PassThru
Start-Sleep 3
$bg = Start-Process python -WindowStyle Hidden -ArgumentList '-I', "`"$D\tests\bg.py`"", ($X - 60), ($Y - 60), 1300, 1300, '90', $Scene -PassThru
Start-Sleep 5
$line = foreach ($i in 0..7) {
  $p.Refresh()
  '{0}s {1}h {2:n0}MB' -f ($i * 10), $p.HandleCount, ($p.PrivateMemorySize64 / 1MB)
  if ($i -lt 7) { Start-Sleep 10 }
}
"$Renderer $Scene : $($line -join ', ')"
Stop-Process -Id $p.Id -Force; Stop-Process -Id $bg.Id -Force -ea 0
