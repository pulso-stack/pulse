# app.yml, job `wsl-windows`: Claude Code inside a WSL distribution, on the GitHub-hosted
# Windows runner with the distribution that Vampire/setup-wsl installed. Nothing here runs on a
# user's PC.
#
#  1. The distribution gets a user (not root) with a Claude Code folder and a settings file that
#     already holds a status line of its own (`cat`); the registry names that user as the
#     distribution's default user, as `wsl --install` does.
#  2. A process keeps the distribution running: Pulso only opens running distributions.
#  3. Pulso's switches are on and the shipped pulso.exe sits in a folder with a space.
#  4. The ignored tests of crates/pulso-install/tests/wsl_claude.rs run against all this: Pulso
#     finds the distribution, writes its entries through \\wsl$, Linux bash starts pulso.exe
#     with them, "Turn off" gives the file back byte for byte, and a linked settings file stays
#     a link.
#
# Output: the cargo test output under -OutDir, one ::notice with the facts and one ::error per
# failed gate.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Distro,
    [Parameter(Mandatory = $true)][string]$OutDir
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:PULSO_WSL_RUNNER -ne 'github-hosted') {
    throw 'This test changes the WSL default user and Pulso settings. Run only on a disposable GitHub-hosted runner.'
}
$env:WSL_UTF8 = '1'

$Exe = (Resolve-Path -LiteralPath $Exe).ProviderPath
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath
$title = 'Claude Code in WSL'
$user = 'ana'
$facts = [ordered]@{}
$failures = New-Object System.Collections.Generic.List[string]
$utf8 = New-Object Text.UTF8Encoding($false)

function ConvertTo-CommandData([string]$Text) {
    $Text.Replace('%', '%25').Replace("`r", '%0D').Replace("`n", '%0A')
}

function Add-Failure([string]$Text) {
    $failures.Add($Text)
}

# A command in the distribution, its arguments passed as they are (--exec: no shell joins them).
function Invoke-Wsl([string]$As, [string[]]$Arguments) {
    $output = & wsl.exe -d $Distro -u $As --exec @Arguments 2>&1
    [pscustomobject]@{ Code = $LASTEXITCODE; Text = ("$output").Trim() }
}

# The Linux path of a Windows file (drives under /mnt/, the default).
function ConvertTo-LinuxPath([string]$Path) {
    '/mnt/' + $Path.Substring(0, 1).ToLowerInvariant() + $Path.Substring(2).Replace('\', '/')
}

# 1. A user with a Claude Code folder, the registry's default user.
if ((Invoke-Wsl 'root' @('id', '-u', $user)).Code -ne 0) {
    $made = Invoke-Wsl 'root' @('useradd', '--create-home', '--shell', '/bin/bash', $user)
    if ($made.Code -ne 0) { Add-Failure "useradd failed: $($made.Text)" }
}
$uid = (Invoke-Wsl 'root' @('id', '-u', $user)).Text
if ($uid -notmatch '^[1-9][0-9]*$') { throw "Invalid uid for $user (uid $uid)" }
$facts['uid'] = $uid
$settings = Join-Path $OutDir 'settings.json'
$userSettings = "{`n  `"model`": `"opus`",`n  `"statusLine`": {`n    `"type`": `"command`",`n    `"command`": `"cat`",`n    `"padding`": 0`n  }`n}`n"
[IO.File]::WriteAllText($settings, $userSettings, $utf8)
$copied = Invoke-Wsl $user @('sh', '-c', "mkdir -p ~/.claude && cp '$(ConvertTo-LinuxPath $settings)' ~/.claude/settings.json")
if ($copied.Code -ne 0) { Add-Failure "the settings file could not be put in place: $($copied.Text)" }
$lxss = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss'
$key = Get-ChildItem -LiteralPath $lxss | Where-Object { $_.GetValue('DistributionName') -eq $Distro } | Select-Object -First 1
if ($null -eq $key) {
    Add-Failure "$Distro is not under $lxss"
} else {
    Set-ItemProperty -LiteralPath $key.PSPath -Name 'DefaultUid' -Value ([int]$uid) -Type DWord
    $facts['registry_key'] = $key.PSChildName
}
$facts['wsl_version'] = ((& wsl.exe --version 2>&1) -join ' ').Replace("`0", '')

# Restart so the file server uses the new default uid for writes through the share.
& wsl.exe --terminate $Distro
if ($LASTEXITCODE -ne 0) { throw "Could not restart $Distro" }
# 2. Keep the distribution running for the tests.
$keeper = Start-Process -FilePath 'wsl.exe' -ArgumentList @('-d', $Distro, '-u', 'root', '--', 'sleep', '1800') -WindowStyle Hidden -PassThru

$who = & wsl.exe -d $Distro --exec id -un
if ($LASTEXITCODE -ne 0 -or "$who".Trim() -ne $user) { throw "Unexpected WSL default user $who" }

# 3. Pulso's switches, and pulso.exe in a folder with a space.
$configFile = Join-Path $env:APPDATA 'Pulso\config.json'
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $configFile) | Out-Null
[IO.File]::WriteAllText($configFile, "{`"ai_waiting`": true, `"ai_usage`": true}", $utf8)
$hookDir = Join-Path $OutDir 'Pulso Hook'
New-Item -ItemType Directory -Force -Path $hookDir | Out-Null
$program = Join-Path $hookDir 'pulso.exe'
Copy-Item -LiteralPath $Exe -Destination $program -Force

# 4. The tests.
if ($failures.Count -eq 0) {
    $env:PULSO_WSL_DISTRO = $Distro
    $env:PULSO_WSL_USER = $user
    $env:PULSO_WSL_EXE = $program
    $log = Join-Path $OutDir 'cargo-test.txt'
    & cargo test --locked -p pulso-install --test wsl_claude -- --ignored --nocapture --test-threads=1 2>&1 |
        Tee-Object -FilePath $log
    $facts['cargo_test_exit'] = $LASTEXITCODE
    if ($LASTEXITCODE -ne 0) { Add-Failure "the WSL tests failed (exit code $LASTEXITCODE), see cargo-test.txt" }
}
Stop-Process -Id $keeper.Id -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $configFile -ErrorAction SilentlyContinue

$facts['gate_failures'] = $failures.Count
$facts | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $OutDir 'facts-wsl-windows.json') -Encoding UTF8
$summary = ($facts.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join '; '
Write-Host "::notice title=$title facts::$(ConvertTo-CommandData $summary)"
foreach ($failure in $failures) { Write-Host "::error title=$title gate::$(ConvertTo-CommandData $failure)" }
if ($failures.Count) { exit 1 }
exit 0
