param([Parameter(Mandatory)][int]$ApplicationId)
$ErrorActionPreference = 'Stop'

# 在真正的安装目录中核对快捷方式，并直接向运行中的窗口读取两个图标。
# 比较同尺寸 Win32 解码后的像素，避免只验证 EXE 资源却遗漏任务栏回退或颜色偏差。
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PortShuntWindow {
    [DllImport("user32.dll", EntryPoint="SendMessageW")]
    public static extern IntPtr GetIcon(IntPtr window, uint message, UIntPtr slot, IntPtr data);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern IntPtr LoadImage(IntPtr instance, string file, uint type, int cx, int cy, uint flags);
    [DllImport("user32.dll")]
    public static extern bool DestroyIcon(IntPtr icon);
}
'@
$process = Get-Process -Id $ApplicationId
$installedPath = $process.Path
$shortcut = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'PortShunt.lnk'
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
if ($link.TargetPath -ne $process.Path) {throw 'Desktop shortcut does not target the installed application'}
if ($link.IconLocation -and ($link.IconLocation -replace '\s*,\s*0$','') -notin @('', $process.Path)) {throw 'Desktop shortcut uses a different icon'}
$ico = (Resolve-Path 'icons/icon.ico').Path
foreach ($slot in @(0,1)) {
    $handle = [PortShuntWindow]::GetIcon($process.MainWindowHandle, 0x7F, [UIntPtr]$slot, [IntPtr]::Zero)
    if (!$handle.ToInt64()) {throw "Missing WM_GETICON slot $slot"}
    $actual = [Drawing.Icon]::FromHandle($handle).ToBitmap()
    $expectedIcon = [PortShuntWindow]::LoadImage([IntPtr]::Zero, $ico, 1, $actual.Width, $actual.Height, 0x10)
    try {
        $expected = [Drawing.Icon]::FromHandle($expectedIcon).ToBitmap()
        for ($y = 0; $y -lt $actual.Height; $y++) {
            for ($x = 0; $x -lt $actual.Width; $x++) {
                if ($actual.GetPixel($x,$y).ToArgb() -ne $expected.GetPixel($x,$y).ToArgb()) {throw "Window icon mismatch at $x,$y"}
            }
        }
        Write-Host "Matched desktop ICO to WM_GETICON slot $slot at $($actual.Width)px"
    } finally {
        $actual.Dispose()
        if ($expected) { $expected.Dispose() }
        # 窗口句柄由应用拥有。测试只销毁从本机 ICO 文件加载的副本。
        [void][PortShuntWindow]::DestroyIcon($expectedIcon)
    }
}
# 在临时 Windows runner 上操作已安装的程序。回环请求显式绕过系统代理，避免测试被自身接管。
$origin = 'http://127.0.0.1:23456'
$headers = @{ Origin=$origin; 'X-PortShunt-UI'='1' }
function Invoke-PortShuntPost([string]$Path, [object]$Payload = @{}) {
    Invoke-RestMethod -Uri "$origin/$Path" -Method Post -Headers $headers -NoProxy -ContentType 'application/json' -Body (ConvertTo-Json -InputObject $Payload -Compress) -TimeoutSec 12
}
function Get-PortShuntState {
    Invoke-RestMethod -Uri "$origin/api/state" -NoProxy -TimeoutSec 8
}
# 在临时主机注册系统热键，验证冲突不会覆盖已有操作，最后释放组合键。
$key = 'Ctrl+Alt+Shift+J'
try {
    $registered = Invoke-PortShuntPost 'api/shortcuts' @{action='open';binding=$key}
    if ($registered.bindings.open -ne $key -or $registered.unavailable.Count) {throw 'Shortcut registration failed'}
    $rejected = $false
    try { Invoke-PortShuntPost 'api/shortcuts' @{action='tun';binding='Shift+Ctrl+Alt+J'} | Out-Null }
    catch { $rejected = [int]$_.Exception.Response.StatusCode -eq 400 }
    $current = Invoke-PortShuntPost 'api/shortcuts'
    if (!$rejected -or $current.bindings.open -ne $key -or $current.bindings.tun) {throw 'Duplicate shortcut accepted'}
    $changed = Invoke-PortShuntPost 'api/shortcuts' @{action='open';binding='Ctrl+Alt+Shift+K'}
    if ($changed.bindings.open -ne 'Ctrl+Alt+Shift+K') {throw 'Shortcut rebind failed'}
} finally {
    $cleared = Invoke-PortShuntPost 'api/shortcuts' @{action='open';binding=$null}
    if ($cleared.bindings.open) {throw 'Shortcut still active'}
}
Write-Host 'Native global shortcut registration, conflict, rebind and clear passed'
# 运行安装包中的真实网卡枚举和订阅删除，不要求 CI 机器接入指定局域网。
$lan = Invoke-RestMethod -Uri "$origin/api/lan" -NoProxy -TimeoutSec 8
foreach ($entry in $lan) {
    $ip = [ipaddress]::Parse($entry.ip)
    if ($ip.AddressFamily -ne 'InterNetwork' -or [ipaddress]::IsLoopback($ip)) {throw 'Invalid LAN address'}
}
$testSub = Invoke-PortShuntPost 'api/subscriptions/local' @{name='Remove fixture';text="proxies:`n  - {name: Local, type: http, server: 127.0.0.1, port: 9898}"}
if (!$testSub.id -or $testSub.imported -ne 1) {throw 'Local subscription import failed'}
$removed = Invoke-PortShuntPost 'api/subscriptions/delete' @{id=$testSub.id}
$clean = Get-PortShuntState
if (!$removed.deleted -or $testSub.id -in $clean.subscriptions.id -or $testSub.id -in $clean.nodes.subscriptionId) {throw 'Subscription deletion failed'}
Write-Host 'LAN addresses and subscription deletion passed'
# 等待 WebView 初始化，再通过自绘按钮使用的原生动作执行最大化、还原和全屏。
Start-Sleep -Seconds 3
foreach ($action in @('maximize','fullscreen')) {
    $field = if ($action -eq 'maximize') { 'maximized' } else { 'fullscreen' }
    $before = (Invoke-PortShuntPost 'window?status').$field
    foreach ($target in @((!$before),$before)) {
        Invoke-PortShuntPost "window?$action" | Out-Null
        Start-Sleep -Milliseconds 800
        $status = Invoke-PortShuntPost 'window?status'
        if ($status.$field -ne $target) {throw "Window $field did not become $target"}
    }
}
Write-Host 'Native maximize / restore / fullscreen passed'
# 在一次性测试机上读回实际登录项，验证桌面接口和系统注册都成功，并还原初始状态。
$loginBefore = (Invoke-PortShuntPost 'api/autostart').enabled
try {
    $loginAfter = (Invoke-PortShuntPost 'api/autostart' @{enable=(!$loginBefore)}).enabled
    if ($loginAfter -eq $loginBefore) { throw 'Login item did not change' }
} finally {
    $restored = (Invoke-PortShuntPost 'api/autostart' @{enable=$loginBefore}).enabled
    if ($restored -ne $loginBefore) { throw 'Login item was not restored' }
}
Write-Host 'Windows startup registration and restore passed'
# 隔离的 runner 只切换直连，不访问外部代理节点。即使断言失败也先尝试恢复系统设置。
$settings = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
$before = Get-ItemProperty $settings
try {
    if ((Get-PortShuntState).settings.restoreSystemProxy) { throw 'Proxy restore must be opt-in' }
    Invoke-PortShuntPost 'api/system-proxy' @{action='mode';mode='direct'} | Out-Null
    Invoke-PortShuntPost 'api/system-proxy' @{action='enable'} | Out-Null
    $state = Get-PortShuntState
    # 对照托管设置、实际监听器和 WinINet，禁止构建回退到随机端口或意外共享。
    if ($state.settings.systemPort -ne 7890 -or $state.systemProxy.port -ne 7890 -or $state.systemEntry.port -ne 7890 -or $state.systemEntry.lanIp) { throw 'Unexpected system proxy port or LAN exposure' }
    $live = Invoke-PortShuntPost 'api/monitor' @{action='list';scope='system'}
    if (!$live.active) { throw 'System monitor failed' }
    $ready = Invoke-PortShuntPost 'api/cores/restart' @{scope='system'}
    $newState = Get-PortShuntState
    if (!$ready.restarted -or $newState.systemProxy.port -ne $state.systemProxy.port -or $newState.running) { throw 'Restart changed public listener' }
    $current = Get-ItemProperty $settings
    if ($state.running -or $state.systemProxy.message -or !$state.systemProxy.port -or $current.ProxyEnable -ne 1 -or $current.ProxyServer -ne "127.0.0.1:$($state.systemProxy.port)") {throw 'WinINet was not set to the independent listener'}
    # 通过标题栏的真实关闭入口验证默认行为。窗口消失后继续读取状态并连接原有代理端口，
    # 防止“只是最小化”或“主程序仍在但内核停了”也能通过测试。
    if (!$state.settings.hideOnClose -or !(Invoke-PortShuntPost 'window?status').visible) { throw 'Expected a visible window with background mode on' }
    Invoke-PortShuntPost 'window?close' | Out-Null
    for ($i = 0; $i -lt 25; $i++) {
        Start-Sleep -Milliseconds 200
        if (!(Invoke-PortShuntPost 'window?status').visible) { break }
    }
    if ($i -eq 25) { throw 'Window stayed visible after close' }
    $background = Get-PortShuntState
    if ($background.systemProxy.port -ne $state.systemProxy.port -or $background.systemProxy.message) { throw 'Closing the window stopped the proxy' }
    $client = [Net.Sockets.TcpClient]::new()
    try {
        $client.Connect('127.0.0.1', [int]$background.systemProxy.port)
        $stream = $client.GetStream()
        $stream.ReadTimeout = 4000
        $stream.Write([byte[]](5,1,0), 0, 3)
        if ($stream.ReadByte() -ne 5 -or $stream.ReadByte() -ne 0) { throw 'SOCKS handshake failed in background' }
    } finally { $client.Dispose() }
    Write-Host 'Title bar close hid the window and preserved the live SOCKS listener'
} finally {
    Invoke-PortShuntPost 'api/system-proxy' @{action='disable'} | Out-Null
}
$after = Get-ItemProperty $settings
if ([int]$before.ProxyEnable -ne [int]$after.ProxyEnable -or [string]$before.ProxyServer -ne [string]$after.ProxyServer -or [string]$before.ProxyOverride -ne [string]$after.ProxyOverride) {throw 'Original Windows settings were not restored'}
Write-Host 'Windows system proxy enable / restore passed without any selected ports'
# 已安装程序正常退出后必须先归还 WinINet，再启动时才可重新接管。测试只使用
# 一次性 runner 上的直连模式，保持登录项原样，并检查主动关闭会清除恢复记录。
Invoke-PortShuntPost 'api/settings/hide-on-close' $false | Out-Null
if ((Get-PortShuntState).settings.hideOnClose) { throw 'Background preference was not disabled' }
Invoke-PortShuntPost 'api/system-proxy' @{action='enable'} | Out-Null
try {
    Invoke-PortShuntPost 'api/settings/restore-system-proxy' $true | Out-Null
    foreach ($expectedOn in @($true,$false)) {
        Invoke-PortShuntPost 'window?close' | Out-Null
        if (!$process.WaitForExit(12000)) { throw 'Application did not exit cleanly' }
        $returned = Get-ItemProperty $settings
        if ([int]$before.ProxyEnable -ne [int]$returned.ProxyEnable -or [string]$before.ProxyServer -ne [string]$returned.ProxyServer) { throw 'Exit did not return WinINet to its previous owner' }
        $process = Start-Process -FilePath $installedPath -PassThru
        for ($i = 0; $i -lt 60; $i++) {
            Start-Sleep -Milliseconds 500
            if ($process.HasExited) { throw 'Startup restore test exited' }
            try {
                $state = Get-PortShuntState
                if ((Invoke-PortShuntPost 'window?status').visible -and ([bool]$state.systemProxy.nodeId -eq $expectedOn)) { break }
            } catch { continue }
        }
        if ($i -eq 60 -or !$state.settings.restoreSystemProxy -or $state.tun.enabled -or $state.running -or $state.systemEntry.lanIp) { throw 'Unexpected proxy restore state' }
        if ((Invoke-PortShuntPost 'api/autostart').enabled -ne $loginBefore) { throw 'Restoring the proxy changed login registration' }
        if ($expectedOn) {
            $active = Get-ItemProperty $settings
            if ($active.ProxyEnable -ne 1 -or $active.ProxyServer -ne '127.0.0.1:7890' -or $state.systemProxy.message) { throw 'Proxy not restored in WinINet' }
            Invoke-PortShuntPost 'api/system-proxy' @{action='disable'} | Out-Null
        } elseif ($state.systemEntry) { throw 'Manual disable did not survive restart' }
    }
    Write-Host 'Installed app restored only the system proxy and respected manual disable on the next launch'
} finally {
    if (!$process.HasExited) {
        Invoke-PortShuntPost 'api/system-proxy' @{action='disable'} | Out-Null
        Invoke-PortShuntPost 'api/settings/restore-system-proxy' $false | Out-Null
        Invoke-PortShuntPost 'window?close' | Out-Null
        if (!$process.WaitForExit(12000)) { throw 'Final shutdown failed' }
    }
}
