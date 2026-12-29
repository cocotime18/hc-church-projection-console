# HC投影控制台 · 内容编辑命令行（走 core-svc 的 hc-ipc 帧协议）
#
# 用途：程序（hc-supervisor / hc-core-svc）正在运行时，从命令行/AI 直接发一条编辑命令，
#       改字、改样式、套模板、排节目单、背景、保存、撤销……全部即时生效、不用编译、不用重启。
#       连接信息自动取自 %TEMP%\hc-console-v11\runtime.json 的 core_addr / token（也可 -RuntimePath 指定）。
#
# 示例：
#   .\scripts\hcmd.ps1 -Cmd state
#   .\scripts\hcmd.ps1 -Cmd nav.goto -ArgsJson '{"item":16,"page":1}'
#   .\scripts\hcmd.ps1 -Cmd item.setText -ArgsJson '{"index":16,"page":1,"text":"第一段\n第二段"}'
#   .\scripts\hcmd.ps1 -Cmd style.set -ArgsJson '{"item":16,"target":"body","patch":{"font":"KaiTi","fs":7.5}}'
#   .\scripts\hcmd.ps1 -Cmd style.reset -ArgsJson '{"item":16,"target":"body"}'
#   .\scripts\hcmd.ps1 -Cmd item.setTpl -ArgsJson '{"index":16,"tpl":"999"}'
#   .\scripts\hcmd.ps1 -Cmd saveNow
#
# 退出码：0 = core 回 ok:true；1 = core 回 ok:false 或连接失败（错误进 stderr）。
param(
    [Parameter(Mandatory = $true)][string]$Cmd,
    [string]$ArgsJson = '{}',
    [string]$RuntimePath = '',
    [int]$TimeoutMs = 8000,
    [switch]$Raw
)

$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch {}

if ([string]::IsNullOrWhiteSpace($ArgsJson)) { $ArgsJson = '{}' }
# 先校验参数是合法 JSON（不改变原样转发，避免数字/转义走样）
try { $null = $ArgsJson | ConvertFrom-Json } catch { throw "ArgsJson 不是合法 JSON：$($_.Exception.Message)" }

if (-not $RuntimePath) { $RuntimePath = Join-Path $env:TEMP 'hc-console-v11\runtime.json' }
if (-not (Test-Path -LiteralPath $RuntimePath)) {
    throw "找不到运行信息 $RuntimePath —— 请先启动 HC投影控制台（hc-supervisor 或 hc-core-svc）"
}
$rt = Get-Content -LiteralPath $RuntimePath -Raw -Encoding UTF8 | ConvertFrom-Json
$addr = [string]$rt.core_addr
$token = [string]$rt.token
if (-not $addr -or -not $token) { throw "runtime.json 缺 core_addr 或 token：$RuntimePath" }
if ($addr -notmatch ':') { $addr = "127.0.0.1:$addr" }
$parts = $addr.Split(':')
$hostName = $parts[0]
$port = [int]$parts[1]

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
    while ($n -lt 4) { $r = $s.Read($hdr, $n, 4 - $n); if ($r -le 0) { return $null }; $n += $r }
    if ([BitConverter]::IsLittleEndian) { [Array]::Reverse($hdr) }
    [uint32]$len = [BitConverter]::ToUInt32($hdr, 0)
    if ($len -le 0 -or $len -gt 67108864) { throw "坏帧：长度 $len" }
    $buf = New-Object byte[] $len
    $n = 0
    while ($n -lt $len) { $r = $s.Read($buf, $n, $len - $n); if ($r -le 0) { throw '连接在帧中途断开' }; $n += $r }
    return [Text.Encoding]::UTF8.GetString($buf)
}

$client = New-Object System.Net.Sockets.TcpClient
try {
    $iar = $client.BeginConnect($hostName, $port, $null, $null)
    if (-not $iar.AsyncWaitHandle.WaitOne($TimeoutMs)) { throw "连接 core 超时：$addr（程序在运行吗？runtime.json 可能是旧的）" }
    $client.EndConnect($iar)
    $client.NoDelay = $true
    $stream = $client.GetStream()
    $stream.ReadTimeout = $TimeoutMs
    $stream.WriteTimeout = $TimeoutMs

    # ① hello 鉴权（id=0）
    $tokenJ = $token | ConvertTo-Json
    Send-Frame $stream ('{"v":1,"id":0,"kind":"hello","body":{"token":' + $tokenJ + ',"role":"hcmd"}}')
    $hello = $null
    while ($null -eq $hello) {
        $frame = Read-Frame $stream
        if ($null -eq $frame) { throw 'core 在 hello 阶段断开连接' }
        $obj = $frame | ConvertFrom-Json
        if ($obj.kind -eq 'resp' -and [int]$obj.id -eq 0) { $hello = $obj }
    }
    $hb = $hello.body
    if (-not $hb.ok) {
        $msg = if ($hb.error) { "$($hb.error.code): $($hb.error.message)" } else { ($hello | ConvertTo-Json -Compress -Depth 20) }
        throw "鉴权失败（runtime.json 的 token 可能已过期——程序重启后重读）：$msg"
    }
    # ② 发命令（id=1），等 id=1 的 resp（期间可能有 evt 推送，跳过）
    $cmdJ = $Cmd | ConvertTo-Json
    Send-Frame $stream ('{"v":1,"id":1,"kind":"req","body":{"cmd":' + $cmdJ + ',"args":' + $ArgsJson + '}}')
    $respRaw = $null
    $resp = $null
    while ($null -eq $resp) {
        $frame = Read-Frame $stream
        if ($null -eq $frame) { throw 'core 在命令返回前断开连接' }
        $obj = $frame | ConvertFrom-Json
        if ($obj.kind -eq 'resp' -and [int]$obj.id -eq 1) { $resp = $obj; $respRaw = $frame }
    }
} finally {
    if ($client) { $client.Close() }
}

$rb = $resp.body
if ($rb.ok) {
    if ($Raw) { Write-Output $respRaw }
    else { Write-Output ($resp | ConvertTo-Json -Depth 40) }
    exit 0
} else {
    if ($rb.error) {
        [Console]::Error.WriteLine("[$Cmd] 失败 $($rb.error.code): $($rb.error.message)")
    }
    if ($Raw) { Write-Output $respRaw } else { Write-Output ($resp | ConvertTo-Json -Depth 40) }
    exit 1
}