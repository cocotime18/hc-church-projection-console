# 阶段备份：复制到桌面「HC投影控制台-备份\<yyyyMMdd-HHmm>-<Label>\」
# 用法：scripts\backup.ps1 -Label P2完成
# 排除可重建产物（target / logs / dist / *.tmp）；data、content、assets、源码、docs 全备。
param([string]$Label = 'auto')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$destRoot = Join-Path ([Environment]::GetFolderPath('Desktop')) 'HC投影控制台-备份'
# 桌面备份目录若是指向 D 盘的目录联接（junction），robocopy 以联接为目的地会报 16：直接解析成真实路径
$di = Get-Item -LiteralPath $destRoot -ErrorAction SilentlyContinue
if ($di -and $di.LinkType -eq 'Junction' -and $di.Target) { $destRoot = @($di.Target)[0] }
$dest = Join-Path $destRoot ("{0}-{1}" -f (Get-Date -Format 'yyyyMMdd-HHmm'), $Label)
New-Item -ItemType Directory -Path $dest -Force | Out-Null
robocopy $root $dest /E /XD target logs dist /XF *.tmp /NFL /NDL /NJH /NJS /NP | Out-Null
if ($LASTEXITCODE -ge 8) { Write-Host "[backup] FAIL robocopy=$LASTEXITCODE"; exit 1 }
$mb = [math]::Round(((Get-ChildItem -LiteralPath $dest -Recurse -File | Measure-Object Length -Sum).Sum) / 1MB, 0)
Write-Host "[backup] OK -> $dest  ($mb MB)"