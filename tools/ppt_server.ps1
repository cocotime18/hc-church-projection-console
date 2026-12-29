$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -Namespace PptWin -Name Native -MemberDefinition @'
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr hWnd, System.Text.StringBuilder lpClassName, int nMaxCount);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
'@

$global:PptApp = $null
$global:PptPres = $null
$global:PptShow = $null
$global:PptProvider = ''
$global:PptName = ''
$global:PptTotal = 0
$global:PptPlaying = $false
$global:PptPid = 0   # 本宿主拉起的 wpp 进程号（结束放映用；见 Stop-PptHard）

function Release-Com($obj) {
  if ($null -ne $obj) {
    try { [System.Runtime.InteropServices.Marshal]::ReleaseComObject($obj) | Out-Null } catch {}
  }
}

# WPS 的 COM 进程有时会卡成没有窗口的僵尸（PowerPoint.Application 被 WPS 接管后
# 只 Release 不 Quit 就会留下），下一次 KWPP.Application 会直接 RPC_E_CALL_REJECTED。
# 只清理没有主窗口的 wpp，不动用户正在编辑的 WPS 文档。
function Clear-StaleWpp {
  try {
    Get-Process -Name wpp -ErrorAction SilentlyContinue |
      Where-Object { $_.MainWindowHandle -eq 0 } |
      ForEach-Object {
        try { Stop-Process -Id $_.Id -Force -ErrorAction Stop } catch {}
      }
  } catch {}
}

function Get-PptProvider {
  if ($global:PptProvider) { return $global:PptProvider }
  if ($null -eq $global:PptApp) { return '' }
  $path = ''
  try { $path = [string]$global:PptApp.Path } catch {}
  if ($path -match 'Kingsoft|WPS') { $global:PptProvider = 'WPS 演示' }
  elseif ($path) { $global:PptProvider = 'PowerPoint' }
  else { $global:PptProvider = 'PowerPoint/WPS' }
  return $global:PptProvider
}

function New-PptApp {
  if ($null -ne $global:PptApp) { return }
  # WPS 优先：PowerPoint.Application 在这台机器上被 WPS 接管，先创建它只会
  # 额外拉起一个 WPS 进程，紧接着再建 KWPP.Application 就容易 RPC_E_CALL_REJECTED。
  Clear-StaleWpp
  $errs = @()
  foreach ($prog in @('KWPP.Application', 'PowerPoint.Application')) {
    $skipProg = $false
    for ($attempt = 1; $attempt -le 5; $attempt++) {
      $app = $null
      $beforePids = @(Get-Process -Name wpp -ErrorAction SilentlyContinue | ForEach-Object { [int]$_.Id })
      try {
        $app = New-Object -ComObject $prog
        $appPath = ''
        try { $appPath = [string]$app.Path } catch {}
        if ($prog -eq 'PowerPoint.Application' -and $appPath -match 'Kingsoft|WPS') {
          $errs += 'PowerPoint.Application 实际指向 WPS，改用 WPS 放映接口'
          try { $app.Quit() } catch {}
          Release-Com $app
          $global:PptApp = $null
          $skipProg = $true
          break
        }
        $global:PptApp = $app
        $global:PptPid = 0
        try {
          $newWpp = @(Get-Process -Name wpp -ErrorAction SilentlyContinue | Where-Object { $beforePids -notcontains [int]$_.Id })
          if ($newWpp.Count -gt 0) { $global:PptPid = [int]$newWpp[0].Id }
        } catch {}
        Get-PptProvider | Out-Null
        try { $app.Visible = 0 } catch {}
        return
      } catch {
        $errs += ($prog + ' 第' + $attempt + '次: ' + $_.Exception.Message)
        try { if ($null -ne $app) { $app.Quit() } } catch {}
        Release-Com $app
        $global:PptApp = $null
        if ($prog -eq 'KWPP.Application') { Clear-StaleWpp }
        Start-Sleep -Milliseconds 600
      }
    }
    if ($skipProg) { continue }
  }
  throw ('没有找到可用的 PowerPoint 或 WPS 演示。' + ($errs -join '；'))
}

function Close-PptApp {
  try { if ($null -ne $global:PptApp) { $global:PptApp.Quit() } } catch {}
  Release-Com $global:PptApp
  $global:PptApp = $null
}

# [v1.1] 结束放映：实测 WPS 10.8 放映中调 Pres.Close()/App.Quit() 会一直堵（>120s 不回），
# 6.3 原脚本的 Send-PptEscape + Close-Show -SkipExit + Close-PptApp 在本机 end/stop 必超时。
# 改为直接结束本次宿主自己拉起的 wpp 自动化进程（$global:PptPid，只认自己起的那个）。
function Stop-PptHard {
  $procId = 0
  try {
    if ($null -ne $global:PptShow) {
      $h = [int64]$global:PptShow.HWND
      if ($h -ne 0) { [void][PptWin.Native]::GetWindowThreadProcessId([IntPtr]$h, [ref]$procId) }
    }
  } catch {}
  if ($procId -le 0) { $procId = [int]$global:PptPid }
  if ($procId -gt 0) {
    try { Stop-Process -Id $procId -Force -ErrorAction Stop } catch {}
    Start-Sleep -Milliseconds 200
  }
  Release-Com $global:PptShow
  Release-Com $global:PptPres
  Release-Com $global:PptApp
  $global:PptShow = $null
  $global:PptPres = $null
  $global:PptApp = $null
  $global:PptPid = 0
  $global:PptPlaying = $false
  $global:PptName = ''
  $global:PptTotal = 0
}

function Close-Show([switch]$SkipExit) {
  if (-not $SkipExit) {
    try { if ($null -ne $global:PptShow) { $global:PptShow.View.Exit() } } catch {}
  }
  try { if ($null -ne $global:PptPres) { $global:PptPres.Close() } } catch {}
  Release-Com $global:PptShow
  Release-Com $global:PptPres
  $global:PptShow = $null
  $global:PptPres = $null
  $global:PptPlaying = $false
  $global:PptName = ''
  $global:PptTotal = 0
}

# WPS 的 View.Exit()/Pres.Close() 在放映窗被 SetWindowPos 挪到副屏后会卡住；
# 先给放映窗发 Esc（让它自己退出放映态），后面的 Close/Quit 就不会堵。
function Send-PptEscape {
  try {
    if ($null -eq $global:PptShow) { return }
    $hwnd = [int64]$global:PptShow.HWND
    if ($hwnd -eq 0) { return }
    [PptWin.Native]::SetForegroundWindow([IntPtr]$hwnd) | Out-Null
    Start-Sleep -Milliseconds 250
    $shell = New-Object -ComObject WScript.Shell
    $shell.SendKeys('{ESC}')
  } catch {}
}

function Get-PptState {
  $pos = 0
  $state = 0
  $playing = $false
  if ($null -ne $global:PptShow) {
    try {
      $pos = [int]$global:PptShow.View.CurrentShowPosition
      $state = [int]$global:PptShow.View.State
      $playing = ($state -eq 1)
    } catch {
      $playing = $false
    }
  }
  $global:PptPlaying = $playing
  return [ordered]@{
    provider = (Get-PptProvider)
    name = $global:PptName
    total = $global:PptTotal
    position = $pos
    state = $state
    playing = $playing
  }
}

function Test-PptShowHwnd([int64]$hwnd) {
  if ($hwnd -eq 0) { return $false }
  $procId = [uint32]0
  try { [void][PptWin.Native]::GetWindowThreadProcessId([IntPtr]$hwnd, [ref]$procId) } catch { return $false }
  if ($procId -eq 0) { return $false }
  $p = Get-Process -Id $procId -ErrorAction SilentlyContinue
  if (-not $p -or $p.ProcessName -notmatch '^(wpp|wps|powerpnt)$') { return $false }
  $sb = New-Object System.Text.StringBuilder 256
  try { [void][PptWin.Native]::GetClassName([IntPtr]$hwnd, $sb, 256) } catch { return $false }
  $cls = $sb.ToString()
  # WPS 编辑器是 PP11FrameClass；放映窗是 QWidget。不能把编辑器当放映窗挪。
  if ($cls -eq 'PP11FrameClass') { return $false }
  return ($cls -match '^(QWidget|screenClass|pptview|OfficeWindow)$')
}

# 取 WPS/PowerPoint 自己的放映窗句柄。SlideShowWindow.HWND 在 WPS 里经常是 0 或编辑器，
# 绝不能用 GetForegroundWindow() 顶替——点“PPT 播放”时前台是控制台，会把控制台搬到副屏。
function Get-PptHwnd {
  $hwnd = 0
  try { $hwnd = [int64]$global:PptShow.HWND } catch {}
  if (Test-PptShowHwnd $hwnd) { return $hwnd }

  $fallback = 0
  foreach ($p in (Get-Process -Name wpp,wps,powerpnt -ErrorAction SilentlyContinue)) {
    $h = [int64]$p.MainWindowHandle
    if (-not (Test-PptShowHwnd $h)) { continue }
    if ($p.MainWindowTitle -match '幻灯片放映|Slide Show') { return $h }
    if ($fallback -eq 0) { $fallback = $h }
  }
  return $fallback
}

function Start-PptShow($argsObj) {
  $path = [string]$argsObj.path
  if (-not $path -or -not (Test-Path -LiteralPath $path)) { throw 'PPT 文件不存在：' + $path }
  if ($null -ne $global:PptShow -or $null -ne $global:PptApp) { Stop-PptHard }
  Start-Sleep -Milliseconds 450
  New-PptApp
  $global:PptName = [System.IO.Path]::GetFileName($path)
  try {
    $global:PptPres = $global:PptApp.Presentations.Open($path, $true, $false, $false)
  } catch {
    throw ('重新打开演示失败：' + $_.Exception.Message)
  }
  if ($null -eq $global:PptPres) { throw '重新打开演示失败：WPS 返回了空演示对象。' }
  $global:PptTotal = [int]$global:PptPres.Slides.Count
  $settings = $global:PptPres.SlideShowSettings
  if ((Get-PptProvider) -match 'WPS') {
    try { $settings.ShowType = 2 } catch { try { $settings.ShowType = 1 } catch {} }
  } else {
    try { $settings.ShowType = 1 } catch {}
  }
  if ($argsObj.startAt -and [int]$argsObj.startAt -gt 1) {
    $settings.StartingSlide = [int]$argsObj.startAt
  }
  try { $show = $settings.Run() } catch { throw ('启动幻灯片放映失败：' + $_.Exception.Message) }
  if ($null -eq $show) { try { $show = $global:PptApp.SlideShowWindows.Item(1) } catch {} }
  if ($null -eq $show) { throw 'PPT 已打开，但没有启动幻灯片放映。' }
  $global:PptShow = $show
  Start-Sleep -Milliseconds 350
  $target = $argsObj.target
  if ($null -ne $target) {
    try {
      $global:PptShow.Left = [int]$target.left
      $global:PptShow.Top = [int]$target.top
      $global:PptShow.Width = [int]$target.width
      $global:PptShow.Height = [int]$target.height
    } catch {}
    try {
      $hwnd = Get-PptHwnd
      if ($hwnd -ne 0) {
        # COM 的 Left/Top/Width/Height 是 point；SetWindowPos 必须用物理像素。
        $phys = $target.physical
        if ($null -eq $phys) { $phys = $target }
        # 不要用 HWND_TOPMOST：PPT 会压在控制台上，控制台点不到；
        # HWND_TOP 只保证放映窗在普通窗口之上，控制台仍可切到前台。
        [PptWin.Native]::SetWindowPos([IntPtr]$hwnd, [IntPtr]::Zero, [int]$phys.left, [int]$phys.top, [int]$phys.width, [int]$phys.height, 0x40) | Out-Null
        # 不抢前台：点“PPT 播放”后控制台继续保持焦点，用户可继续操作控制台；
        # 放映窗已经在副屏最上层，不需要 SetForegroundWindow。
      }
    } catch {}
  }
  Start-Sleep -Milliseconds 150
  return (Get-PptState)
}

function Stop-PptShow {
  $name = $global:PptName
  $total = $global:PptTotal
  $provider = (Get-PptProvider)
  Stop-PptHard
  $global:PptName = $name
  $global:PptTotal = $total
  $global:PptProvider = $provider
  return (Get-PptState)
}

function Invoke-ShowAction($action) {
  if ($null -eq $global:PptShow) { throw '现在没有正在播放的 PPT。' }
  $view = $global:PptShow.View
  if ($action -eq 'next') { $view.Next() }
  elseif ($action -eq 'prev') { $view.Previous() }
  elseif ($action -eq 'end') {
    $name = $global:PptName
    $total = $global:PptTotal
    $provider = (Get-PptProvider)
    Stop-PptHard
    $global:PptName = $name
    $global:PptTotal = $total
    $global:PptProvider = $provider
    return (Get-PptState)
  }
  else { throw '未知操作：' + $action }
  Start-Sleep -Milliseconds 180
  return (Get-PptState)
}

function Send-Response($id, $ok, $data, $errorText) {
  $obj = [ordered]@{ id = $id; ok = [bool]$ok }
  if ($ok) { $obj.data = $data } else { $obj.error = [string]$errorText }
  $json = $obj | ConvertTo-Json -Compress -Depth 10
  [Console]::Out.WriteLine($json)
  [Console]::Out.Flush()
}

$line = [Console]::In.ReadLine()
while ($null -ne $line) {
  if ($line.Trim()) {
    $req = $null
    try {
      $req = $line | ConvertFrom-Json
      $id = $req.id
      $argsObj = $req.args
      switch ([string]$req.cmd) {
        'start' { Send-Response $id $true (Start-PptShow $argsObj) '' }
        'state' { Send-Response $id $true (Get-PptState) '' }
        'next' { Send-Response $id $true (Invoke-ShowAction 'next') '' }
        'prev' { Send-Response $id $true (Invoke-ShowAction 'prev') '' }
        'end' { Send-Response $id $true (Invoke-ShowAction 'end') '' }
        'stop' { Send-Response $id $true (Stop-PptShow) '' }
        'quit' {
          try { Stop-PptHard } catch {}
          Send-Response $id $true @{ ok = $true } ''
          return
        }
        default { throw '未知命令：' + [string]$req.cmd }
      }
    } catch {
      $idOut = 0
      try { $idOut = $req.id } catch {}
      Send-Response $idOut $false $null $_.Exception.Message
    }
  }
  $line = [Console]::In.ReadLine()
}

try { Stop-PptHard } catch {}
Release-Com $global:PptApp
