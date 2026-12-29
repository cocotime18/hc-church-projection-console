# V2-8 逐屏抓帧 diff（PowerShell + System.Drawing，无 npm 依赖）。
# 用法：
#   pwsh -NoProfile -File tools\frame-diff.ps1 -Left <6.3.png> -Right <v1.1.png> -Threshold 16
#   批量：-LeftDir <6.3 帧目录> -RightDir <v1.1 帧目录> -Out <报告.csv>
# 判据：同尺寸位图逐像素比较 RGBA；差通道绝对值 ≥ Threshold 记为差异像素；
# 差异率 = 差异像素 / 总像素。亚像素抗锯齿差可由阈值过滤（阈值待用户拍板，见验收报告 §6）。
param(
  [string]$Left,
  [string]$Right,
  [string]$LeftDir,
  [string]$RightDir,
  [string]$Out,
  [int]$Threshold = 16
)
Add-Type -AssemblyName System.Drawing

function Compare-Frame([string]$a, [string]$b) {
  $imgA = [System.Drawing.Image]::FromFile($a)
  $imgB = [System.Drawing.Image]::FromFile($b)
  try {
    if ($imgA.Width -ne $imgB.Width -or $imgA.Height -ne $imgB.Height) {
      return [pscustomobject]@{ left = (Split-Path $a -Leaf); right = (Split-Path $b -Leaf); sizeA = "$($imgA.Width)x$($imgA.Height)"; sizeB = "$($imgB.Width)x$($imgB.Height)"; diffPx = -1; ratio = -1; note = '尺寸不一致' }
    }
    $bmpA = New-Object System.Drawing.Bitmap($imgA)
    $bmpB = New-Object System.Drawing.Bitmap($imgB)
    $w = $bmpA.Width; $h = $bmpA.Height; $total = $w * $h; $diff = 0
    for ($y = 0; $y -lt $h; $y++) {
      for ($x = 0; $x -lt $w; $x++) {
        $cA = $bmpA.GetPixel($x, $y); $cB = $bmpB.GetPixel($x, $y)
        if ([math]::Abs($cA.R - $cB.R) -ge $Threshold -or [math]::Abs($cA.G - $cB.G) -ge $Threshold -or [math]::Abs($cA.B - $cB.B) -ge $Threshold) { $diff++ }
      }
    }
    $bmpA.Dispose(); $bmpB.Dispose()
    $ratio = [math]::Round($diff / $total * 100, 3)
    return [pscustomobject]@{ left = (Split-Path $a -Leaf); right = (Split-Path $b -Leaf); sizeA = "${w}x${h}"; sizeB = "${w}x${h}"; diffPx = $diff; ratio = $ratio; note = '' }
  } finally {
    $imgA.Dispose(); $imgB.Dispose()
  }
}

$rows = New-Object System.Collections.Generic.List[object]
if ($Left -and $Right) {
  $rows.Add((Compare-Frame $Left $Right))
} elseif ($LeftDir -and $RightDir) {
  $leftFiles = Get-ChildItem $LeftDir -File | Sort-Object Name
  foreach ($la in $leftFiles) {
    $rb = Join-Path $RightDir $la.Name
    if (Test-Path $rb) { $rows.Add((Compare-Frame $la.FullName $rb)) }
    else { $rows.Add([pscustomobject]@{ left = $la.Name; right = '<缺>'; sizeA = ''; sizeB = ''; diffPx = -1; ratio = -1; note = '右侧缺帧' }) }
  }
} else { throw '需提供 -Left/-Right 或 -LeftDir/-RightDir' }

$rows | Format-Table -AutoSize
if ($Out) { $rows | Export-Csv -LiteralPath $Out -NoTypeInformation -Encoding UTF8; Write-Host "[frame-diff] 报告 -> $Out" }
$max = ($rows | Measure-Object ratio -Maximum).Maximum
Write-Host "[frame-diff] 帧数=$($rows.Count) 最大差异率=${max}%（阈值=$Threshold）"
