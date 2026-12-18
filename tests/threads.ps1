# CPU per thread of an own strip over moving stripes (4K Column by default).
param([string]$Renderer = 'd3d11', [int]$X = -770, [int]$Y = -2080, [string]$Shape = 'column', [string]$Timing = '1', [string]$Graphics = 'auto')
$D = Split-Path (Split-Path $MyInvocation.MyCommand.Path)
$ini = "$D\t.ini"
Set-Content $ini "x=$X`ny=$Y`nshape=$Shape`ngraphics=$Graphics`nrenderer=$Renderer`ndevices=CPU,GPU,RAM,DISK,NET,Up time"
$env:GLASSSTAT_SETTINGS = $ini; if ($Timing -eq '1') { $env:GLASSSTAT_TIMING = '1' } else { Remove-Item Env:GLASSSTAT_TIMING -ea 0 }
Remove-Item Env:GLASSSTAT_DUMP -ea 0
$p = Start-Process "$D\target\release\glassstat.exe" -PassThru
Start-Sleep 3
$bg = Start-Process python -WindowStyle Hidden -ArgumentList '-I', "`"$D\tests\bg.py`"", ($X - 60), ($Y - 60), 1300, 1300, '20', 'stripes' -PassThru
Start-Sleep 3
$p.Refresh(); $a = @{}; foreach ($t in $p.Threads) { $a[$t.Id] = $t.TotalProcessorTime }
$t0 = $p.TotalProcessorTime; $sw = [Diagnostics.Stopwatch]::StartNew()
Start-Sleep 6
$p.Refresh(); $s = $sw.Elapsed.TotalSeconds
"total {0:n1}%" -f (($p.TotalProcessorTime - $t0).TotalSeconds / $s * 100)
$p.Threads | ForEach-Object { $d = $_.TotalProcessorTime - $a[$_.Id]; [pscustomobject]@{ id = $_.Id; pct = [math]::Round($d.TotalSeconds / $s * 100, 1) } } | Sort-Object pct -Descending | Select-Object -First 6 | Format-Table -AutoSize | Out-String
Stop-Process -Id $p.Id -Force; Stop-Process -Id $bg.Id -Force -ea 0
