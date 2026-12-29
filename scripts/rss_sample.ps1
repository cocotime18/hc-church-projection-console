# V2 压测配套：RSS 采样器（不驱 UI，只在压测循环期间按间隔记录各进程工作集到 CSV）。
# 用法：pwsh -NoProfile -File scripts\rss_sample.ps1 -Out logs\rss-ui-stress.csv -Seconds 300 -IntervalMs 1000
# 进程分组：console-ui=hc-console-ui-svc；webview2=msedgewebview2（含其父子）；core=hc-core-svc；其余 hc-* 单列。
param(
  [string]$Out = 'logs\rss_sample.csv',
  [int]$Seconds = 300,
  [int]$IntervalMs = 1000
)
$ErrorActionPreference = 'Continue'
$root = Split-Path $PSScriptRoot -Parent
$outPath = if ([System.IO.Path]::IsPathRooted($Out)) { $Out } else { Join-Path $root $Out }
$dir = Split-Path $outPath
if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }

function Get-GroupMem([string]$group) {
  $sum = 0.0
  switch ($group) {
    'console-ui' {
      $ps = Get-Process hc-console-ui-svc -ErrorAction SilentlyContinue
      foreach ($p in $ps) { $sum += $p.WorkingSet64 }
    }
    'webview2' {
      $ps = Get-Process msedgewebview2 -ErrorAction SilentlyContinue
      foreach ($p in $ps) { $sum += $p.WorkingSet64 }
    }
    'core' {
      $ps = Get-Process hc-core-svc -ErrorAction SilentlyContinue
      foreach ($p in $ps) { $sum += $p.WorkingSet64 }
    }
    'media' {
      $ps = Get-Process hc-media-svc -ErrorAction SilentlyContinue
      foreach ($p in $ps) { $sum += $p.WorkingSet64 }
    }
    'display' {
      $ps = Get-Process hc-display-svc -ErrorAction SilentlyContinue
      foreach ($p in $ps) { $sum += $p.WorkingSet64 }
    }
    'service' {
      $ps = Get-Process hc-service-svc -ErrorAction SilentlyContinue
      foreach ($p in $ps) { $sum += $p.WorkingSet64 }
    }
  }
  return [math]::Round($sum / 1MB, 2)
}

$groups = @('console-ui', 'webview2', 'core', 'media', 'display', 'service')
$rows = New-Object System.Collections.Generic.List[object]
$deadline = (Get-Date).AddSeconds($Seconds)
$i = 0
while ((Get-Date) -lt $deadline) {
  $row = [ordered]@{ t = (Get-Date).ToString('HH:mm:ss.fff'); i = $i }
  foreach ($g in $groups) { $row[$g] = Get-GroupMem $g }
  $rows.Add([pscustomobject]$row)
  $i++
  Start-Sleep -Milliseconds $IntervalMs
}
$rows | Export-Csv -LiteralPath $outPath -NoTypeInformation -Encoding UTF8

# 起止增量摘要
$first = $rows[0]
$last = $rows[$rows.Count - 1]
Write-Output "[rss_sample] samples=$($rows.Count) -> $outPath"
foreach ($g in $groups) {
  $a = [double]$first.$g; $b = [double]$last.$g
  $inc = [math]::Round($b - $a, 2)
  $pct = if ($a -gt 0) { [math]::Round(($b - $a) / $a * 100, 1) } else { 0 }
  Write-Output ("[rss_sample] {0,-10} {1,8} -> {2,8} MB  inc={3,8} MB ({4}%)" -f $g, $a, $b, $inc, $pct)
}
