# P0-4：代码行统计（不含 #[cfg(test)] 之后内容、不含空行/注释的粗略估算）
# 用法：scripts\loc.ps1            打印各包行数 + 相对 scripts\loc-baseline.json 的净增
#      scripts\loc.ps1 -Snapshot  把当前值写入基线（新会话开工时拍一次）
param([switch]$Snapshot)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$baselinePath = Join-Path $PSScriptRoot 'loc-baseline.json'

function Count-Crate([string]$dir) {
    $n = 0
    foreach ($f in (Get-ChildItem -LiteralPath $dir -Recurse -File -Filter '*.rs' -ErrorAction SilentlyContinue)) {
        $cut = $false
        foreach ($ln in [IO.File]::ReadAllLines($f.FullName)) {
            if ($ln -match '^\s*#\[cfg\(test\)\]') { break }
            $t = $ln.Trim()
            if ($t -eq '' -or $t.StartsWith('//')) { continue }
            $n++
        }
    }
    return $n
}

$cur = @{}
foreach ($group in @('crates','apps')) {
    Get-ChildItem -LiteralPath (Join-Path $root $group) -Directory | Sort-Object Name | ForEach-Object {
        $cur["$group/$($_.Name)"] = Count-Crate $_.FullName
    }
}
$total = ($cur.Values | Measure-Object -Sum).Sum

if ($Snapshot -or -not (Test-Path $baselinePath)) {
    ($cur | ConvertTo-Json) | Set-Content -LiteralPath $baselinePath -Encoding utf8
    Write-Host "[loc] 基线已写入 $baselinePath"
    if ($Snapshot) { $cur.GetEnumerator() | Sort-Object Name | ForEach-Object { '{0,6}  {1}' -f $_.Value, $_.Key }; Write-Host "[loc] 合计 $total 行"; exit 0 }
}
$base = Get-Content -LiteralPath $baselinePath -Raw | ConvertFrom-Json -AsHashtable
foreach ($k in ($cur.Keys | Sort-Object)) {
    $b = if ($base.ContainsKey($k)) { [int]$base[$k] } else { 0 }
    $d = $cur[$k] - $b
    $ds = if ($d -gt 0) { "+$d" } else { "$d" }
    '{0,6}  ({1})  {2}' -f $cur[$k], $ds, $k
}
$bt = ($base.Values | Measure-Object -Sum).Sum
$dt = $total - $bt
$dts = if ($dt -gt 0) { "+$dt" } else { "$dt" }
Write-Host ("[loc] 合计 {0} 行（相对基线 {1}）" -f $total, $dts)