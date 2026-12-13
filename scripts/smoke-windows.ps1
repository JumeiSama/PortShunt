# 在临时 Windows runner 上操作已安装的程序。回环请求显式绕过系统代理，避免测试被自身接管。
$ErrorActionPreference = 'Stop'
$origin = 'http://127.0.0.1:23456'
$headers = @{ Origin=$origin; 'X-Yunlume-UI'='1' }
function Invoke-YunlumePost([string]$Path, [hashtable]$Payload = @{}) {
    Invoke-RestMethod -Uri "$origin/$Path" -Method Post -Headers $headers -NoProxy -ContentType 'application/json' -Body (ConvertTo-Json -InputObject $Payload -Compress) -TimeoutSec 12
}
function Get-YunlumeState {
    Invoke-RestMethod -Uri "$origin/api/state" -NoProxy -TimeoutSec 8
}
# 等待 WebView 初始化，再通过自绘按钮使用的原生动作执行最大化、还原和全屏。
Start-Sleep -Seconds 3
foreach ($action in @('maximize','fullscreen')) {
    $field = if ($action -eq 'maximize') { 'maximized' } else { 'fullscreen' }
    $before = (Invoke-YunlumePost 'window?status').$field
    foreach ($target in @((!$before),$before)) {
        Invoke-YunlumePost "window?$action" | Out-Null
        Start-Sleep -Milliseconds 800
        $status = Invoke-YunlumePost 'window?status'
        if ($status.$field -ne $target) {throw "Window $field did not become $target"}
    }
}
Write-Host 'Native maximize / restore / fullscreen passed'
# 隔离的 runner 只切换直连，不访问外部代理节点。即使断言失败也先尝试恢复系统设置。
$settings = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
$before = Get-ItemProperty $settings
try {
    Invoke-YunlumePost 'api/system-proxy' @{action='mode';mode='direct'} | Out-Null
    Invoke-YunlumePost 'api/system-proxy' @{action='enable'} | Out-Null
    $state = Get-YunlumeState
    $current = Get-ItemProperty $settings
    if ($state.running -or $state.systemProxy.message -or !$state.systemProxy.port -or $current.ProxyEnable -ne 1 -or $current.ProxyServer -ne "127.0.0.1:$($state.systemProxy.port)") {throw 'WinINet was not set to the independent listener'}
} finally {
    Invoke-YunlumePost 'api/system-proxy' @{action='disable'} | Out-Null
}
$after = Get-ItemProperty $settings
if ([int]$before.ProxyEnable -ne [int]$after.ProxyEnable -or [string]$before.ProxyServer -ne [string]$after.ProxyServer -or [string]$before.ProxyOverride -ne [string]$after.ProxyOverride) {throw 'Original Windows settings were not restored'}
Write-Host 'Windows system proxy enable / restore passed without any selected ports'
Invoke-YunlumePost 'window?minimize' | Out-Null
Start-Sleep -Milliseconds 400
Invoke-YunlumePost 'window?close' | Out-Null
