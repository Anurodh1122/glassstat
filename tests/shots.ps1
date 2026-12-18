# Renders one frame with each renderer over the same still background, for
# every shape on both screens, into docs\compare\raw. Starts only its own
# processes and stops only those.
param([string]$Only = '')
$D = Split-Path (Split-Path $MyInvocation.MyCommand.Path)
$exe = "$D\target\release\glassstat.exe"
$out = "$D\docs\compare\raw"; New-Item -ItemType Directory -Force $out | Out-Null
$png = "$D\tests\colour-test.png"
$screens = @(@('ext300', -770, -2080, -850, -2160, 4096, 2160), @('lap125', 80, 80, 0, 0, 1920, 1080))
foreach ($s in $screens) {
  # cover the screen around the strip, still, for all runs on it
  $bg = Start-Process pythonw -ArgumentList '-I', "`"$D\tests\bg_image.py`"", $s[3], $s[4], $s[5], ($s[6] - 60), '600', "`"$png`"" -PassThru
  Start-Sleep 3
  foreach ($shape in 'column', 'panel', 'strip') {
    foreach ($frost in 'false', 'true') {
      foreach ($r in 'wgpu', 'd3d11') {
        $name = "$($s[0])-$shape-$(if ($frost -eq 'true') { 'frosted' } else { 'glass' })-$r"
        if ($Only -and $name -notmatch $Only) { continue }
        $ini = "$D\shot.ini"
        Set-Content $ini "x=$($s[1])`ny=$($s[2])`nshape=$shape`nfrosted=$frost`nrenderer=$r`ndevices=CPU,RAM,GPU,DISK,NET,Up time"
        $env:GLASSSTAT_SETTINGS = $ini; $env:GLASSSTAT_SHOT_FIXED = '1'
        Remove-Item "$out\$name.bmp" -ea 0
        $p = Start-Process $exe -ArgumentList '--shot', "`"$out\$name.bmp`"" -PassThru
        if (-not $p.WaitForExit(30000)) { Stop-Process -Id $p.Id -Force; "$name : timed out" }
        $line = (Get-Content "$D\shot.log" -ea 0 | Select-String 'renderer ' | Select-Object -Last 1).Line
        "$name : $(Test-Path "$out\$name.bmp") $line"
      }
    }
  }
  Stop-Process -Id $bg.Id -Force -ea 0
}
