# P8-1 第二刀：本地 API 7780 冒烟（旧版 api_smoke.ps1 的最小版）
# 用法：pwsh -NoProfile -File scripts\api_smoke.ps1 [-Port 7780]
# 读 data\api.json 找端口（或 -Port 指定），逐条打 /api/ping /api/help /api/call，全过退出 0。
param([int]$Port = 0)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if ($Port -le 0) {
    $aj = Join-Path $root 'data\api.json'
    if (-not (Test-Path -LiteralPath $aj)) { Write-Host "[api_smoke] 找不到 data\api.json（服务没起？）"; exit 2 }
    $Port = [int](Get-Content -LiteralPath $aj -Raw -Encoding UTF8 | ConvertFrom-Json).port
}
$base = "http://127.0.0.1:$Port"
$script:fail = 0
$script:pass = 0
function Get-Json([string]$path) {
    (Invoke-WebRequest -Uri ($base + $path) -UseBasicParsing -TimeoutSec 5).Content | ConvertFrom-Json
}
function Call([string]$fn, $a = @{}) {
    $body = @{ fn = $fn; args = $a } | ConvertTo-Json -Depth 12 -Compress
    (Invoke-WebRequest -Uri ($base + '/api/call') -Method Post -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body)) -UseBasicParsing -TimeoutSec 8).Content | ConvertFrom-Json
}
function Check([string]$name, [bool]$ok, [string]$info = '') {
    if ($ok) { $script:pass++; Write-Host ("  PASS  " + $name) }
    else { $script:fail++; Write-Host ("  FAIL  " + $name + $(if ($info) { "  -> $info" } else { '' })) }
}

Write-Host "[api_smoke] $base"
$p = Get-Json '/api/ping'
Check 'ping ok + app/api/items' ($p.ok -eq $true -and $p.data.app -eq 'pc-console' -and $p.port -eq $Port) ($p | ConvertTo-Json -Compress -Depth 4)
$h = Get-Json '/api/help'
Check 'help 83 个旧函数名' ($h.ok -eq $true -and @($h.data.commands).Count -eq 83) "count=$(@($h.data.commands).Count)"
$s = Get-Json '/api/state'
Check 'state 转发 core' ($s.ok -eq $true -and $null -ne $s.data) ("ok=" + $s.ok + ' err=' + $s.error)
$r = Call 'plan.list'
Check 'plan.list 数组' ($r.ok -eq $true -and @($r.data).Count -ge 1) "count=$(@($r.data).Count)"
$r = Call 'plan.get' @{ i = 0 }
Check 'plan.get i=0' ($r.ok -eq $true -and $r.data.i -eq 0 -and $null -ne $r.data.item)
$r = Call 'plan.revision'
Check 'plan.revision 摘要' ($r.ok -eq $true -and $null -ne $r.data.items)
$r = Call 'notice.get'
Check 'notice.get {notice,on}' ($r.ok -eq $true -and ($null -ne $r.data.PSObject.Properties['on']))
$r = Call 'settings.get'
Check 'settings.get 对象' ($r.ok -eq $true -and $null -ne $r.data)
$r = Call 'page.state'
Check 'page.state 当前页' ($r.ok -eq $true -and $null -ne $r.data.i -and $null -ne $r.data.pages)
$r = Call 'page.list'
Check 'page.list 数组' ($r.ok -eq $true -and @($r.data).Count -ge 1)
$r = Call 'songs.tree'
Check 'songs.tree builtin' ($r.ok -eq $true -and $r.data.builtin -ge 1)
$r = Call 'tags.list'
Check 'tags.list' ($r.ok -eq $true)
$r = Call 'session.current'
Check 'session.current {id,name,on}' ($r.ok -eq $true -and $null -ne $r.data.PSObject.Properties['on'])
$r = Call 'dom.css'
Check 'dom.css → E_NOT_SUPPORTED' ($r.ok -eq $false -and $r.code -eq 'E_NOT_SUPPORTED') ("code=" + $r.code)
$r = Call 'home.show'
Check 'home.show → {home:true}' ($r.ok -eq $true -and $r.data.home -eq $true) ("ok=" + $r.ok + ' err=' + $r.error)
$r = Call 'home.hide'
Check 'home.hide → {home:false}' ($r.ok -eq $true -and $r.data.home -eq $false)
$r = Call 'bible.versions'
Check 'bible.versions 清单' ($r.ok -eq $true -and -not [string]::IsNullOrEmpty($r.data.current) -and @($r.data.list).Count -ge 1)
$r = Call 'lib.items' @{ limit = 1 }
Check 'lib.items 素材库' ($r.ok -eq $true -and $r.data.total -ge 1 -and (@($r.data.items).Count -le 1)) ("total=" + $r.data.total + " items=" + @($r.data.items).Count)
$r = Call 'plan.useFilter' @{ use = '' }
Check 'plan.useFilter {filter,showing,total}' ($r.ok -eq $true -and $null -ne $r.data.PSObject.Properties['showing'])
$r = Call 'item.freeEdit' @{ on = $false }
Check 'item.freeEdit off' ($r.ok -eq $true -and $r.data.edit -eq $false)
$r = Call 'session.importPect' @{ path = '' }
Check 'session.importPect 缺 path → E_INVALID' ($r.ok -eq $false -and $r.code -eq 'E_INVALID' -and "$($r.error)" -match 'path') ("code=" + $r.code + ' err=' + $r.error)
$r = Call 'nope.cmd'
Check 'nope.cmd → E_NOT_FOUND' ($r.ok -eq $false -and $r.code -eq 'E_NOT_FOUND') ("code=" + $r.code)

Write-Host ("[api_smoke] " + $(if ($script:fail -eq 0) { 'OK' } else { 'FAIL' }) + " pass=$($script:pass) fail=$($script:fail)")
if ($script:fail -ne 0) { exit 1 }