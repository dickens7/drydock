param([switch]$ValidateOnly)
$ErrorActionPreference = 'Stop'
$project = $PSScriptRoot
$pending = Join-Path $project 'target\pending-update'
$receiptPath = Join-Path $pending 'update.json'
if (-not (Test-Path -LiteralPath $receiptPath -PathType Leaf)) { return }
# Serialize concurrent launcher attempts. Never replace a build twice.
$lockPath = Join-Path $pending 'apply.lock'
$lock = [System.IO.File]::Open($lockPath, [System.IO.FileMode]::OpenOrCreate, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
try {
if (-not (Test-Path -LiteralPath $receiptPath -PathType Leaf)) { return }
$receipt = Get-Content -LiteralPath $receiptPath -Raw -Encoding UTF8 | ConvertFrom-Json
$names = @('drydock.exe', 'drydock-helper.exe')
# Receipts from Workspace 06 have no collaboration service.
if ($receipt.files.PSObject.Properties.Name -contains 'freesyncd.exe') { $names += 'freesyncd.exe' }
foreach ($name in $names) {
    $source = Join-Path $pending $name
    $expected = $receipt.files.$name
    if (-not ($expected -match '^[a-fA-F0-9]{64}$')) { throw "Invalid build receipt: $name" }
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "Incomplete pending build: $name" }
    if ((Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash -ne $expected) { throw "Pending build checksum mismatch: $name" }
}
if ($ValidateOnly) { Write-Output 'Pending build checksums verified; no files replaced.'; return }
# Do not terminate a UI or helper process, including isolated previews.
$running = @(Get-CimInstance Win32_Process -Filter "Name LIKE 'drydock%.exe'" | Where-Object { $_.Name -ne 'drydock-pack.exe' })
if ($running.Count -gt 0) { throw 'Drydock is still running. Exit it from the system tray before applying the prepared build.' }
$destination = Join-Path $project 'target\debug'
if ($names -contains 'freesyncd.exe') {
    $liveService = Join-Path $destination 'freesyncd.exe'
    $runningService = Get-CimInstance Win32_Process -Filter "Name = 'freesyncd.exe'" | Where-Object { $_.ExecutablePath -eq $liveService }
    if ($runningService) { throw 'FreeSync is still running from this folder. Pause sharing and exit the old service before updating.' }
}
New-Item -ItemType Directory -Force -Path $destination | Out-Null
$backup = Join-Path $project ('target\update-backups\' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $backup -Force | Out-Null
$moved = @()
$installed = @()
try {
    # Prepare all files on the destination volume before replacing any binary.
    foreach ($name in $names) {
        $incoming = Join-Path $destination ($name + '.incoming')
        Copy-Item -LiteralPath (Join-Path $pending $name) -Destination $incoming -Force
        if ((Get-FileHash -LiteralPath $incoming -Algorithm SHA256).Hash -ne $receipt.files.$name) { throw "Prepared file checksum mismatch: $name" }
    }
    foreach ($name in $names) {
        $live = Join-Path $destination $name
        if (Test-Path -LiteralPath $live) {
            Move-Item -LiteralPath $live -Destination (Join-Path $backup $name)
            $moved += $name
        }
        Move-Item -LiteralPath (Join-Path $destination ($name + '.incoming')) -Destination $live
        $installed += $name
    }
    # Retain old binaries for recovery. No application data or configuration is touched.
    Move-Item -LiteralPath $receiptPath -Destination (Join-Path $backup 'applied-update.json')
} catch {
    $original = $_
    foreach ($name in $installed) { Remove-Item -LiteralPath (Join-Path $destination $name) -Force -ErrorAction SilentlyContinue }
    foreach ($name in $moved) {
        try { Move-Item -LiteralPath (Join-Path $backup $name) -Destination (Join-Path $destination $name) -Force }
        catch { throw "Build replacement and rollback failed. Previous files remain at $backup. $original $_" }
    }
    throw $original
}

} finally { $lock.Dispose() }
