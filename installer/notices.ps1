# Writes installer/out/THIRD_PARTY_NOTICES.txt: the PawnIO module's note, then the licence
# files of every Rust library built into the exe.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$out = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force $out | Out-Null

$json = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
$meta = $json | ConvertFrom-Json

# Only what ends up in the exe: normal dependencies, followed from our own crates.
$nodes = @{}; foreach ($n in $meta.resolve.nodes) { $nodes[$n.id] = $n }
$used = [System.Collections.Generic.HashSet[string]]::new()
$todo = [System.Collections.Generic.Stack[string]]::new()
foreach ($id in $meta.workspace_members) { $todo.Push($id) }
while ($todo.Count) {
    $id = $todo.Pop()
    if (-not $used.Add($id)) { continue }
    foreach ($d in $nodes[$id].deps) {
        if ($d.dep_kinds | Where-Object { $null -eq $_.kind }) { $todo.Push($d.pkg) }
    }
}

$text = [System.Text.StringBuilder]::new()
function Add-Part($title, $path) {
    [void]$text.AppendLine(('=' * 78)).AppendLine($title).AppendLine(('=' * 78))
    [void]$text.AppendLine((Get-Content -Raw -LiteralPath $path)).AppendLine()
}

Add-Part 'vendor/pawnio (LGPL-2.1-or-later): AMDFamily17.bin' (Join-Path $root 'vendor/pawnio/SOURCE.txt')
Add-Part 'vendor/pawnio/COPYING' (Join-Path $root 'vendor/pawnio/COPYING')

$without = @()
foreach ($p in $meta.packages | Where-Object { $used.Contains($_.id) -and $_.source } | Sort-Object name, version) {
    $dir = Split-Path $p.manifest_path
    $files = @(Get-ChildItem $dir -File | Where-Object Name -Match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)')
    if (-not $files) { $without += "$($p.name) $($p.version): $($p.license) $($p.repository)"; continue }
    foreach ($f in $files) { Add-Part "$($p.name) $($p.version) ($($p.license)): $($f.Name)" $f.FullName }
}
if ($without) {
    [void]$text.AppendLine(('=' * 78)).AppendLine('Libraries that ship no licence file').AppendLine(('=' * 78))
    $without | ForEach-Object { [void]$text.AppendLine($_) }
}

$to = Join-Path $out 'THIRD_PARTY_NOTICES.txt'
Set-Content -LiteralPath $to -Value $text.ToString() -Encoding utf8
"$to ($($without.Count) libraries without a licence file)"
