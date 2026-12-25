param([switch]$Pack)
$ErrorActionPreference = 'Stop'
$project = $PSScriptRoot
$binary = Join-Path $project 'target\debug\drydock.exe'
$helper = Join-Path $project 'target\debug\drydock-helper.exe'
function Show-Notice([string]$Text) {
    Add-Type -AssemblyName System.Windows.Forms
    [System.Windows.Forms.MessageBox]::Show($Text, 'Drydock / WORKSPACE 07', 'OK', 'Information') | Out-Null
}
# A prepared development build is applied only after all Drydock processes exit.
if (Test-Path -LiteralPath (Join-Path $project 'target\pending-update\update.json') -PathType Leaf) {
    try { & (Join-Path $project 'Apply-DrydockUpdate.ps1') }
    catch {
        Show-Notice ("更新尚未完成。请先暂停共享，从托盘退出 Drydock。如旧版 freesyncd.exe 仍在本目录运行，请结束该后台后重试。没有强制关闭任何进程。`r`n`r`n详细原因：" + $_.Exception.Message)
        exit 3
    }
}
if (-not (Test-Path -LiteralPath $binary -PathType Leaf) -or -not (Test-Path -LiteralPath $helper -PathType Leaf)) {
    Show-Notice '主程序或安装辅助程序缺失。请在项目目录运行 cargo build --locked -p drydock-ui -p drydock-helper -p freesyncd 构建工作台及协同服务。'
    exit 1
}
$running = Get-CimInstance Win32_Process -Filter "Name LIKE 'drydock%.exe'" | Where-Object {
    $_.Name -notin @('drydock-helper.exe','drydock-pack.exe') -and $_.CommandLine -notlike '*--ui-preview*'
}
foreach ($process in $running) {
    $outdated = $process.ExecutablePath -ne $binary
    if (-not $outdated -and $process.CreationDate) {
        $outdated = $process.CreationDate -lt (Get-Item -LiteralPath $binary).LastWriteTime
    }
    if ($outdated) {
        Show-Notice ("检测到旧版或其他构建的 Drydock 仍在运行。`r`n`r`n" + $process.ExecutablePath + "`r`nPID: " + $process.ProcessId + "`r`n`r`n请完成当前安装或发布任务，再从系统托盘退出 Drydock，然后重新打开 Start-Drydock.cmd。`r`n`r`n没有强制结束现有程序，也没有改动应用数据。")
        exit 2
    }
}
if ($Pack) { Start-Process -FilePath $binary -WorkingDirectory $project -ArgumentList '--pack' }
else { Start-Process -FilePath $binary -WorkingDirectory $project }
