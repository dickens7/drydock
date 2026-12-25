#Requires -Version 7.0
[CmdletBinding()]
param(
    [string]$Version = $env:DRYDOCK_VERSION,
    [string]$Wix,
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
$work = Join-Path $root ('target/pkg-win-' + [guid]::NewGuid().ToString('N'))
try {
    if (!$Version) {
        $metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
        if ($LASTEXITCODE) { throw 'Unable to read the workspace version' }
        $Version = ($metadata.packages | Where-Object name -eq 'drydock-ui').version
    }
    if ($Version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$' -or
        ([version]$Version).Major -gt 255 -or ([version]$Version).Minor -gt 255 -or
        ([version]$Version).Build -gt 65535) { throw "Invalid MSI version $Version" }

    if (!$SkipBuild) {
        cargo build --locked --release -p drydock-ui -p drydock-helper -p drydock-pack -p freesyncd
        if ($LASTEXITCODE) { throw 'Windows release build failed' }
    }
    if (!$Wix) {
        $tools = Join-Path $root 'target/tools/wix-5.0.2'
        $Wix = Join-Path $tools 'wix.exe'
        if (!(Test-Path -LiteralPath $Wix)) {
            dotnet tool install --tool-path $tools wix --version 5.0.2 --source https://api.nuget.org/v3/index.json
            if ($LASTEXITCODE) { throw 'WiX tool restore failed' }
        }
    }
    $name = 'drydock-windows-x86_64'
    $out = Join-Path $root 'target/packages/windows-x86_64'
    $payload = Join-Path $work 'payload'
    $msi = Join-Path $work "$name.msi"
    $zip = Join-Path $work "$name.zip"
    New-Item -ItemType Directory -Path $payload,$out -Force | Out-Null

    # Always use an empty payload. In particular, dist/bundle may contain portable.txt.
    foreach ($exe in 'drydock.exe','drydock-helper.exe','drydock-pack.exe','freesyncd.exe') {
        Copy-Item -LiteralPath "target/release/$exe" -Destination $payload
    }
    Copy-Item -LiteralPath 'README.md','LICENSE','docs/FREESYNC.md' -Destination $payload
    Copy-Item -LiteralPath 'vendor/freesync/LICENSE' -Destination (Join-Path $payload 'LICENSE-FreeSync.txt')
    Compress-Archive -Path "$payload/*" -DestinationPath $zip
    & $Wix build 'packaging/windows/Drydock.wxs' -arch x64 -d "Version=$Version" -d "Payload=$payload" -d "AppIcon=$root/assets/drydock.ico" -o $msi
    if ($LASTEXITCODE) { throw 'MSI build failed' }

    # Unpack both formats and verify the files without installing on the build host.
    $export = Join-Path $work 'export'
    & $Wix msi decompile $msi -x $export -o (Join-Path $work 'check.wxs')
    if ($LASTEXITCODE) { throw 'MSI extraction failed' }
    $unzip = Join-Path $work 'unzip'
    Expand-Archive -LiteralPath $zip -DestinationPath $unzip
    $expected = @(Get-ChildItem $payload -File)
    $msiFiles = @(Get-ChildItem (Join-Path $export 'File') -File -Recurse)
    if ($msiFiles.Count -ne $expected.Count -or @(Get-ChildItem $unzip -File -Recurse).Count -ne $expected.Count) {
        throw 'Unexpected package contents'
    }
    $msiHashes = @($msiFiles | Get-FileHash -Algorithm SHA256 | ForEach-Object Hash)
    foreach ($file in $expected) {
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
        if ($hash -notin $msiHashes -or $hash -ne (Get-FileHash -LiteralPath (Join-Path $unzip $file.Name) -Algorithm SHA256).Hash) {
            throw "Package mismatch for $($file.Name)"
        }
    }
    $sums = foreach ($item in $msi,$zip) {
        $hash = (Get-FileHash -LiteralPath $item -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $(Split-Path -Leaf $item)"
    }
    Copy-Item -LiteralPath $msi,$zip -Destination $out -Force
    $sums | Set-Content -LiteralPath (Join-Path $out "$name.sha256") -Encoding ascii
    Write-Output "Verified $($expected.Count) files in each package under $out"
    $sums
} finally {
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
    Pop-Location
}
