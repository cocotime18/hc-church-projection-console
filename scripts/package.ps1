# W9 发布打包（v1.1）：release 产物 + data/content/assets/ui-web/tools + hc.paths.json + 用户 README → dist\HC教会投影控制台V1.0\
# 用法：pwsh -NoProfile -File scripts\package.ps1 [-SkipBuild]
param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$rel = Join-Path $root 'target\release'
$dist = Join-Path $root 'dist\HC教会投影控制台V1.0'
if (-not $SkipBuild) {
    Push-Location $root
    # 先编前端（dist 内嵌进 hc-console-ui-svc.exe），再编 Rust 工作区
    # 注意必须走 build-console-web.ps1（npm run build 只出 index.html+assets；styles/logo/8 字体由它补拷）
    $cw = Join-Path $root 'console-web'
    if ((Test-Path (Join-Path $cw 'package.json')) -and (Get-Command npm -ErrorAction SilentlyContinue)) {
        pwsh -NoProfile -File (Join-Path $root 'scripts\build-console-web.ps1') 2>&1 | Select-Object -Last 2 | Write-Host
        if ($LASTEXITCODE -ne 0) { throw 'console-web 构建失败' }
    }
    cargo build --release --workspace 2>&1 | Select-Object -Last 3 | Write-Host
    if ($LASTEXITCODE -ne 0) { throw 'release 构建失败' }
    Pop-Location
}
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory -Path $dist -Force | Out-Null
$bins = @('hc-core-svc.exe','hc-console-ui-svc.exe','hc-display-svc.exe','hc-media-svc.exe','hc-service-svc.exe','hc-prompter-svc.exe','hc-ocr-cli.exe')
Copy-Item (Join-Path $rel 'hc-supervisor.exe') (Join-Path $dist 'HC投影控制台.exe') -Force
foreach ($b in $bins) {
    $p = Join-Path $rel $b
    if (Test-Path $p) { Copy-Item $p (Join-Path $dist $b) -Force } else { Write-Host "[package] 缺 $b（跳过）" }
}
# 路径配置：Paths::discover 在 exe 同目录（或上级）找 hc.paths.json；不拷它会一路找不到 dataRoot
Copy-Item (Join-Path $root 'hc.paths.json') (Join-Path $dist 'hc.paths.json') -Force
# W9c（A11）：更新配置（config/update.json + update-public.pem）—— update_check 读 url/公钥
if (Test-Path (Join-Path $root 'config')) { Copy-Item (Join-Path $root 'config') (Join-Path $dist 'config') -Recurse -Force }
# 运行资源（保留目录结构；data 里不带 cache/logs/temp，带 sessions/templates/settings 等业务数据 + 复刻场次）
# robocopy 按绝对路径找（pwsh 7 的精简 PATH 里可能没有 System32）
$rc = Join-Path $env:SystemRoot 'System32\robocopy.exe'
if (-not (Test-Path $rc)) { $rc = (Get-Command robocopy.exe -ErrorAction SilentlyContinue).Source }
if (-not $rc) { throw '找不到 robocopy.exe' }
foreach ($d in 'data','content','assets','ui-web','tools','docs') {
    $src = Join-Path $root $d
    if (Test-Path $src) {
        # W9b-3（B 清理）：data 里不打包运行期垃圾：pid/锁/tmp/日志/api 端口表/tunnel/helper 表/审计/实时态/提词截图/ocr 暂存/粘贴图缓存/缩略图/收件箱/来宾 USB/导入媒体缓存/历史导入场次包；
        # .bak 备份、sqlite 临时/WAL、场次回归备份一并排除（legacy hc-console.sqlite 只读文档库保留）；
        # update-test 测试密钥与演练包不进生产包
        & $rc $src (Join-Path $dist $d) /E /NFL /NDL /NJH /NJS /NP /XD cache logs temp ocr-tmp pasted thumbs inbox guest-usb media imports update-test /XF *.pid *.lock *.lock.bak *.tmp-* *.log api.json api-77*.json tunnel-url.txt helper-pids-*.json audit.jsonl live-state.json prompter-shot.jpg *.bak *.bak.json *.sqlite-shm *.sqlite-wal plan.regress19-backup-*.json | Out-Null
    }
}
# 用户文档与脚本
foreach ($ic in 'assets\app.ico','assets\logo.png','assets\app-white-round.ico') { $ip = Join-Path $root $ic; if (Test-Path $ip) { Copy-Item $ip (Join-Path $dist (Split-Path $ic -Leaf)) -Force } }
$readme = Join-Path $root 'docs\11-用户README.md'
if (Test-Path $readme) { Copy-Item $readme (Join-Path $dist 'README.md') -Force }
foreach ($lic in 'LICENSE','NOTICE.md') {
    $lp = Join-Path $root $lic
    if (Test-Path -LiteralPath $lp) { Copy-Item -LiteralPath $lp (Join-Path $dist $lic) -Force }
}
New-Item -ItemType Directory -Path (Join-Path $dist 'scripts') -Force | Out-Null
foreach ($s in 'run.ps1','backup.ps1','verify.ps1','measure.ps1','api_smoke.ps1','ensure-webview2.ps1') {
    $p = Join-Path $root "scripts\$s"
    if (Test-Path $p) { Copy-Item $p (Join-Path $dist "scripts\$s") -Force }
}
# 启动前先查 WebView2 Runtime（Tauri 2 界面需要；缺失给出下载引导）
$launch = @'
@echo off
chcp 65001 >nul
cd /d "%~dp0"
if exist "scripts\ensure-webview2.ps1" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "scripts\ensure-webview2.ps1"
  if errorlevel 1 pause
)
start "" "HC投影控制台.exe"
'@
Set-Content -LiteralPath (Join-Path $dist '启动控制台.bat') -Value $launch -Encoding Default
$size = (Get-ChildItem $dist -Recurse -File | Measure-Object Length -Sum).Sum
Write-Host "[package] OK -> $dist （$([math]::Round($size/1MB,1)) MB，文件 $((Get-ChildItem $dist -Recurse -File).Count) 个）"