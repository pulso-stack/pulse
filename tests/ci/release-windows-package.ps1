# release-rust.yml, job `build-windows` (plan 6.4): gives the exe built by
# tests/ci/build-windows.ps1 its release name and checks its VERSIONINFO.
#
#   pulso.exe -> Pulso-<Version>-Windows-Setup.exe   (<Version> keeps -beta.N / -rc.N)
#
# VERSIONINFO gate:
#   - ProductName is "Pulso";
#   - the numeric FILEVERSION and PRODUCTVERSION start with X.Y.Z of <Version>
#     (Windows version numbers have no pre-release part);
#   - the ProductVersion string is <Version> or X.Y.Z.
# Writes the release file to -OutDir and one ::notice with the facts.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][string]$OutDir
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

if ($Version -notmatch '^(\d+)\.(\d+)\.(\d+)(-(beta|rc)\.\d+)?$') {
    Write-Host "::error title=release-windows-package::'$Version' is not X.Y.Z, X.Y.Z-beta.N or X.Y.Z-rc.N"
    exit 1
}
$major = [int]$Matches[1]; $minor = [int]$Matches[2]; $patch = [int]$Matches[3]
$core = "$major.$minor.$patch"

$Exe = (Resolve-Path -LiteralPath $Exe).ProviderPath
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath
$target = Join-Path $OutDir "Pulso-$Version-Windows-Setup.exe"
Copy-Item -LiteralPath $Exe -Destination $target -Force

$info = (Get-Item -LiteralPath $target).VersionInfo
$failures = New-Object System.Collections.Generic.List[string]
if ($info.ProductName -ne 'Pulso') { $failures.Add("ProductName is '$($info.ProductName)', expected 'Pulso'") }
$fileNumeric = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)"
$productNumeric = "$($info.ProductMajorPart).$($info.ProductMinorPart).$($info.ProductBuildPart)"
if ($fileNumeric -ne $core) { $failures.Add("FILEVERSION is $fileNumeric, expected $core") }
if ($productNumeric -ne $core) { $failures.Add("PRODUCTVERSION is $productNumeric, expected $core") }
$productString = "$($info.ProductVersion)".Trim()
if ($productString -ne $Version -and $productString -ne $core) {
    $failures.Add("ProductVersion string is '$productString', expected '$Version' or '$core'")
}

$sha256 = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host ("::notice title=Windows release file::{0} sha256={1} ProductName={2} FileVersion={3} ProductVersion={4} numeric={5}/{6}" -f `
        (Split-Path -Leaf $target), $sha256, $info.ProductName, $info.FileVersion, $productString, $fileNumeric, $productNumeric)
foreach ($failure in $failures) { Write-Host "::error title=VERSIONINFO::$failure" }
if ($failures.Count) { exit 1 }
exit 0
