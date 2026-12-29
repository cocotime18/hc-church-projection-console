# V4 收尾：复核 dist 与 target\release 的二进制哈希一致（package.ps1 重打包后执行）。
# 用法：pwsh -NoProfile -File scripts\verify-dist-hash.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$rel = Join-Path $root 'target\release'
$dist = Join-Path $root 'dist\HC教会投影控制台V1.0'
if (-not (Test-Path $dist)) { throw "dist 不存在：$dist（先跑 package.ps1）" }

$bins = @('hc-core-svc.exe','hc-console-ui-svc.exe','hc-display-svc.exe','hc-media-svc.exe','hc-service-svc.exe','hc-prompter-svc.exe','hc-ocr-cli.exe')
# HC投影控制台.exe 来自 target\release\hc-supervisor.exe，单独比对
$pairs = @()
foreach ($b in $bins) { $pairs += [pscustomobject]@{ Rel = (Join-Path $rel $b); Dist = (Join-Path $dist $b) } }
$pairs += [pscustomobject]@{ Rel = (Join-Path $rel 'hc-supervisor.exe'); Dist = (Join-Path $dist 'HC投影控制台.exe') }

$fail = 0
foreach ($p in $pairs) {
    if (-not (Test-Path $p.Rel)) { Write-Host "[dist-hash] 缺 release 二进制：$($p.Rel)"; $fail++; continue }
    if (-not (Test-Path $p.Dist)) { Write-Host "[dist-hash] 缺 dist 二进制：$($p.Dist)"; $fail++; continue }
    $h1 = (Get-FileHash $p.Rel -Algorithm SHA256).Hash
    $h2 = (Get-FileHash $p.Dist -Algorithm SHA256).Hash
    if ($h1 -eq $h2) { Write-Host "[dist-hash] OK $($p.Dist.Split('\')[-1])  $h1" }
    else { Write-Host "[dist-hash] MISMATCH $($p.Dist.Split('\')[-1])`n  rel=$h1`n  dist=$h2"; $fail++ }
}
if ($fail -gt 0) { Write-Host "[dist-hash] 共 $fail 个不一致"; exit 1 }
Write-Host "[dist-hash] 全部一致（$($pairs.Count) 个二进制）"
