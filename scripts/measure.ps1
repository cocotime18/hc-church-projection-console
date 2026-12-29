# P10-2 性能测量：各 hc-* 进程工作集、API 健康延迟、可选冷启动计时
# 用法：pwsh -NoProfile -File scripts\measure.ps1 [-ColdStart] [-NoProjection]
#   -NoProjection：冷启动时以 HC_DISPLAY_START_HIDDEN=1 启动，测“常驻不开投影（静默）”内存；默认开投影窗。
param([switch]$ColdStart, [switch]$NoProjection)
$ErrorActionPreference = 'Continue'
$root = Split-Path $PSScriptRoot -Parent
$out = [ordered]@{ time = (Get-Date).ToString('yyyy-MM-dd HH:mm:ss'); processes = @(); total_mb = 0.0 }
Get-Process | Where-Object { $_.ProcessName -like 'hc-*' -or $_.ProcessName -eq 'HC投影控制台' } | Sort-Object ProcessName | ForEach-Object {
    $mb = [math]::Round($_.WorkingSet64 / 1MB, 1)
    $out.processes += [pscustomobject]@{ name = $_.ProcessName; pid = $_.Id; working_set_mb = $mb }
    $out.total_mb += $mb
}
$out.total_mb = [math]::Round($out.total_mb, 1)
$h = Join-Path $root 'data\api.json'
if (Test-Path $h) {
    try {
        $api = Get-Content $h -Raw -Encoding UTF8 | ConvertFrom-Json
        $port = if ($api.port) { $api.port } else { 7780 }
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $r = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/ping" -TimeoutSec 3 -ErrorAction Stop
        $sw.Stop()
        $out.api_port = $port; $out.api_ping_ms = $sw.ElapsedMilliseconds; $out.api_ok = [bool]$r.ok
    } catch { $out.api_ping_ms = -1; $out.api_ok = $false }
}
if ($ColdStart) {
    # 冷启动：停现有栈→起 supervisor→轮询心跳/API，记到首个健康响应毫秒数
    Get-Process | Where-Object { $_.ProcessName -like 'hc-*' -or $_.ProcessName -eq 'HC投影控制台' } | ForEach-Object { try { Stop-Process -Id $_.Id -Force -ErrorAction Stop } catch {} }
    Start-Sleep -Milliseconds 300
    $sup = Join-Path $root 'target\release\hc-supervisor.exe'
    if (-not (Test-Path $sup)) { $sup = Join-Path $root 'HC投影控制台.exe' }
    $env:HC_DISPLAY_START_HIDDEN = if ($NoProjection) { '1' } else { $null }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Start-Process -FilePath $sup -ArgumentList '--root', $root -WorkingDirectory $root -WindowStyle Hidden
    $ok = $false
    $port = 7780
    if (Test-Path $h) { try { $port = (Get-Content $h -Raw -Encoding UTF8 | ConvertFrom-Json).port } catch {} }
    while ($sw.ElapsedMilliseconds -lt 8000) {
        try {
            $r = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/ping" -TimeoutSec 1 -ErrorAction Stop
            if ($r.ok) { $ok = $true; break }
        } catch { Start-Sleep -Milliseconds 60 }
    }
    $sw.Stop()
    $out.cold_start_ms = if ($ok) { $sw.ElapsedMilliseconds } else { -1 }
}
$out | ConvertTo-Json -Depth 5