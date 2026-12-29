# v1.1：构建 console-web → console-web\dist
# vite build 只产出 index.html + assets（copyPublicDir=false：public 里的 content/assets 是 Junction，不能整体拷）；
# 再由本脚本补拷运行期资源：styles（6.3 console.css + stage-common.css）、assets/logo.png、8 个内置字体（console.css @font-face 引用）。
# 用法：scripts\build-console-web.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$web = Join-Path $root 'console-web'

Push-Location $web
try {
    npm run build
    if ($LASTEXITCODE -ne 0) { Write-Host '[build-console-web] FAIL: npm run build'; exit 1 }
} finally {
    Pop-Location
}

$dist = Join-Path $web 'dist'
Copy-Item (Join-Path $web 'public\styles') (Join-Path $dist 'styles') -Recurse -Force
Copy-Item (Join-Path $web 'public\vendor') (Join-Path $dist 'vendor') -Recurse -Force
New-Item -ItemType Directory -Force (Join-Path $dist 'assets') | Out-Null
if (Test-Path (Join-Path $root 'assets\logo.png')) { Copy-Item (Join-Path $root 'assets\logo.png') (Join-Path $dist 'assets\logo.png') -Force }
# 模板库预览用：相对名背景（bible-bg.jpg）在页面里走 ./assets/ 取图
if (Test-Path (Join-Path $root 'assets\bible-bg.jpg')) {
    Copy-Item (Join-Path $root 'assets\bible-bg.jpg') (Join-Path $dist 'assets\bible-bg.jpg') -Force
}

# 界面字体（Tools3000 同款 Noto Sans SC Medium）：v11.css @font-face 相对 dist/assets/index-*.css 走 ./fonts/
$uiFontSrc = Join-Path $web 'public\assets\fonts'
if (Test-Path $uiFontSrc) {
    $uiFontDst = Join-Path $dist 'assets\fonts'
    New-Item -ItemType Directory -Force $uiFontDst | Out-Null
    Copy-Item (Join-Path $uiFontSrc '*') $uiFontDst -Force
}

$fonts = @(
    'SourceHanSansCN-Normal.otf', 'SourceHanSerifCN-Medium.otf', '优设标题黑.ttf', '江西拙楷.ttf',
    '问藏书房.ttf', 'Alibaba-PuHuiTi-Regular.otf', 'kzgdht.ttf', 'kzwyt.ttf'
)
$fd = Join-Path $dist 'content\fonts\builtin'
New-Item -ItemType Directory -Force $fd | Out-Null
foreach ($f in $fonts) {
    $srcF = Join-Path $root "content\fonts\builtin\$f"
    if (Test-Path -LiteralPath $srcF) { Copy-Item -LiteralPath $srcF (Join-Path $fd $f) -Force }
    else { Write-Host "[build-console-web] 跳过缺失字体（使用系统回退字体）：$f" }
}

$n = (Get-ChildItem $dist -Recurse -File | Measure-Object).Count
$mb = [math]::Round(((Get-ChildItem $dist -Recurse -File | Measure-Object Length -Sum).Sum) / 1MB, 1)
Write-Host "[build-console-web] dist ready: $n files, $mb MB"