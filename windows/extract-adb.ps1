<#
    extract-adb.ps1 - Used by the installer: extracts the platform-tools zip downloaded from Google
    into the Pulso folder. (The installer already verified the file's SHA-256 before calling this.)
#>
param(
    [Parameter(Mandatory)] [string]$Zip,
    [Parameter(Mandatory)] [string]$Destination
)
$ErrorActionPreference = 'Stop'
$target = Join-Path $Destination 'platform-tools'
# Upgrade: stop Pulso's old adb (a file in use cannot be deleted), then replace the folder.
foreach ($p in @(Get-Process adb -ErrorAction SilentlyContinue)) {
    if ($p.Path -and $p.Path.StartsWith($target, [StringComparison]::OrdinalIgnoreCase)) { Stop-Process -Id $p.Id -Force; $p.WaitForExit(5000) | Out-Null }
}
if (Test-Path $target) { Remove-Item $target -Recurse -Force }
Expand-Archive -LiteralPath $Zip -DestinationPath $Destination -Force
if (-not (Test-Path (Join-Path $target 'adb.exe'))) { throw 'adb.exe not found after extracting.' }