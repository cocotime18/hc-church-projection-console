# W9：WebView2 Runtime 检测（v1.1 控制台界面是 Tauri 2 + WebView2；Win11 自带，Win10 可能要装）
# 用法：pwsh -NoProfile -File scripts\ensure-webview2.ps1 [-Install] [-Simulate]
#   退出码 0 = 已安装；1 = 没装（-Install 时会同时打开微软 Evergreen Bootstrapper 下载页）
#   -Simulate：假装没装（用来验证缺失提示文案，不真的开链接）
param([switch]$Install, [switch]$Simulate)
$keys = @(
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
    'HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
    'HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
)
$ver = ''
foreach ($k in $keys) {
    try {
        $v = (Get-ItemProperty -Path $k -ErrorAction Stop).pv
        if ($v -and $v -ne '0.0.0.0') { $ver = $v; break }
    } catch {}
}
if ($ver -and -not $Simulate) {
    Write-Host "[webview2] 已安装 WebView2 Runtime $ver"
    exit 0
}
$url = 'https://go.microsoft.com/fwlink/p/?LinkId=2124703'
Write-Host '[webview2] 没找到 WebView2 Runtime —— v1.1 控制台界面（Tauri 2）需要它才能显示。'
Write-Host "[webview2] 下载安装（微软 Evergreen Bootstrapper）：$url"
Write-Host '[webview2] 装完再启动即可（控制台数据不受影响）。'
if ($Install) { Start-Process $url }
exit 1