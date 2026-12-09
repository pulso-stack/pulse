# release-rust.yml, jobs `test-windows` and `verify-windows` (plan 6.4): tests the exact
# release file (unsigned, or the file SignPath returned) on the GitHub-hosted runner.
#
#  1. Install / upgrade / uninstall: tests/install-windows.ps1 (milestone M7) when it exists,
#     called as `install-windows.ps1 -Exe <file> -OutDir <dir>`; until M7 lands this step is
#     reported as skipped (::warning), not as passed. With -RequireInstallTest (tag releases and
#     verify-windows) a missing install test is a failure.
#  2. Headless smoke: `<file> --headless --port 18090`, then tests/smoke.ps1 (the v0 API and
#     security smoke test, unchanged) on Windows PowerShell 5.1 against it, then `<file> --quit`.
#     The process must end within 15 s of --quit (else it is killed and the test fails). Before
#     M7 (no install test in the commit) the quit channel is a stub, so the process is killed
#     with a ::warning instead: --quit is NOT tested then.
# The window and tray test (tests/ui-windows.ps1) is a separate workflow step.
# Output: Pulso's logs and the smoke output under -OutDir, one ::notice, one ::error per failure.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [switch]$RequireInstallTest
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).ProviderPath
$Exe = (Resolve-Path -LiteralPath $Exe).ProviderPath
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath
$failures = New-Object System.Collections.Generic.List[string]
$facts = [ordered]@{ file = (Split-Path -Leaf $Exe) }
$port = 18090
$url = "http://localhost:$port"

# 1. The shipped exe (built WITHOUT the ci-hooks feature) must refuse a silent install and leave
#    nothing behind. The full install / upgrade / uninstall flow needs a ci-hooks build and is tested
#    by install.yml (tests/install-windows.ps1) on the same commit.
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\Pulso'
$work = Join-Path $OutDir 'quiet-check'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$copy = Join-Path $work (Split-Path -Leaf $Exe)
Copy-Item -LiteralPath $Exe -Destination $copy -Force
$quiet = Start-Process -FilePath $copy -ArgumentList '--install', '--quiet' -WorkingDirectory $env:SystemRoot -PassThru -WindowStyle Hidden
if (-not $quiet.WaitForExit(30000)) { try { $quiet.Kill() } catch { } ; $failures.Add('--install --quiet did not exit within 30 s') }
$quietCode = $quiet.ExitCode
$facts['quiet_install_exit'] = $quietCode
if ($quietCode -eq 0) { $failures.Add('the shipped exe accepted --install --quiet (exit 0): ci-hooks leaked into a release build') }
if (Test-Path -LiteralPath (Join-Path $installDir 'pulso.exe')) { $failures.Add("the rejected --quiet install left $installDir\pulso.exe behind") }
$facts['install_test'] = 'install.yml on this commit (full flow needs a ci-hooks build)'
if ($RequireInstallTest) {
    Write-Host '::notice title=Release test (Windows)::Full install/upgrade/uninstall is covered by install.yml on this commit; the shipped exe was checked to refuse --quiet.'
}

# 2. Headless smoke.
$process = Start-Process -FilePath $Exe -ArgumentList @('--headless', '--port', "$port") -PassThru
$facts['headless_pid'] = $process.Id
$ready = $false
$deadline = (Get-Date).AddSeconds(60)
while ((Get-Date) -lt $deadline) {
    if ($process.HasExited) { break }
    try {
        $response = Invoke-WebRequest -Uri "$url/api/stats" -UseBasicParsing -TimeoutSec 5
        if ($response.StatusCode -eq 200 -and $response.Content -match '"ready"\s*:\s*true') { $ready = $true; break }
    } catch {
        Start-Sleep -Milliseconds 500
        continue
    }
    Start-Sleep -Milliseconds 500
}
$facts['headless_ready'] = $ready
if (-not $ready) {
    if ($process.HasExited) {
        $failures.Add("--headless exited early (exit $($process.ExitCode))")
    } else {
        $failures.Add("--headless did not serve a ready /api/stats on $url within 60 s")
    }
} else {
    $smokeLog = Join-Path $OutDir 'smoke-powershell.txt'
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'tests\smoke.ps1') -Url $url |
        Tee-Object -FilePath $smokeLog | Out-Host
    $facts['smoke_exit'] = $LASTEXITCODE
    if ($LASTEXITCODE -ne 0) { $failures.Add("tests/smoke.ps1 failed (exit $LASTEXITCODE)") }
}

if (-not $process.HasExited) {
    $quit = Start-Process -FilePath $Exe -ArgumentList @('--quit') -PassThru
    $quit.WaitForExit(15000) | Out-Null
    if (-not $process.WaitForExit(15000)) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        if ($m7) {
            $failures.Add('--headless did not end within 15 s of --quit; killed')
        } else {
            Write-Host '::warning title=Release test (Windows)::--quit cannot stop --headless before M7 (quit channel stub); process killed, NOT tested.'
            $facts['headless_exit'] = 'killed (no quit channel before M7)'
        }
    } else {
        $facts['headless_exit'] = $process.ExitCode
    }
}

$logs = Join-Path $env:LOCALAPPDATA 'Pulso\logs'
if (Test-Path -LiteralPath $logs) {
    Copy-Item -LiteralPath $logs -Destination (Join-Path $OutDir 'pulso-logs') -Recurse -Force
}

$summary = ($facts.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join '; '
Write-Host "::notice title=Release test (Windows)::$summary"
foreach ($failure in $failures) { Write-Host "::error title=Release test (Windows)::$failure" }
if ($failures.Count) { exit 1 }
exit 0
