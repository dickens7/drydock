param([switch]$Pack)
$ErrorActionPreference = 'Stop'
$project = $PSScriptRoot
$binary = Join-Path $project 'target\debug\drydock.exe'
$helper = Join-Path $project 'target\debug\drydock-helper.exe'
function Show-Notice([string]$Text) {
    Add-Type -AssemblyName System.Windows.Forms
    [System.Windows.Forms.MessageBox]::Show($Text, 'Drydock / WORKSPACE 05.2', 'OK', 'Information') | Out-Null
}
# A prepared development build is applied only after all Drydock processes exit.
if (Test-Path -LiteralPath (Join-Path $project 'target\pending-update\update.json') -PathType Leaf) {
    try { & (Join-Path $project 'Apply-DrydockUpdate.ps1') }
    catch {
        Show-Notice ("修复版本尚未替换。请先从系统托盘退出 Drydock，再重新打开此启动入口。没有强制关闭任何进程。`r`n`r`n详细原因：" + $_.Exception.Message)
        exit 3
    }
}
if (-not (Test-Path -LiteralPath $binary -PathType Leaf) -or -not (Test-Path -LiteralPath $helper -PathType Leaf)) {
    Show-Notice '主程序或安装辅助程序不完整。请在项目目录运行 cargo build -p drydock-ui -p drydock-helper --offline。两个程序必须位于同一目录。'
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
