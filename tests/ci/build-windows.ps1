# The one Windows build of the shipped binary (plan 6.2 `build-windows`, 6.4): PR CI
# (app.yml) and the release (release-rust.yml, M9) both call this script, so both build
# the same way. GitHub-hosted runner only; nothing is compiled on a user's PC.
#
#   cargo build --release --locked -p pulso-app      (or `cargo auditable build` with -Auditable)
#
# Then the PE inventory gate:
#   - exactly one PE file ships: the top level of target\release holds only pulso.exe;
#   - `dumpbin /dependents`: every import is an OS DLL from System32 (or an api-ms/ext-ms
#     set), no WebView2Loader.dll, no vcruntime/msvcp/ucrtbase(d); powrprof.dll and
#     advapi32.dll are delay-loaded (T16, see crates/pulso-app/build.rs);
#   - `dumpbin /loadconfig`: DependentLoadFlags = 0x800 (System32 only, plan 3.6 item 15);
#   - VERSIONINFO: ProductName "Pulso".
# The import list is recorded as a ::notice (to compare with the list spike S1 recorded).
# The exe and the facts are copied to -OutDir.
#
# Never sets RUSTFLAGS (it would replace the rustflags of .cargo/config.toml).

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OutDir,
    [switch]$Auditable
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).ProviderPath
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath
$facts = [ordered]@{}
$failures = New-Object System.Collections.Generic.List[string]

function ConvertTo-CommandData([string]$Text) {
    $Text.Replace('%', '%25').Replace("`r", '%0D').Replace("`n", '%0A')
}

foreach ($name in @('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_BUILD_RUSTFLAGS')) {
    if (Test-Path -LiteralPath "Env:\$name") {
        Write-Host "::error title=build-windows::$name is set; it would drop the rustflags of .cargo/config.toml"
        exit 1
    }
}

# ---------------------------------------------------------------------------------------------
# Build
# ---------------------------------------------------------------------------------------------
Push-Location $root
try {
    if ($Auditable) {
        & cargo auditable build --release --locked -p pulso-app
    } else {
        & cargo build --release --locked -p pulso-app
    }
    if ($LASTEXITCODE -ne 0) {
        Write-Host "::error title=build-windows::cargo build failed (exit $LASTEXITCODE)"
        exit 1
    }
    $facts['rustc'] = "$(& rustc --version)"
} finally {
    Pop-Location
}

$releaseDir = Join-Path $root 'target\release'
$exe = Join-Path $releaseDir 'pulso.exe'
if (-not (Test-Path -LiteralPath $exe)) {
    Write-Host "::error title=build-windows::$exe was not built"
    exit 1
}
$facts['exe_bytes'] = (Get-Item -LiteralPath $exe).Length
$facts['exe_sha256'] = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()

# ---------------------------------------------------------------------------------------------
# PE inventory: what ships is the top level of target\release (build-script and proc-macro
# binaries live in build\ and deps\ and never leave the runner).
# ---------------------------------------------------------------------------------------------
$peFiles = @()
foreach ($file in (Get-ChildItem -LiteralPath $releaseDir -File)) {
    $stream = [IO.File]::OpenRead($file.FullName)
    try {
        $b0 = $stream.ReadByte(); $b1 = $stream.ReadByte()
    } finally {
        $stream.Dispose()
    }
    if ($b0 -eq 0x4D -and $b1 -eq 0x5A) { $peFiles += $file.Name }
}
$facts['pe_files'] = ($peFiles -join ',')
if ($peFiles.Count -ne 1 -or $peFiles[0] -ne 'pulso.exe') {
    $failures.Add("PE inventory: expected only pulso.exe, found $($peFiles.Count): $($peFiles -join ', ')")
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$dumpbin = $null
if (Test-Path -LiteralPath $vswhere) {
    $dumpbin = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
        -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
}
if ($dumpbin -and (Test-Path -LiteralPath $dumpbin)) {
    $dependents = & $dumpbin /nologo /dependents $exe
    $dependents | Set-Content -LiteralPath (Join-Path $OutDir 'dumpbin-dependents.txt') -Encoding UTF8
    $imports = @($dependents | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '^[\w.\-]+\.dll$' } | Sort-Object -Unique)
    $facts['imports_count'] = $imports.Count
    $facts['imports'] = ($imports -join ',')
    $system32 = Join-Path $env:windir 'System32'
    $notSystem = @($imports | Where-Object {
            ($_ -notmatch '^(api|ext)-ms-') -and -not (Test-Path -LiteralPath (Join-Path $system32 $_))
        })
    if ($notSystem.Count) { $failures.Add("imports outside System32: $($notSystem -join ', ')") }
    $unwanted = @($imports | Where-Object { $_ -match '^(WebView2Loader|vcruntime|msvcp|ucrtbase)' })
    if ($unwanted.Count) { $failures.Add("unwanted imports: $($unwanted -join ', ')") }

    # T16: these System32 DLLs pull DLLs from the exe's folder when bound at startup
    # (umpdc.dll, cryptbase.dll), so build.rs delay-loads them (DELAY_LOADED).
    # Each must be in the delay-load section and not also in the static one.
    $static = [Collections.Generic.List[string]]::new()
    $delayed = [Collections.Generic.List[string]]::new()
    $section = $null
    foreach ($line in $dependents) {
        $text = "$line".Trim()
        if ($text -match 'delay load dependencies') { $section = $delayed; continue }
        if ($text -match 'has the following dependencies') { $section = $static; continue }
        if ($text -match '^Summary') { $section = $null }
        if (($null -ne $section) -and ($text -match '^[\w.\-]+\.dll$')) { $section.Add($text) }
    }
    $facts['delay_loaded'] = (@($delayed | Sort-Object -Unique) -join ',')
    foreach ($dll in 'powrprof.dll', 'advapi32.dll') {
        if (-not ($delayed | Where-Object { $_ -ieq $dll })) { $failures.Add("$dll is not delay-loaded (T16)") }
        if ($static | Where-Object { $_ -ieq $dll }) { $failures.Add("$dll is still a static import (T16)") }
    }
    if ($static.Count -eq 0) { $failures.Add('no static imports parsed from dumpbin /dependents') }

    $loadConfig = & $dumpbin /nologo /loadconfig $exe
    $loadConfig | Set-Content -LiteralPath (Join-Path $OutDir 'dumpbin-loadconfig.txt') -Encoding UTF8
    $flagLine = $loadConfig | Where-Object { $_ -match 'Dependent Load Flag' } | Select-Object -First 1
    if ($flagLine -and ($flagLine -match '^\s*([0-9A-Fa-f]+)\s+Dependent Load Flag')) {
        $flags = [Convert]::ToInt32($Matches[1], 16)
        $facts['dependent_load_flags'] = ('0x{0:X}' -f $flags)
        if ($flags -ne 0x800) { $failures.Add("DependentLoadFlags is $($facts['dependent_load_flags']), expected 0x800") }
    } else {
        $facts['dependent_load_flags'] = 'not-found'
        $failures.Add('DependentLoadFlags line not found in dumpbin /loadconfig')
    }
} else {
    $failures.Add('dumpbin.exe not found through vswhere')
}

$version = (Get-Item -LiteralPath $exe).VersionInfo
$facts['product_name'] = "$($version.ProductName)"
$facts['product_version'] = "$($version.ProductVersion)"
$facts['file_version'] = "$($version.FileVersion)"
if ($version.ProductName -ne 'Pulso') { $failures.Add("VERSIONINFO ProductName is '$($version.ProductName)', expected 'Pulso'") }

# ---------------------------------------------------------------------------------------------
# Report
# ---------------------------------------------------------------------------------------------
Copy-Item -LiteralPath $exe -Destination (Join-Path $OutDir 'pulso.exe') -Force
$facts['gate_failures'] = $failures.Count
$facts | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $OutDir 'facts-build-windows.json') -Encoding UTF8
$summary = ($facts.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join '; '
Write-Host "::notice title=build-windows facts::$(ConvertTo-CommandData $summary)"
if ($facts.Contains('imports')) {
    Write-Host "::notice title=dumpbin /dependents::$(ConvertTo-CommandData $facts['imports'])"
}
foreach ($failure in $failures) {
    Write-Host "::error title=build-windows gate::$(ConvertTo-CommandData $failure)"
}
if ($env:GITHUB_STEP_SUMMARY) {
    $lines = @('## App - Windows build', '', '| Fact | Value |', '|---|---|')
    $lines += $facts.GetEnumerator() | ForEach-Object { "| $($_.Key) | $("$($_.Value)".Replace('|', '\|')) |" }
    [IO.File]::AppendAllLines($env:GITHUB_STEP_SUMMARY, [string[]]$lines)
}
if ($failures.Count) { exit 1 }
exit 0
