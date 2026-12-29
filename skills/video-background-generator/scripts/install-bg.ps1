param(
    [Parameter(Mandatory = $true)][string]$VideoPath,
    [string]$AppRoot = '',
    [string]$Name = '',
    [int]$ApplyItem = -1,
    [int]$ApplyPage = -1,
    [switch]$ApplyWholeItem,
    [switch]$NoRescan,
    [switch]$Force,
    [string]$RuntimePath = ''
)

# HC 投影控制台 · 安装 AI 生成的视频背景（自带 core IPC，不依赖 hcmd.ps1）
# 1) 定位软件根目录与 hc.paths.json 的 legacyMediaRoot
# 2) 复制视频到 <legacyMediaRoot>/video/<名称>.<ext> 并校验 SHA256
# 3) 软件在运行时：对齐素材库扫描根 → materials.scan 重新扫描
# 4) 可选：-ApplyItem/-ApplyPage 应用到某页（或 -ApplyWholeItem 整个节目）→ saveNow → 回读校验
# 输出一行 JSON 回执；失败退出码 1，错误写 stderr。

$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch {}

function Normalize-Dir([string]$p) {
    $s = $p.Trim().Replace('\', '/')
    if (-not $s) { return '' }
    if ($s -match '^[A-Za-z]:$') { return $s + '/' }
    $trim = $s.TrimEnd('/')
    if ($trim -match '^[A-Za-z]:$') { return $trim + '/' }
    if (-not $trim) { return '/' }
    return $trim
}

function Get-Sha256Hex([string]$path) {
    $fs = [IO.File]::OpenRead($path)
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try {
            $hash = $sha.ComputeHash($fs)
            return ([BitConverter]::ToString($hash) -replace '-', '').ToLowerInvariant()
        } finally {
            $sha.Dispose()
        }
    } finally {
        $fs.Dispose()
    }
}

function Test-AppRoot([string]$dir) {
    if (-not $dir) { return $false }
    return (Test-Path -LiteralPath (Join-Path $dir 'hc.paths.json') -PathType Leaf)
}

function Resolve-AppRoot {
    if ($AppRoot) {
        $p = $AppRoot
        if (Test-Path -LiteralPath $p -PathType Leaf) { $p = Split-Path -Parent $p }
        $p = [IO.Path]::GetFullPath($p)
        if (-not (Test-AppRoot $p)) { throw "AppRoot 下找不到 hc.paths.json：$p" }
        return $p
    }
    $cands = New-Object System.Collections.Generic.List[string]
    if ($env:HC_APP_ROOT) { $cands.Add($env:HC_APP_ROOT) }
    try {
        $procs = Get-Process -ErrorAction SilentlyContinue | Where-Object {
            $_.ProcessName -match 'HC投影控制台|hc-supervisor|hc-core-svc|hc-console-ui-svc'
        }
        foreach ($pr in $procs) {
            try {
                $pth = $pr.Path
                if ($pth) {
                    $d = Split-Path -Parent $pth
                    $cands.Add($d)
                    $cands.Add((Split-Path -Parent $d))
                }
            } catch {}
        }
    } catch {}
    $cands.Add('D:\HC投影控制台v1.1\dist\HC投影控制台v1.1')
    $cands.Add('D:\HC教会投影控制台V1.0\dist\HC教会投影控制台V1.0')
    $cands.Add((Join-Path $PSScriptRoot '..\..\..'))
    foreach ($c in $cands) {
        try {
            $full = [IO.Path]::GetFullPath($c)
            if (Test-AppRoot $full) { return $full }
        } catch {}
    }
    throw "找不到软件根目录（包含 hc.paths.json 的文件夹）。请用 -AppRoot 指定，例如 -AppRoot 'D:\HC投影控制台v1.1\dist\HC投影控制台v1.1'。"
}

function Send-Frame([System.IO.Stream]$s, [string]$json) {
    $bytes = [Text.Encoding]::UTF8.GetBytes($json)
    $len = [BitConverter]::GetBytes([uint32]$bytes.Length)
    if ([BitConverter]::IsLittleEndian) { [Array]::Reverse($len) }
    $s.Write($len, 0, 4)
    $s.Write($bytes, 0, $bytes.Length)
    $s.Flush()
}

function Read-Frame([System.IO.Stream]$s) {
    $hdr = New-Object byte[] 4
    $n = 0
    while ($n -lt 4) {
        $r = $s.Read($hdr, $n, 4 - $n)
        if ($r -le 0) { return $null }
        $n += $r
    }
    if ([BitConverter]::IsLittleEndian) { [Array]::Reverse($hdr) }
    [uint32]$len = [BitConverter]::ToUInt32($hdr, 0)
    if ($len -le 0 -or $len -gt 67108864) { throw "坏帧：长度 $len" }
    $buf = New-Object byte[] $len
    $n = 0
    while ($n -lt $len) {
        $r = $s.Read($buf, $n, $len - $n)
        if ($r -le 0) { throw '连接在帧中途断开' }
        $n += $r
    }
    return [Text.Encoding]::UTF8.GetString($buf)
}

function Invoke-Core([string]$runtimeFile, [string]$Cmd, $ArgsObj = @{}) {
    if (-not (Test-Path -LiteralPath $runtimeFile -PathType Leaf)) { throw "找不到运行信息：$runtimeFile" }
    $rt = Get-Content -LiteralPath $runtimeFile -Raw -Encoding UTF8 | ConvertFrom-Json
    $addr = [string]$rt.core_addr
    $token = [string]$rt.token
    if (-not $addr -or -not $token) { throw "runtime.json 缺 core_addr 或 token：$runtimeFile" }
    if ($addr -notmatch ':') { $addr = "127.0.0.1:$addr" }
    $parts = $addr.Split(':')
    $hostName = $parts[0]
    $port = [int]$parts[1]
    $client = New-Object System.Net.Sockets.TcpClient
    try {
        $iar = $client.BeginConnect($hostName, $port, $null, $null)
        if (-not $iar.AsyncWaitHandle.WaitOne(8000)) { throw "连接 core 超时：$addr" }
        $client.EndConnect($iar)
        $client.NoDelay = $true
        $stream = $client.GetStream()
        $stream.ReadTimeout = 15000
        $stream.WriteTimeout = 15000

        $tokenJ = $token | ConvertTo-Json
        Send-Frame $stream ('{"v":1,"id":0,"kind":"hello","body":{"token":' + $tokenJ + ',"role":"hcmd"}}')
        $hello = $null
        while ($null -eq $hello) {
            $frame = Read-Frame $stream
            if ($null -eq $frame) { throw 'core 在 hello 阶段断开连接' }
            $obj = $frame | ConvertFrom-Json
            if ($obj.kind -eq 'resp' -and [int]$obj.id -eq 0) { $hello = $obj }
        }
        if (-not ($hello.body -and $hello.body.ok)) { throw 'core 鉴权失败（runtime.json 的 token 可能已过期）' }

        $argsJ = ConvertTo-Json -InputObject $ArgsObj -Depth 12 -Compress
        if (-not $argsJ) { $argsJ = '{}' }
        $cmdJ = $Cmd | ConvertTo-Json
        Send-Frame $stream ('{"v":1,"id":1,"kind":"req","body":{"cmd":' + $cmdJ + ',"args":' + $argsJ + '}}')
        $resp = $null
        while ($null -eq $resp) {
            $frame = Read-Frame $stream
            if ($null -eq $frame) { throw 'core 在命令返回前断开连接' }
            $obj = $frame | ConvertFrom-Json
            if ($obj.kind -eq 'resp' -and [int]$obj.id -eq 1) { $resp = $obj }
        }
        return $resp
    } finally {
        if ($client) { $client.Close() }
    }
}

try {
    if (-not (Test-Path -LiteralPath $VideoPath -PathType Leaf)) { throw "视频文件不存在：$VideoPath" }
    $src = Get-Item -LiteralPath $VideoPath
    $ext = $src.Extension.TrimStart('.').ToLowerInvariant()
    $allowed = @('mp4', 'webm', 'mov', 'mkv', 'm4v')
    if ($allowed -notcontains $ext) {
        throw "不支持的视频格式 .$ext；支持：$($allowed -join ' / ')"
    }
    if ($src.Length -le 0) { throw "视频文件是空的：$($src.FullName)" }

    $root = Resolve-AppRoot
    $pathsFile = Join-Path $root 'hc.paths.json'
    $cfg = Get-Content -LiteralPath $pathsFile -Raw -Encoding UTF8 | ConvertFrom-Json
    $legacyRaw = [string]$cfg.legacyMediaRoot
    if (-not $legacyRaw) { $legacyRaw = './legacy-media' }
    if ([IO.Path]::IsPathRooted($legacyRaw)) {
        $legacyFull = [IO.Path]::GetFullPath($legacyRaw)
    } else {
        $legacyFull = [IO.Path]::GetFullPath((Join-Path $root $legacyRaw))
    }
    $legacy = Normalize-Dir $legacyFull
    $mediaRoot = Normalize-Dir ([IO.Path]::GetFullPath((Join-Path $legacyFull 'video')))
    $imageRoot = Normalize-Dir ([IO.Path]::GetFullPath((Join-Path $legacyFull 'image')))
    if (-not (Test-Path -LiteralPath $mediaRoot -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $mediaRoot | Out-Null
    }
    if (-not (Test-Path -LiteralPath $imageRoot -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $imageRoot | Out-Null
    }

    $baseName = $Name.Trim()
    if (-not $baseName) { $baseName = [IO.Path]::GetFileNameWithoutExtension($src.Name) }
    $baseName = [regex]::Replace($baseName, '[<>:"/\\|?*\x00-\x1F]', '_').Trim().TrimEnd('.')
    if (-not $baseName) { $baseName = 'bg-' + (Get-Date -Format 'yyyyMMdd-HHmmss') }
    $targetExt = '.' + $ext
    if ([IO.Path]::GetExtension($baseName).ToLowerInvariant() -eq $targetExt) {
        $fileName = $baseName
    } else {
        $fileName = $baseName + $targetExt
    }
    $target = Join-Path $mediaRoot $fileName
    $installedPath = Normalize-Dir ([IO.Path]::GetFullPath($target))

    $srcHash = Get-Sha256Hex $src.FullName
    $reused = $false
    if (Test-Path -LiteralPath $target -PathType Leaf) {
        $tgtHash = Get-Sha256Hex $target
        if ($tgtHash -eq $srcHash) {
            $reused = $true
        } elseif (-not $Force) {
            throw "目标已存在同名但内容不同：$target。请换 -Name 或加 -Force 覆盖。"
        }
    }
    if (-not $reused) {
        if ($Force) {
            Copy-Item -LiteralPath $src.FullName -Destination $target -Force
        } else {
            Copy-Item -LiteralPath $src.FullName -Destination $target
        }
        $copiedHash = Get-Sha256Hex $target
        if ($copiedHash -ne $srcHash) { throw "复制后 SHA256 校验不一致：$target" }
    }

    # 可选：有 ffmpeg 时抽一帧同目录同名 .jpg 作旧版缩略图兜底（不影响播放）
    $poster = ''
    $ff = Get-Command ffmpeg -ErrorAction SilentlyContinue
    if ($ff) {
        $posterFile = [IO.Path]::ChangeExtension($target, '.jpg')
        $old = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            & $ff.Source -y -loglevel error -ss 1 -i $target -frames:v 1 -q:v 3 $posterFile 2>$null | Out-Null
            if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $posterFile -PathType Leaf)) {
                & $ff.Source -y -loglevel error -ss 0 -i $target -frames:v 1 -q:v 3 $posterFile 2>$null | Out-Null
            }
            if ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $posterFile -PathType Leaf)) {
                $poster = Normalize-Dir ([IO.Path]::GetFullPath($posterFile))
            }
        } catch {} finally {
            $ErrorActionPreference = $old
        }
    }

    $rt = if ($RuntimePath) { $RuntimePath } else { Join-Path $env:TEMP 'hc-console-v11\runtime.json' }

    # 触发素材库重新扫描（软件在运行且有 runtime.json 时）
    $rescan = [ordered]@{ attempted = $false; ok = $false; rootsUpdated = $false; detail = '' }
    if ($NoRescan) {
        $rescan.detail = '已指定 -NoRescan'
    } elseif (Test-Path -LiteralPath $rt -PathType Leaf) {
        $rescan.attempted = $true
        try {
            # 确保素材库扫描根包含 <legacyMediaRoot>/video 与 /image（与界面改「本地资源存放路径」口径一致）
            $needRoots = $true
            $newRoots = New-Object System.Collections.Generic.List[object]
            $cat = Invoke-Core $rt 'materials.load' @{}
            $existingRoots = @()
            if ($cat -and $cat.body -and $cat.body.ok -and $cat.body.result -and $cat.body.result.roots) {
                $existingRoots = @($cat.body.result.roots)
            }
            $curApp = ''
            $curImg = ''
            foreach ($rr in $existingRoots) {
                if ($null -eq $rr) { continue }
                $k = [string]$rr.key
                if ($k -eq 'app') { $curApp = Normalize-Dir ([string]$rr.path) }
                elseif ($k -eq 'img') { $curImg = Normalize-Dir ([string]$rr.path) }
            }
            if (($curApp -eq $mediaRoot) -and ($curImg -eq $imageRoot)) { $needRoots = $false }
            if ($needRoots) {
                $hasApp = $false
                $hasImg = $false
                foreach ($rr in $existingRoots) {
                    if ($null -eq $rr) { continue }
                    $k = [string]$rr.key
                    $lab = [string]$rr.label
                    if (-not $lab) {
                        if ($k -eq 'img') { $lab = '素材总库（图片）' } else { $lab = '本机素材总库' }
                    }
                    if ($k -eq 'app') {
                        $newRoots.Add([ordered]@{ key = 'app'; label = $lab; path = $mediaRoot })
                        $hasApp = $true
                    } elseif ($k -eq 'img') {
                        $newRoots.Add([ordered]@{ key = 'img'; label = $lab; path = $imageRoot })
                        $hasImg = $true
                    } else {
                        $newRoots.Add($rr)
                    }
                }
                if (-not $hasApp) { $newRoots.Add([ordered]@{ key = 'app'; label = '本机素材总库'; path = $mediaRoot }) }
                if (-not $hasImg) { $newRoots.Add([ordered]@{ key = 'img'; label = '素材总库（图片）'; path = $imageRoot }) }
                $rroots = @($newRoots.ToArray())
                $sr = Invoke-Core $rt 'materials.setRoots' @{ roots = $rroots }
                if ($sr -and $sr.body -and $sr.body.ok) {
                    $rescan.rootsUpdated = $true
                } else {
                    $rescan.detail = '更新素材库 roots 失败：'
                    if ($sr -and $sr.body -and $sr.body.error) { $rescan.detail += ($sr.body.error | ConvertTo-Json -Compress -Depth 6) }
                }
            }
            $r = Invoke-Core $rt 'materials.scan' @{}
            $okVal = $false
            if ($r -and $r.body -and $r.body.ok) { $okVal = $true }
            $rescan.ok = $okVal
            if ($r -and $r.body -and $r.body.result) {
                $rescan.detail = ($r.body.result | ConvertTo-Json -Compress -Depth 6)
            } elseif ($r -and $r.body -and $r.body.error) {
                $rescan.detail = ($r.body.error | ConvertTo-Json -Compress -Depth 6)
            }
        } catch {
            $rescan.ok = $false
            if (-not $rescan.detail) { $rescan.detail = $_.Exception.Message } else { $rescan.detail += '；' + $_.Exception.Message }
        }
    } else {
        $rescan.detail = "软件未运行或找不到 runtime.json：$rt；打开软件后在「背景/素材」点「重新扫描」"
    }

    # 可选：应用到指定节目/页
    $applied = $null
    if ($ApplyItem -ge 0) {
        if ($ApplyPage -lt 0 -and -not $ApplyWholeItem) {
            throw "-ApplyItem 需要同时给 -ApplyPage <页号，0 起> 或 -ApplyWholeItem"
        }
        if (-not (Test-Path -LiteralPath $rt -PathType Leaf)) {
            throw "应用背景需要软件正在运行，但找不到 runtime.json：$rt"
        }
        if ($ApplyWholeItem) {
            $res = Invoke-Core $rt 'item.setBg' @{ index = $ApplyItem; bg = $installedPath }
        } else {
            $res = Invoke-Core $rt 'page.bgSet' @{ item = $ApplyItem; page = $ApplyPage; bg = $installedPath }
        }
        if (-not ($res -and $res.body -and $res.body.ok)) {
            $err = ''
            if ($res -and $res.body -and $res.body.error) { $err = ($res.body.error | ConvertTo-Json -Compress -Depth 6) }
            throw "应用背景失败：$err"
        }
        $save = Invoke-Core $rt 'saveNow' @{}
        if (-not ($save -and $save.body -and $save.body.ok)) {
            $err = ''
            if ($save -and $save.body -and $save.body.error) { $err = ($save.body.error | ConvertTo-Json -Compress -Depth 6) }
            throw "保存失败：$err"
        }
        $snap = Invoke-Core $rt 'display.snapshot' @{}
        $actual = ''
        $verify = $false
        try {
            $items = $snap.body.result.plan.items
            if ($items -and $items.Count -gt $ApplyItem) {
                $it = $items[$ApplyItem]
                if ($ApplyWholeItem) {
                    $actual = [string]$it.bg
                } else {
                    $pbg = $it.pageBgs
                    if ($pbg -and $pbg.Count -gt $ApplyPage) { $actual = [string]$pbg[$ApplyPage] }
                }
                $verify = ((Normalize-Dir $actual) -eq $installedPath)
            }
        } catch {}
        $dirty = $null
        try {
            $state = Invoke-Core $rt 'state' @{}
            if ($state -and $state.body -and $state.body.ok) { $dirty = $state.body.result.dirty }
        } catch {}
        $mode = 'page'
        if ($ApplyWholeItem) { $mode = 'item' }
        $applied = [ordered]@{
            mode = $mode
            item = $ApplyItem
            page = $ApplyPage
            verified = $verify
            actualPath = $actual
            dirty = $dirty
            saved = $true
        }
    }

    $targetItem = Get-Item -LiteralPath $target
    $result = [ordered]@{
        ok = $true
        appRoot = Normalize-Dir $root
        legacyMediaRoot = $legacy
        mediaRoot = $mediaRoot
        installedPath = $installedPath
        fileName = $fileName
        bytes = $targetItem.Length
        sha256 = $srcHash
        reused = $reused
        poster = $poster
        rescan = $rescan
        applied = $applied
        note = '已安装到本机资源目录；软件运行时等待扫描完成，再到「背景/素材」点该视频卡片应用。'
    }
    $result | ConvertTo-Json -Depth 10 -Compress
    exit 0
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}