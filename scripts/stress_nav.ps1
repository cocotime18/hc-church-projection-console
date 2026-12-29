# HC投影控制台 v1.1 · W9d C 验证：导航压测（单连接循环 nav.goto 18 项 × N 轮，统计失败/耗时/内存）
# 用法：pwsh -NoProfile -File scripts\stress_nav.ps1 -Rounds 5
param([int]$Rounds = 5, [int]$TimeoutMs = 8000)
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch {}

$RuntimePath = Join-Path $env:TEMP 'hc-console-v11\runtime.json'
$rt = Get-Content -LiteralPath $RuntimePath -Raw -Encoding UTF8 | ConvertFrom-Json
$addr = [string]$rt.core_addr
$token = [string]$rt.token
if ($addr -notmatch ':') { $addr = "127.0.0.1:$addr" }
$parts = $addr.Split(':'); $hostName = $parts[0]; $port = [int]$parts[1]

function Send-Frame([System.IO.Stream]$s, [string]$json) {
    $bytes = [Text.Encoding]::UTF8.GetBytes($json)
    $len = [BitConverter]::GetBytes([uint32]$bytes.Length)
    if ([BitConverter]::IsLittleEndian) { [Array]::Reverse($len) }
    $s.Write($len, 0, 4); $s.Write($bytes, 0, $bytes.Length); $s.Flush()
}
function Read-Frame([System.IO.Stream]$s) {
    $hdr = New-Object byte[] 4; $n = 0
    while ($n -lt 4) { $r = $s.Read($hdr, $n, 4 - $n); if ($r -le 0) { return $null }; $n += $r }
    if ([BitConverter]::IsLittleEndian) { [Array]::Reverse($hdr) }
    [uint32]$len = [BitConverter]::ToUInt32($hdr, 0)
    $buf = New-Object byte[] $len; $n = 0
    while ($n -lt $len) { $r = $s.Read($buf, $n, $len - $n); if ($r -le 0) { throw '断开' }; $n += $r }
    return [Text.Encoding]::UTF8.GetString($buf)
}

$coreProc = Get-Process hc-core-svc -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*HC教会投影控制台V1.0\target*' } | Select-Object -First 1
$mem0 = if ($coreProc) { [math]::Round($coreProc.WorkingSet64 / 1MB, 1) } else { -1 }

$client = New-Object System.Net.Sockets.TcpClient
$client.Connect($hostName, $port)
$client.NoDelay = $true
$stream = $client.GetStream(); $stream.ReadTimeout = $TimeoutMs; $stream.WriteTimeout = $TimeoutMs
$tokenJ = $token | ConvertTo-Json
Send-Frame $stream ('{"v":1,"id":0,"kind":"hello","body":{"token":' + $tokenJ + ',"role":"hcmd"}}')
$hello = $null
while ($null -eq $hello) { $f = Read-Frame $stream; if ($null -eq $f) { throw 'hello 断开' }; $o = $f | ConvertFrom-Json; if ($o.kind -eq 'resp' -and [int]$o.id -eq 0) { $hello = $o } }
if (-not $hello.body.ok) { throw '鉴权失败' }

$script:reqId = 0
function Call([string]$cmd, [string]$argsJson = '{}') {
    $script:reqId++
    $id = $script:reqId
    Send-Frame $stream ('{"v":1,"id":' + $id + ',"kind":"req","body":{"cmd":' + ($cmd | ConvertTo-Json) + ',"args":' + $argsJson + '}}')
    while ($true) {
        $f = Read-Frame $stream
        if ($null -eq $f) { throw '命令返回前断开' }
        $o = $f | ConvertFrom-Json
        if ($o.kind -eq 'resp' -and [int]$o.id -eq $id) { return $o.body }
    }
}

$count = 0; $fail = 0; $sw = [System.Diagnostics.Stopwatch]::StartNew()
$lat = New-Object System.Collections.Generic.List[double]
for ($r = 1; $r -le $Rounds; $r++) {
    for ($i = 0; $i -lt 18; $i++) {
        $t = [System.Diagnostics.Stopwatch]::StartNew()
        $b = Call 'nav.goto' ('{"item":' + $i + '}')
        $t.Stop(); $lat.Add($t.Elapsed.TotalMilliseconds)
        $count++
        if (-not $b.ok) { $fail++; Write-Output "FAIL r=$r i=$i : $($b.error.code) $($b.error.message)" }
    }
}
# 连翻 100 页：第 0 项（15 页）× 7 圈 = 105 次
for ($k = 0; $k -lt 7; $k++) {
    for ($p = 0; $p -lt 15; $p++) {
        $b = Call 'nav.goto' ('{"item":0,"page":' + $p + '}')
        $count++
        if (-not $b.ok) { $fail++; Write-Output "FAIL page k=$k p=$p : $($b.error.code) $($b.error.message)" }
    }
}
$st = Call 'state' '{}'
$st2 = Call 'display.snapshot' '{}'
$count += 2
$sw.Stop()
# 复位到第 0 项第 0 页
$null = Call 'nav.goto' '{"item":0,"page":0}'
$null = Call 'state' '{}'
$client.Close()

$sorted = $lat | Sort-Object
$p50 = $sorted[[int]($sorted.Count * 0.5)]
$p95 = $sorted[[int]($sorted.Count * 0.95)]
$mem1 = if ($coreProc) { $p = Get-Process -Id $coreProc.Id -ErrorAction SilentlyContinue; if ($p) { [math]::Round($p.WorkingSet64 / 1MB, 1) } else { -1 } } else { -1 }
$res = $st.result
Write-Output ("[stress_nav] rounds={0} calls={1} fail={2} navAvg={3:N1}ms navP50={4:N1}ms navP95={5:N1}ms navMax={6:N1}ms total={7:N1}s" -f $Rounds, $count, $fail, ($lat | Measure-Object -Average).Average, $p50, $p95, ($sorted[-1]), $sw.Elapsed.TotalSeconds)
Write-Output ("[stress_nav] after: itemCount={0} itemIndex={1} dirty={2} revision={3} | sceneLen={4}" -f $res.itemCount, $res.itemIndex, $res.dirty, $res.revision, ($st2.result | ConvertTo-Json -Depth 5 -Compress).Length)
Write-Output ("[stress_nav] core-svc mem: {0} MB -> {1} MB" -f $mem0, $mem1)
if ($fail -eq 0) { Write-Output '[stress_nav] OK'; exit 0 } else { Write-Output '[stress_nav] FAIL'; exit 1 }