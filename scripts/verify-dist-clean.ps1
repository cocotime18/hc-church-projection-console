# V4 收尾：核对 dist\HC教会投影控制台V1.0\data 无运行期垃圾（与 package.ps1 排除清单一致）。
# 用法：pwsh -NoProfile -File scripts\verify-dist-clean.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$data = Join-Path $root 'dist\HC教会投影控制台V1.0\data'
if (-not (Test-Path $data)) { throw "dist data 不存在：$data（先跑 package.ps1）" }

$xf = @('*.pid','*.lock','*.lock.bak','*.tmp-*','*.log','api.json','api-77*.json','tunnel-url.txt','helper-pids-*.json','audit.jsonl','live-state.json','prompter-shot.jpg','*.bak','*.bak.json','*.sqlite-shm','*.sqlite-wal','plan.regress19-backup-*.json')
$xd = @('cache','logs','temp','ocr-tmp','pasted','thumbs','inbox','guest-usb','media','imports','update-test')

$bad = New-Object System.Collections.Generic.List[string]
foreach ($pat in $xf) {
    Get-ChildItem $data -Recurse -File -Filter $pat -ErrorAction SilentlyContinue | ForEach-Object { $bad.Add($_.FullName) }
}
foreach ($dir in $xd) {
    Get-ChildItem $data -Recurse -Directory -Filter $dir -ErrorAction SilentlyContinue | ForEach-Object { $bad.Add("目录: $($_.FullName)") }
}
if ($bad.Count) {
    Write-Host "[dist-clean] 发现 $($bad.Count) 项运行期垃圾："
    $bad | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Host "[dist-clean] dist\data 无运行期垃圾（排除清单 $($xf.Count) 类文件 + $($xd.Count) 类目录）"
