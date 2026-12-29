param(
  [Parameter(Mandatory=$true)][string]$Manifest,
  [Parameter(Mandatory=$true)][string]$OutFile
)
# 批量版：一次 PowerShell 启动，同一次 OCR 引擎，连着认很多张小图。
# 为什么要有这个：老板 2026-12-11 00:45 要「逐个字放大核对两次」，
#   《如你》一页 12 行约 180 个字，一个字一次调用 = 360 次 PowerShell 启动，
#   每次 0.5 秒 ≈ 3 分钟，没法用。批量后启动开销只付一次。
# 不改 tools/ocr_words.ps1：那是生产路径，单图那支保持原样。
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
  $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]

function Await($WinRtTask, $ResultType) {
  $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
  $netTask = $asTask.Invoke($null, @($WinRtTask))
  $netTask.Wait(-1) | Out-Null
  $netTask.Result
}

[Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime] | Out-Null
[Windows.Media.Ocr.OcrEngine,Windows.Media.Ocr,ContentType=WindowsRuntime] | Out-Null

$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if (-not $engine) { throw 'No OCR engine' }

$json = [System.IO.File]::ReadAllText($Manifest, [System.Text.Encoding]::UTF8)
$items = $json | ConvertFrom-Json

$out = @()
foreach ($it in $items) {
  $one = [pscustomobject]@{ id = $it.id; ok = $false; width = 0; height = 0; words = @() }
  try {
    $file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync([string]$it.path)) ([Windows.Storage.StorageFile])
    $stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
    $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
    $bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
    $result = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
    $words = @()
    foreach ($line in $result.Lines) {
      foreach ($word in $line.Words) {
        $r = $word.BoundingRect
        $words += [pscustomobject]@{
          t = [string]$word.Text
          x = [math]::Round($r.X, 1)
          y = [math]::Round($r.Y, 1)
          w = [math]::Round($r.Width, 1)
          h = [math]::Round($r.Height, 1)
        }
      }
    }
    $one.ok = $true
    $one.width = $bitmap.PixelWidth
    $one.height = $bitmap.PixelHeight
    $one.words = $words
    $stream.Dispose()
  } catch {
    $one.ok = $false
  }
  $out += $one
}

$text = ($out | ConvertTo-Json -Depth 6 -Compress)
[System.IO.File]::WriteAllText($OutFile, $text, [System.Text.Encoding]::UTF8)
Write-Output ("batch=" + $out.Count)
