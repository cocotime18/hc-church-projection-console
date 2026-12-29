# HC投影控制台 v1.1 · PIP 真鼠标复验用「手动无主栈」（不起 supervisor / 主桌面 UI 窗）
# 用法：pwsh -NoProfile -File scripts\pip_stack.ps1 [-StopOnly]
param([switch]$StopOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$rel = Join-Path $root 'target\release'
$rtDir = Join-Path $env:TEMP 'hc-console-v11'
New-Item -ItemType Directory -Force -Path $rtDir | Out-Null
$rtPath = Join-Path $rtDir 'runtime.json'

# ① 停掉所有 v1.1 进程
Get-Process | Where-Object { $_.Path -like "$root\target\*" } | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 800
if ($StopOnly) { Write-Output '[pip_stack] stopped'; exit 0 }

if (Test-Path $rtPath) { Remove-Item -LiteralPath $rtPath -Force }
$token = -join ((1..48) | ForEach-Object { '{0:x}' -f (Get-Random -Max 16) })
$coreOut = Join-Path $rtDir 'core.out.txt'
$coreErr = Join-Path $rtDir 'core.err.txt'
$core = Start-Process -FilePath (Join-Path $rel 'hc-core-svc.exe') -ArgumentList '--root', $root, '--token', $token -WindowStyle Hidden -PassThru -RedirectStandardOutput $coreOut -RedirectStandardError $coreErr
$port = $null
for ($i = 0; $i -lt 40; $i++) {
    Start-Sleep -Milliseconds 250
    if (Test-Path $coreOut) {
        $txt = Get-Content $coreOut -Raw -ErrorAction SilentlyContinue
        if ($txt -match 'READY\s+(\d+)') { $port = [int]$Matches[1]; break }
    }
    if ($core.HasExited) { throw "core-svc 退出：$(Get-Content $coreErr -Raw -ErrorAction SilentlyContinue)" }
}
if (-not $port) { throw 'core-svc 未报 READY' }
$addr = "127.0.0.1:$port"
$rt = [ordered]@{ v = 1; core_addr = $addr; token = $token; supervisor_pid = 0; children = [ordered]@{}; restarts = [ordered]@{}; updated_ms = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() }
$rt | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $rtPath -Encoding UTF8
$kids = [ordered]@{ core = $core.Id }
foreach ($n in 'hc-display-svc', 'hc-media-svc', 'hc-service-svc') {
    $p = Start-Process -FilePath (Join-Path $rel "$n.exe") -ArgumentList '--core', $addr, '--token', $token -WindowStyle Hidden -PassThru
    $kids[$n] = $p.Id
}
Start-Sleep -Seconds 2
$rt.children = $kids
$rt | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $rtPath -Encoding UTF8
Write-Output "[pip_stack] core=$addr core_pid=$($core.Id) kids=$($kids | ConvertTo-Json -Compress)"
Write-Output "[pip_stack] runtime.json -> $rtPath"