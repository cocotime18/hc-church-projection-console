# P0-4 门禁（W9 扩）：fmt → clippy -D warnings → test → build --release → 依赖边界 → console-web typecheck/vitest/build → hc-console-ui release → api_smoke
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Host '[verify] 未找到 cargo，请先完成 P0-1（安装 rustup + VS Build Tools）'
    exit 2
}
function Step($name, [scriptblock]$b) {
    Write-Host "== $name =="
    & $b
    if ($LASTEXITCODE -ne 0) { Write-Host "[verify] FAIL: $name"; exit 1 }
}
Step 'cargo fmt --check' { cargo fmt --all -- --check }
Step 'cargo clippy'      { cargo clippy --workspace --all-targets -- -D warnings }
Step 'cargo test'        { cargo test --workspace }
Step 'cargo build --release' { cargo build --release --workspace }
Step 'check-deps'        { & "$PSScriptRoot\check-deps.ps1" }
# v1.1：控制台前端（console-web）类型检查 / vitest / 构建（需 Node 20+；未装 npm 时提示后跳过）
$cw = Join-Path $root 'console-web'
if (Test-Path (Join-Path $cw 'package.json')) {
    if (Get-Command npm -ErrorAction SilentlyContinue) {
        Step 'console-web typecheck' { Push-Location $cw; try { npm run typecheck } finally { Pop-Location } }
        Step 'console-web vitest'    { Push-Location $cw; try { npm run test } finally { Pop-Location } }
        Step 'console-web imports'   { Push-Location $cw; try { npm run check:imports } finally { Pop-Location } }
        Step 'console-web build'     { pwsh -NoProfile -File (Join-Path $PSScriptRoot 'build-console-web.ps1') }
    } else {
        Write-Host '[verify] 未找到 npm，跳过 console-web typecheck/vitest/build（W1 前端需 Node 20+）'
    }
} else {
    Write-Host '[verify] 未找到 console-web/package.json，跳过前端步骤'
}
# v1.1：Tauri 宿主（内嵌 console-web/dist，放在 build 之后编，保证 dist 是最新的）
Step 'cargo build --release -p hc-console-ui' { cargo build --release -p hc-console-ui }
# api_smoke：本机 API 要在服务栈活着时才测（data\api.json 会残留，不能只看文件在不在 → 试连它的端口）
$aj = Join-Path $root 'data\api.json'
$apiUp = $false
if (Test-Path -LiteralPath $aj) {
    try {
        $port = [int]((Get-Content -LiteralPath $aj -Raw | ConvertFrom-Json).port)
        $tc = [System.Net.Sockets.TcpClient]::new()
        $apiUp = $tc.ConnectAsync('127.0.0.1', $port).Wait(800) -and $tc.Connected
        $tc.Close()
    } catch { $apiUp = $false }
}
if ($apiUp) {
    Step 'api_smoke' { & "$PSScriptRoot\api_smoke.ps1" }
} else {
    Write-Host '[verify] 服务栈未运行（api 端口没开），跳过 api_smoke（起栈后再跑 scripts\api_smoke.ps1）'
}
Write-Host '[verify] OK 全过'