# P0-5：依赖边界门禁（docs/03 §0）。任何以 hc- 开头的依赖必须在允许表里。
# 2026-12-23（依赖报告 P1）：增补死依赖检查——声明了 hc-* 依赖但包内源码从未引用（hc_xxx 标识符）也判失败。
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

$allowed = @{
    'crates/hc-base'        = @()
    'crates/hc-model'       = @('hc-base')
    'crates/hc-store'       = @('hc-base','hc-model')
    'crates/hc-ipc'         = @('hc-base')
    'crates/hc-core'        = @('hc-model','hc-store','hc-library','hc-base')
    'crates/hc-library'     = @('hc-model','hc-store','hc-base')
    'crates/hc-stage'       = @('hc-model','hc-base')
    'crates/hc-media'       = @('hc-base')
    'crates/hc-win'         = @('hc-base')
    'crates/hc-ocr'         = @()
    'crates/hc-service'     = @('hc-ipc','hc-base')
    'crates/hc-import'      = @('hc-base')
    'crates/hc-display'     = @('hc-ipc','hc-model','hc-base','hc-stage','hc-media','hc-win')
    'apps/hc-supervisor'    = @('hc-ipc','hc-base')
    # 2026-12-27：补 hc-library（12-25/26 批次新增素材库扫描 materials::scan_with_options / KIND_* 判定）
    'apps/hc-core-svc'      = @('hc-core','hc-store','hc-model','hc-ipc','hc-base','hc-import','hc-media','hc-library')
    # v1.1：控制台壳改 Tauri 2 宿主（原 crates/hc-console-ui egui 壳与 apps/hc-console-ui-svc 已废弃）
    # 2026-12-23：删死依赖 hc-media（Cargo.toml 曾声明、源码 0 引用）
    # 2026-12-27：补回 hc-media（12-25/26 批次 micwatch.rs 复用 hc_media::MicDetector 做预览智能避让）
    'apps/hc-console-ui'    = @('hc-ipc','hc-base','hc-model','hc-stage','hc-win','hc-media')
    'apps/hc-display-svc'   = @('hc-display','hc-ipc','hc-base')
    'apps/hc-prompter-svc'  = @('hc-display','hc-base')
    'apps/hc-media-svc'     = @('hc-media','hc-ipc','hc-base')
    'apps/hc-service-svc'   = @('hc-service','hc-ipc','hc-base')
    'apps/hc-ocr-cli'       = @('hc-ocr','hc-base')
}

# 包内全部 .rs 源码拼成的文本（不含 target）；用于死依赖检查
function Get-PkgRustSource([string]$pkgDir) {
    $files = Get-ChildItem -LiteralPath $pkgDir -Recurse -File -Filter *.rs -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -notmatch '\\target\\' }
    return (($files | ForEach-Object { [IO.File]::ReadAllText($_.FullName) }) -join "`n")
}

$fails = 0
foreach ($pkg in $allowed.Keys) {
    $dir = Join-Path $root $pkg
    $toml = Join-Path $dir "Cargo.toml"
    if (-not (Test-Path $toml)) { Write-Host "MISSING $pkg\Cargo.toml"; $fails++; continue }
    $declared = @()
    $lines = [IO.File]::ReadAllLines($toml)
    $inDeps = $false
    foreach ($ln in $lines) {
        $t = $ln.Trim()
        if ($t -match '^\[(.+)\]$') { $inDeps = ($Matches[1] -eq 'dependencies'); continue }
        if (-not $inDeps) { continue }
        # 2026-12-23 修复：原正则 ^(hc-...) \s*= 只认「hc-x = …」，工作区实际写法是「hc-x.workspace = true」→ 从未匹配到任何依赖；
        # 改为同时认 hc-x.workspace = true 与 hc-x = … 两种写法
        if ($t -match '^(hc-[a-z0-9-]+)\s*(?:\.workspace)?\s*=') {
            $dep = $Matches[1]
            $declared += $dep
            if ($allowed[$pkg] -notcontains $dep) {
                Write-Host "VIOLATION: $pkg 依赖了 $dep（不在 docs/03 §0 允许表）"
                $fails++
            }
        }
    }
    # 死依赖：声明的每个 hc-* 依赖，包内源码必须出现 hc_xxx 标识符
    $src = Get-PkgRustSource $dir
    foreach ($dep in $declared) {
        $ident = $dep -replace '-', '_'
        if ($src -notmatch ('\b' + $ident + '\b')) {
            Write-Host "DEAD DEP: $pkg 声明了 $dep 但包内源码未引用（$ident）"
            $fails++
        }
    }
}
if ($fails -gt 0) { Write-Host "[check-deps] FAIL ($fails)"; exit 1 }
Write-Host "[check-deps] OK ($($allowed.Count) 个包，含死依赖检查)"