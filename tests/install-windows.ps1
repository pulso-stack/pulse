# install.yml, job `install-windows` (plan 6.2, milestone M7): drives the self-installing
# pulso.exe through install, start, quit, reopen, upgrade, uninstall and the refusal cases on a
# GitHub-hosted Windows runner. Nothing here runs on a user's PC.
#
#   -Exe         pulso.exe built WITH the cargo feature ci-hooks (accepts --quiet and writes the
#                trace file named by PULSO_CI_TRACE)
#   -ShippedExe  also check a second pulso.exe built WITHOUT it (must reject --quiet)
#   -ShippedOnly  -Exe is the shipped build. Only test rejection of --quiet.
#   -OutDir      trace, results.json, screenshots (uploaded as an artifact)
#
# Every phase ends in one public annotation (check-run annotations are readable without
# signing in; job logs are not). Assertions do not stop the run: every phase is attempted and
# the script fails at the end when any assertion failed. Phases marked "observation" only
# warn.

[CmdletBinding(DefaultParameterSetName = 'Install')]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(ParameterSetName = 'Install')][string]$ShippedExe = '',
    [Parameter(Mandatory = $true, ParameterSetName = 'Shipped')][switch]$ShippedOnly,
    [Parameter(Mandatory = $true)][string]$OutDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).ProviderPath
$Exe = (Resolve-Path -LiteralPath $Exe).ProviderPath
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath

# Workspace version (the DisplayVersion of the uninstall entry).
$cargo = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
$version = [regex]::Match($cargo, '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"').Groups[1].Value

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\Pulso'
$P = [pscustomobject]@{
    ProgramsDir  = Join-Path $env:LOCALAPPDATA 'Programs'
    InstallDir   = $installDir
    InstalledExe = Join-Path $installDir 'pulso.exe'
    Shortcut     = Join-Path ([Environment]::GetFolderPath('Programs')) 'Pulso.lnk'
    V0Shortcut   = Join-Path ([Environment]::GetFolderPath('Startup')) 'Pulso.lnk'
    UninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Pulso'
    RunKey       = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    RunValue     = 'Pulso'
    ConfigDir    = Join-Path $env:APPDATA 'Pulso'
    DataDir      = Join-Path $env:LOCALAPPDATA 'Pulso'
    WebViewDir   = Join-Path $env:LOCALAPPDATA 'io.github.pulso-stack.pulso'
    TempPattern  = Join-Path ([IO.Path]::GetTempPath()) 'pulso-uninstall-*.exe'
}

$work = Join-Path $env:RUNNER_TEMP 'install-test'
$downloads = Join-Path $work 'Downloads'
New-Item -ItemType Directory -Force -Path $downloads | Out-Null
# The exe as a user has it: a "Setup" file in a downloads folder.
$setup = Join-Path $downloads "Pulso-$version-Windows-Setup.exe"
Copy-Item -LiteralPath $Exe -Destination $setup -Force
$setupHash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash

$trace = Join-Path $OutDir 'install-trace.log'
Remove-Item -LiteralPath $trace -Force -ErrorAction SilentlyContinue
$env:PULSO_CI_TRACE = $trace
$script:TraceSeen = 0

$script:Phase = ''
$script:Facts = [System.Collections.Generic.List[string]]::new()
$script:PhaseFailed = $false
$script:Failures = [System.Collections.Generic.List[string]]::new()
$script:Results = [ordered]@{ version = $version; setup_sha256 = $setupHash }

function ConvertTo-CommandData([string]$Text) {
    $Text.Replace('%', '%25').Replace("`r", '%0D').Replace("`n", '%0A')
}

function ConvertTo-CommandProperty([string]$Text) {
    (ConvertTo-CommandData $Text).Replace(':', '%3A').Replace(',', '%2C')
}

function Add-Fact([string]$Text) {
    $script:Facts.Add($Text)
    Write-Host "  $Text"
}

function Assert-That([bool]$Condition, [string]$What) {
    if ($Condition) {
        Add-Fact "PASS  $What"
    } else {
        Add-Fact "FAIL  $What"
        $script:PhaseFailed = $true
        $script:Failures.Add("$($script:Phase): $What")
    }
}

# A running Pulso keeps its log open for writing and appends to the trace file, and
# [IO.File]::OpenRead asks for FileShare.Read, which Windows refuses while a writer has the
# file open. Every read of a file Pulso may hold (log, trace, config) goes through here.
function Open-SharedRead([string]$LiteralPath) {
    [IO.File]::Open($LiteralPath, [IO.FileMode]::Open, [IO.FileAccess]::Read,
        ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
}

function Read-SharedText([string]$LiteralPath) {
    $stream = Open-SharedRead $LiteralPath
    try {
        $reader = [IO.StreamReader]::new($stream)
        try { $reader.ReadToEnd() } finally { $reader.Dispose() }
    } finally { $stream.Dispose() }
}

# Trace lines written since the previous call. Only complete lines count: one still being
# written (no newline yet) is picked up by the next call.
function Get-NewTrace {
    $lines = @()
    if (Test-Path -LiteralPath $trace) {
        $lines = @((Read-SharedText $trace).Split("`n") | Select-Object -SkipLast 1 | ForEach-Object { $_.TrimEnd("`r") })
    }
    $new = @($lines | Select-Object -Skip $script:TraceSeen)
    $script:TraceSeen = @($lines).Count
    foreach ($line in $new) { Add-Fact "trace: $line" }
    $new
}

function Test-Trace([string[]]$Lines, [string]$Pattern) {
    @($Lines | Where-Object { $_ -match $Pattern }).Count -gt 0
}

function Get-PulsoProcess { @(Get-Process -Name 'pulso*' -ErrorAction SilentlyContinue) }

function Stop-AllPulso {
    Get-PulsoProcess | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
}

function Invoke-Phase {
    param([string]$Name, [scriptblock]$Body, [switch]$Observation)
    $script:Phase = $Name
    $script:Facts.Clear()
    $script:PhaseFailed = $false
    Write-Host "::group::$Name"
    try {
        & $Body
    } catch {
        Add-Fact "EXCEPTION  $($_.Exception.Message)"
        $script:PhaseFailed = $true
        if (-not $Observation) { $script:Failures.Add("${Name}: $($_.Exception.Message)") }
        Stop-AllPulso
    }
    $null = Get-NewTrace
    Write-Host '::endgroup::'
    $level = 'notice'
    if ($script:PhaseFailed) { $level = if ($Observation) { 'warning' } else { 'error' } }
    $report = ($script:Facts -join "`n")
    Write-Host "::$level title=$(ConvertTo-CommandProperty "install-windows: $Name")::$(ConvertTo-CommandData $report)"
    if ($env:GITHUB_STEP_SUMMARY) {
        Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding utf8 -Value @(
            "### $Name ($level)", '', '```', $report, '```', '')
    }
    $script:Results[$Name] = [ordered]@{ failed = $script:PhaseFailed; facts = @($script:Facts) }
}

# CreateProcess, no shell (so a Mark of the Web cannot open a SmartScreen prompt nobody
# clicks); working directory never the install directory.
function Invoke-Pulso {
    param([Parameter(Mandatory)][string]$Path, [string[]]$Arguments = @(), [int]$TimeoutSeconds = 90)
    $info = [System.Diagnostics.ProcessStartInfo]::new($Path)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $env:SystemRoot
    foreach ($argument in $Arguments) { $info.ArgumentList.Add($argument) }
    $process = [System.Diagnostics.Process]::Start($info)
    if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
        try { $process.Kill($true) } catch { Write-Host "kill failed: $_" }
        throw "timed out after $TimeoutSeconds s (a dialog is probably open): $Path $($Arguments -join ' ')"
    }
    $process.ExitCode
}

# Stage 2 of the uninstall outlives the process CI started; it retries each delete for up
# to 15 s.
function Wait-Stage2 {
    param([int]$TimeoutSeconds = 120)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    Start-Sleep -Milliseconds 500
    while (@(Get-Process -Name 'pulso-uninstall-*' -ErrorAction SilentlyContinue).Count -gt 0) {
        if ((Get-Date) -gt $deadline) { throw "stage 2 still running after $TimeoutSeconds s" }
        Start-Sleep -Milliseconds 250
    }
}

function Get-InstalledProcess {
    @(Get-PulsoProcess | Where-Object {
            try { $_.Path -and ($_.Path -ieq $P.InstalledExe) } catch { $false }
        })
}

# The port a Rust Pulso answers on (8080-8089), or 0.
function Find-PulsoPort {
    param([int]$TimeoutSeconds = 60)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        foreach ($port in 8080..8091) {
            try {
                $response = Invoke-WebRequest -Uri "http://localhost:$port/api/stats" -TimeoutSec 2 -UseBasicParsing
                $server = ''
                if ($response.Headers.ContainsKey('Server')) { $server = "$($response.Headers['Server'])" }
                if ($response.Content -match '"ready"' -and $server -notmatch 'HTTPAPI') { return $port }
            } catch { }
        }
        Start-Sleep -Seconds 1
    }
    0
}

function Test-PortAnswers([int]$Port) {
    try {
        $null = Invoke-WebRequest -Uri "http://localhost:$Port/api/stats" -TimeoutSec 2 -UseBasicParsing
        $true
    } catch { $false }
}

function Wait-InstalledRunning {
    param([int]$TimeoutSeconds = 45)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        if (@(Get-InstalledProcess).Count -gt 0) { return $true }
        Start-Sleep -Milliseconds 250
    }
    $false
}

# `pulso --quit` against the running installed copy.
function Invoke-Quit {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $code = Invoke-Pulso $P.InstalledExe @('--quit') 30
    $deadline = (Get-Date).AddSeconds(15)
    while (@(Get-InstalledProcess).Count -gt 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 200 }
    Assert-That ($code -eq 0) "--quit exit code $code (expected 0)"
    $ended = @(Get-InstalledProcess).Count -eq 0
    Assert-That ($ended) "the running Pulso ended ($($watch.ElapsedMilliseconds) ms)"
    if (($code -ne 0) -or -not $ended) { Save-AppLog "quit-$($script:Phase)" }
}

# Copies Pulso's log folder into the artifact (the uninstall phases delete it later).
function Save-AppLog([string]$Label) {
    $logs = Join-Path $P.DataDir 'logs'
    if (-not (Test-Path -LiteralPath $logs)) { return }
    $target = Join-Path $OutDir ('app-log-' + ($Label -replace '[^A-Za-z0-9-]+', '-'))
    New-Item -ItemType Directory -Force -Path $target | Out-Null
    foreach ($file in @(Get-ChildItem -LiteralPath $logs -File -Filter '*.log')) {
        Set-Content -LiteralPath (Join-Path $target $file.Name) -Value (Read-SharedText $file.FullName) -Encoding utf8 -NoNewline
    }
    Add-Fact "Pulso's log saved to the artifact: $(Split-Path -Leaf $target)"
}

function Get-State {
    $files = @()
    if (Test-Path -LiteralPath $P.InstallDir) {
        $files = @(Get-ChildItem -LiteralPath $P.InstallDir -Force | ForEach-Object { $_.Name })
    }
    $runValue = $null
    $runKey = Get-Item -LiteralPath $P.RunKey -ErrorAction SilentlyContinue
    if ($runKey) { $runValue = $runKey.GetValue($P.RunValue, $null) }
    [pscustomobject]@{
        InstallDirExists   = Test-Path -LiteralPath $P.InstallDir
        Files              = $files
        ShortcutExists     = Test-Path -LiteralPath $P.Shortcut
        UninstallKeyExists = Test-Path -LiteralPath $P.UninstallKey
        RunValue           = $runValue
        ConfigDirExists    = Test-Path -LiteralPath $P.ConfigDir
        DataDirExists      = Test-Path -LiteralPath $P.DataDir
        WebViewDirExists   = Test-Path -LiteralPath $P.WebViewDir
        TempCopies         = @(Get-ChildItem -Path $P.TempPattern -Force -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
    }
}

function Remove-TempCopies {
    foreach ($copy in (Get-State).TempCopies) { Remove-Item -LiteralPath $copy -Force -ErrorAction SilentlyContinue }
}

function Assert-NothingInstalled([string]$When, [switch]$WithData) {
    $state = Get-State
    Assert-That (-not $state.InstallDirExists) "${When}: install directory absent"
    Assert-That (-not $state.ShortcutExists) "${When}: Start Menu shortcut absent"
    Assert-That (-not $state.UninstallKeyExists) "${When}: HKCU uninstall key absent"
    Assert-That ($null -eq $state.RunValue) "${When}: HKCU Run value absent"
    if ($WithData) {
        Assert-That (-not $state.ConfigDirExists) "${When}: settings folder $($P.ConfigDir) absent"
        Assert-That (-not $state.DataDirExists) "${When}: data and log folder $($P.DataDir) absent"
        Assert-That (-not $state.WebViewDirExists) "${When}: WebView2 profile folder $($P.WebViewDir) absent"
    }
}

# Every PE file under a folder (MZ header), relative names.
function Get-PeFiles([string]$Folder) {
    if (-not (Test-Path -LiteralPath $Folder)) { return @() }
    @(Get-ChildItem -LiteralPath $Folder -Recurse -File -Force | Where-Object {
            $file = $_.FullName
            try {
                $stream = Open-SharedRead $file
            } catch {
                # Gone since the listing (the running app rotates its log): not a PE file.
                if (Test-Path -LiteralPath $file) { throw }
                return $false
            }
            try { $a = $stream.ReadByte(); $b = $stream.ReadByte() } finally { $stream.Dispose() }
            ($a -eq 0x4D) -and ($b -eq 0x5A)
        } | ForEach-Object { $_.FullName.Substring($Folder.Length).TrimStart('\') })
}

# Leaves the runner clean between phases that expect "nothing installed".
function Reset-Install {
    Stop-AllPulso
    if (Test-Path -LiteralPath $P.InstallDir) {
        $item = Get-Item -LiteralPath $P.InstallDir -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { [IO.Directory]::Delete($P.InstallDir, $false) }
        else { Remove-Item -LiteralPath $P.InstallDir -Recurse -Force }
    }
    foreach ($path in $P.Shortcut, $P.V0Shortcut) { Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $P.UninstallKey -Recurse -Force -ErrorAction SilentlyContinue
    Remove-ItemProperty -LiteralPath $P.RunKey -Name $P.RunValue -ErrorAction SilentlyContinue
    foreach ($path in $P.ConfigDir, $P.DataDir, $P.WebViewDir) { Remove-Item -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue }
    Remove-TempCopies
}

# Name as a person reads it: no '&' accelerator mark, no control or format characters, single
# spaces, lower case.
function ConvertTo-UiaKey([string]$Text) {
    (($Text -replace '&', '') -replace '[\p{C}\s]+', ' ').Trim().ToLowerInvariant()
}

# One object per UI Automation element below $Top. FindAll only returns the control view, and
# a task dialog (DirectUI) does not promise its buttons are in it, so the raw view is walked
# too; elements seen twice are listed once.
function Get-UiaDescendants($Top) {
    $automation = [System.Windows.Automation.AutomationElement]
    $found = [System.Collections.Generic.List[object]]::new()
    try {
        foreach ($element in $Top.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) {
            $found.Add($element)
        }
    } catch { Add-Fact "UI Automation FindAll failed: $($_.Exception.Message)" }
    try {
        $walker = [System.Windows.Automation.TreeWalker]::RawViewWalker
        $pending = [System.Collections.Generic.Queue[object]]::new()
        $pending.Enqueue($Top)
        $visited = 0
        while ($pending.Count -gt 0 -and $visited -lt 2000) {
            $child = $walker.GetFirstChild($pending.Dequeue())
            while ($null -ne $child -and $visited -lt 2000) {
                $visited++
                $found.Add($child)
                $pending.Enqueue($child)
                $child = $walker.GetNextSibling($child)
            }
        }
    } catch { Add-Fact "UI Automation raw view walk stopped: $($_.Exception.Message)" }
    $seen = [System.Collections.Generic.HashSet[string]]::new()
    foreach ($element in $found) {
        try {
            $id = @($element.GetRuntimeId()) -join '.'
            if ($id -and -not $seen.Add($id)) { continue }
            $current = $element.Current
            $type = $current.ControlType
            [pscustomobject]@{
                Element   = $element
                Name      = "$($current.Name)"
                Key       = ConvertTo-UiaKey "$($current.Name)"
                Type      = if ($type) { $type.ProgrammaticName -replace '^ControlType\.', '' } else { '?' }
                Class     = "$($current.ClassName)"
                CanInvoke = [bool]$element.GetCurrentPropertyValue($automation::IsInvokePatternAvailableProperty)
            }
        } catch {
            # The element went away while it was read.
            continue
        }
    }
}

function Write-InstallReport {
    $script:Results['failures'] = @($script:Failures)
    $script:Results | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $OutDir 'results.json') -Encoding utf8
}

# --------------------------------------------------------------------------------------------

if ($ShippedOnly) { $ShippedExe = $Exe }
if ($ShippedExe) {
    Invoke-Phase 'shipped build has no --quiet' {
        $shipped = Join-Path $downloads 'Pulso-shipped-Setup.exe'
        Copy-Item -LiteralPath (Resolve-Path -LiteralPath $ShippedExe).ProviderPath -Destination $shipped -Force
        $code = Invoke-Pulso $shipped @('--install', '--quiet') 30
        Assert-That ($code -eq 64) "exe built without ci-hooks rejects --quiet (exit code $code, expected 64)"
        Assert-NothingInstalled 'after the rejected --quiet'
    }
    if ($ShippedOnly) {
        Write-InstallReport
        if ($script:Failures.Count -gt 0) { exit 1 }
        return
    }
}

Invoke-Phase 'fresh install' {
    Reset-Install
    Assert-NothingInstalled 'before'
    # What a browser download carries: the installed copy must not inherit it.
    Set-Content -LiteralPath $setup -Stream Zone.Identifier -Value '[ZoneTransfer]', 'ZoneId=3'
    $code = Invoke-Pulso $setup @('--install', '--quiet')
    Assert-That ($code -eq 0) "Setup --install --quiet exit code $code (expected 0)"
    $lines = Get-NewTrace
    Assert-That (Test-Trace $lines 'install: installed') 'trace: installed'

    $state = Get-State
    Assert-That ((@($state.Files).Count -eq 1) -and (@($state.Files)[0] -eq 'pulso.exe')) "install directory holds exactly pulso.exe: [$($state.Files -join ', ')]"
    if (Test-Path -LiteralPath $P.InstalledExe) {
        Assert-That ((Get-FileHash -LiteralPath $P.InstalledExe -Algorithm SHA256).Hash -eq $setupHash) "installed copy is byte-identical to Setup ($setupHash)"
        $motw = Get-Item -LiteralPath $P.InstalledExe -Stream Zone.Identifier -ErrorAction SilentlyContinue
        Assert-That (-not $motw) 'installed copy carries no Mark of the Web'
    }
    Assert-That $state.ShortcutExists "Start Menu shortcut: $($P.Shortcut)"
    if ($state.ShortcutExists) {
        $link = (New-Object -ComObject WScript.Shell).CreateShortcut($P.Shortcut)
        Assert-That ($link.TargetPath -ieq $P.InstalledExe) "shortcut target = $($link.TargetPath)"
        Add-Fact "shortcut working directory = $($link.WorkingDirectory); icon = $($link.IconLocation)"
    }
    Assert-That $state.UninstallKeyExists 'HKCU uninstall key exists'
    if ($state.UninstallKeyExists) {
        $key = Get-Item -LiteralPath $P.UninstallKey
        Assert-That ($key.GetValue('DisplayName') -eq 'Pulso') "DisplayName = $($key.GetValue('DisplayName'))"
        Assert-That ($key.GetValue('UninstallString') -eq "`"$($P.InstalledExe)`" --uninstall") "UninstallString = $($key.GetValue('UninstallString'))"
        Assert-That ($key.GetValue('DisplayVersion') -eq $version) "DisplayVersion = $($key.GetValue('DisplayVersion')) (expected $version)"
        Assert-That ($key.GetValue('Publisher') -eq 'pulso-stack') "Publisher = $($key.GetValue('Publisher'))"
        foreach ($name in 'NoModify', 'NoRepair') {
            $isDword = ($key.GetValueNames() -contains $name) -and ($key.GetValueKind($name) -eq 'DWord')
            Assert-That ($isDword -and ($key.GetValue($name) -eq 1)) "$name = $($key.GetValue($name)) (REG_DWORD: $isDword)"
        }
        $realKb = [math]::Ceiling((Get-Item -LiteralPath $setup).Length / 1024)
        Assert-That ($key.GetValue('EstimatedSize') -eq $realKb) "EstimatedSize = $($key.GetValue('EstimatedSize')) KB (file is $realKb KB)"
    }
    Assert-That ($state.RunValue -eq "`"$($P.InstalledExe)`" --autostart") "Run value = $($state.RunValue)"
    $configFile = Join-Path $P.ConfigDir 'config.json'
    if (Test-Path -LiteralPath $configFile) {
        $config = Read-SharedText $configFile | ConvertFrom-Json
        Assert-That ($config.autostart -eq $true) "config.json autostart = $($config.autostart)"
        Assert-That ($null -eq $config.adb_consent_version) 'a quiet install records no adb consent'
    } else {
        Add-Fact "config.json not written: $configFile"
    }
    Remove-Item -LiteralPath $setup -Stream Zone.Identifier -ErrorAction SilentlyContinue
}

Invoke-Phase 'start and smoke' {
    Assert-That (Wait-InstalledRunning) 'the installer started the installed copy (tray only, --autostart)'
    $port = Find-PulsoPort
    $script:Results['port'] = $port
    Assert-That ($port -gt 0) "the installed Pulso answers /api/stats on port $port"
    if ($port -gt 0) {
        & pwsh -NoProfile -File (Join-Path $root 'tests/smoke.ps1') -Url "http://localhost:$port" | ForEach-Object { Write-Host "    $_" }
        Assert-That ($LASTEXITCODE -eq 0) "tests/smoke.ps1 against the installed copy (exit $LASTEXITCODE)"
    }
    $running = @(Get-PulsoProcess | ForEach-Object { try { $_.Path } catch { "pid $($_.Id)" } })
    Add-Fact "Pulso processes: $($running -join '; ')"
    $pe = @(Get-PeFiles $P.InstallDir) + @(Get-PeFiles $P.DataDir | ForEach-Object { "data\$_" })
    $script:Results['pe_inventory'] = $pe
    Assert-That ((@($pe).Count -eq 1) -and (@($pe)[0] -eq 'pulso.exe')) "PE inventory of the install and data folders: [$($pe -join ', ')]"
}

Invoke-Phase 'quit' {
    Invoke-Quit
    if ($script:Results['port'] -gt 0) {
        Assert-That (-not (Test-PortAnswers $script:Results['port'])) "port $($script:Results['port']) is closed after --quit"
    }
}

# The entries Pulso writes into Claude Code's settings run the installed copy with Git Bash. For
# every registered event (HOOK_EVENTS in pulso-core/src/ai/claude.rs) it must end with exit code 0
# and print nothing: exit code 2 blocks the user's prompt, and output of some events becomes text
# for the model. The exe runs without the `|| true` of the entry, which would hide a failure. The
# feature is switched on for this phase, so that every event is really handled: each one must
# leave the expected state behind.
Invoke-Phase 'Claude Code hook of the installed copy' {
    $bash = Join-Path $env:ProgramFiles 'Git\bin\bash.exe'
    Assert-That (Test-Path -LiteralPath $bash) "Git Bash: $bash"
    $hookScript = Join-Path $work 'installed-hook.sh'
    $program = $P.InstalledExe.Replace('\', '/')
    [IO.File]::WriteAllText($hookScript, "`"$program`" --ai-hook`n", (New-Object Text.UTF8Encoding($false)))
    $events = [ordered]@{
        SessionStart       = '"source":"resume"'
        UserPromptSubmit   = '"prompt":"hello"'
        Notification       = '"notification_type":"permission_prompt","message":"x"'
        PostToolUse        = '"tool_name":"Bash","tool_input":{"command":"ls"},"tool_response":{}'
        PostToolUseFailure = '"tool_name":"Bash","error":"x","is_interrupt":false'
        Stop               = '"stop_hook_active":false,"last_assistant_message":"Shall I go on?"'
        Interrupt          = '"reason":"x"'
        SessionEnd         = '"reason":"other"'
    }
    $states = @{
        SessionStart = 'idle'; UserPromptSubmit = 'working'; Notification = 'waiting'; PostToolUse = 'working'
        PostToolUseFailure = 'working'; Stop = 'waiting'; Interrupt = 'done'; SessionEnd = 'no file'
    }
    $stateFile = Join-Path $P.DataDir 'ai\session-claude-install-hook-check.json'
    $configFile = Join-Path $P.ConfigDir 'config.json'
    $configBefore = [IO.File]::ReadAllBytes($configFile)
    $config = Read-SharedText $configFile | ConvertFrom-Json
    $config | Add-Member -NotePropertyName 'ai_waiting' -NotePropertyValue $true -Force
    [IO.File]::WriteAllText($configFile, ($config | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding($false)))
    $inputs = [ordered]@{ 'not JSON' = 'this is not JSON'; 'an empty line' = '' }
    foreach ($name in $events.Keys) {
        $inputs[$name] = '{"session_id":"install-hook-check","cwd":"C:\\x","hook_event_name":"' + $name + '",' + $events[$name] + '}'
    }
    foreach ($name in $inputs.Keys) {
        $output = $inputs[$name] | & $bash $hookScript.Replace('\', '/') 2>&1
        $code = $LASTEXITCODE
        Assert-That (($code -eq 0) -and -not "$output") "hook with ${name}: exit code $code (expected 0), output [$output] (expected none)"
        if ($states.ContainsKey($name)) {
            $state = 'no file'
            if (Test-Path -LiteralPath $stateFile) { $state = "$(([IO.File]::ReadAllText($stateFile) | ConvertFrom-Json).state)" }
            Assert-That ($state -eq $states[$name]) "hook with ${name}: state $state (expected $($states[$name]))"
        }
    }
    [IO.File]::WriteAllBytes($configFile, $configBefore)
}

Invoke-Phase 'same version opened again' {
    $written = (Get-Item -LiteralPath $P.InstalledExe).LastWriteTimeUtc.Ticks
    $code = Invoke-Pulso $setup @('--install', '--quiet')
    $lines = Get-NewTrace
    Assert-That ($code -eq 0) "Setup --install --quiet exit code $code (expected 0)"
    Assert-That (Test-Trace $lines 'same version already installed') 'installer took the same-version path (no dialog, no copy)'
    Assert-That ((Get-Item -LiteralPath $P.InstalledExe).LastWriteTimeUtc.Ticks -eq $written) 'installed file was not rewritten'
    Assert-That (Wait-InstalledRunning) 'the installed copy was started'

    # A plain launch of the Setup exe while the same version runs: still no dialog.
    $code = Invoke-Pulso $setup @() 60
    $lines = Get-NewTrace
    Assert-That ($code -eq 0) "plain launch of Setup exit code $code (expected 0, no dialog)"
    Assert-That (Test-Trace $lines 'same version already installed') 'plain launch took the same-version path'
    Start-Sleep -Seconds 2
    Assert-That (@(Get-InstalledProcess).Count -eq 1) "one installed Pulso runs ($(@(Get-InstalledProcess).Count))"
    Invoke-Quit
}

# Building the window keeps the event loop inside one event until WebView2 is ready, and the
# loop takes the exit request only after it: on a cold runner the first window took more than
# 15 s, so `--quit` timed out while the window was still being created. The ci-hooks build
# holds the loop on purpose (PULSO_CI_HOLD_WINDOW_MS); Quit must end the process anyway.
Invoke-Phase 'quit while the window is being created' {
    Stop-AllPulso
    $log = Join-Path $P.DataDir 'logs\pulso_rCURRENT.log'
    $logStart = 0
    if (Test-Path -LiteralPath $log) { $logStart = (Read-SharedText $log).Length }
    $info = [System.Diagnostics.ProcessStartInfo]::new($P.InstalledExe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $env:SystemRoot
    $info.ArgumentList.Add('--autostart')
    $info.Environment['PULSO_CI_HOLD_WINDOW_MS'] = '60000'
    $null = [System.Diagnostics.Process]::Start($info)
    Assert-That ((Find-PulsoPort) -gt 0) 'the installed copy runs (tray only)'
    # A second launch of the installed exe asks the running one for its window.
    $code = Invoke-Pulso $P.InstalledExe @() 60
    Assert-That ($code -eq 0) "second launch exit code $code (expected 0: it hands over and ends)"
    Start-Sleep -Seconds 1
    Invoke-Quit
    $text = ''
    if (Test-Path -LiteralPath $log) { $text = Read-SharedText $log }
    # A rotation (1 MB) starts a new file: then all of it is new.
    if ($text.Length -ge $logStart) { $text = $text.Substring($logStart) }
    $held = $text -match 'ci-hooks: the event loop is held'
    $fallback = $text -match 'the event loop did not take the exit within'
    Assert-That $held 'the event loop was held while the window was being created'
    Assert-That $fallback 'Quit ended the process without the event loop'
    if (-not ($held -and $fallback)) { Save-AppLog "log-$($script:Phase)" }
    # A Pulso left running would make the next phase fail too.
    Stop-AllPulso
}

$other = Join-Path $downloads 'Pulso-other-build-Setup.exe'
Invoke-Phase 'stage 2 refuses a different build' {
    # A "different build": the same exe with one byte appended (another SHA-256).
    Copy-Item -LiteralPath $setup -Destination $other -Force
    $stream = [IO.File]::Open($other, [IO.FileMode]::Append)
    try { $stream.WriteByte(0) } finally { $stream.Dispose() }
    Assert-That ((Get-FileHash -LiteralPath $other -Algorithm SHA256).Hash -ne $setupHash) 'the other build has a different SHA-256'
    $code = Invoke-Pulso $other @('--uninstall', '--quiet')
    Wait-Stage2
    $lines = Get-NewTrace
    Assert-That ($code -eq 0) "stage 1 exit code $code (expected 0: it only starts stage 2)"
    Assert-That (Test-Trace $lines 'stage2: refused: hash') 'stage 2 refused: hash mismatch'
    $state = Get-State
    Assert-That (Test-Path -LiteralPath $P.InstalledExe) 'installed exe untouched'
    Assert-That ($state.ShortcutExists -and $state.UninstallKeyExists -and ($null -ne $state.RunValue)) 'shortcut, uninstall key and Run value untouched'
    Add-Fact "stage-2 copies left in TEMP by the refused run: $(@($state.TempCopies).Count)"
    Remove-TempCopies
}

Invoke-Phase 'upgrade over self' {
    Stop-AllPulso
    # The installed copy runs, as it would for a user; the installer must ask it to quit.
    $info = [System.Diagnostics.ProcessStartInfo]::new($P.InstalledExe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $env:SystemRoot
    $info.ArgumentList.Add('--autostart')
    $null = [System.Diagnostics.Process]::Start($info)
    Assert-That ((Find-PulsoPort) -gt 0) 'the installed copy runs before the upgrade'

    $code = Invoke-Pulso $other @('--install', '--quiet')
    $lines = Get-NewTrace
    Assert-That ($code -eq 0) "other build --install --quiet exit code $code (expected 0)"
    Assert-That (Test-Trace $lines 'a different build is installed') 'installer saw a different installed build'
    Assert-That ((Get-FileHash -LiteralPath $P.InstalledExe -Algorithm SHA256).Hash -eq (Get-FileHash -LiteralPath $other -Algorithm SHA256).Hash) 'installed copy is now the other build'
    $state = Get-State
    Assert-That ((@($state.Files).Count -eq 1) -and (@($state.Files)[0] -eq 'pulso.exe')) "install directory still holds exactly pulso.exe: [$($state.Files -join ', ')]"
    Assert-That (Wait-InstalledRunning) 'the upgraded copy was started'

    $code = Invoke-Pulso $setup @('--install', '--quiet')
    $null = Get-NewTrace
    Assert-That ($code -eq 0) "original build --install --quiet exit code $code (expected 0)"
    Assert-That ((Get-FileHash -LiteralPath $P.InstalledExe -Algorithm SHA256).Hash -eq $setupHash) 'installed copy is the original build again'
    Assert-That (Wait-InstalledRunning) 'the original build was started again'
}

Invoke-Phase 'uninstall' {
    # A phone change still to be undone (plan 4.7): the uninstaller must notice it. The quiet
    # build cannot click, so it records the question in the trace and continues.
    Remove-TempCopies
    $uninstallString = (Get-Item -LiteralPath $P.UninstallKey).GetValue('UninstallString')
    Assert-That ($uninstallString -eq "`"$($P.InstalledExe)`" --uninstall") "registered command: $uninstallString (run with --quiet)"
    Invoke-Quit
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $journal = '{"version":1,"phones":{"CI0PENDING1":{"port":8080,"reverse_created":true,"original_stayon":0,"written_stayon":2,"applied_at":' + $now + '}}}'
    New-Item -ItemType Directory -Force -Path $P.DataDir | Out-Null
    Set-Content -LiteralPath (Join-Path $P.DataDir 'phone-journal.json') -Value $journal -Encoding ascii -NoNewline
    # The app window's WebView2 profile (a quiet run never opens the window, so plant one).
    $profileDir = Join-Path $P.WebViewDir 'EBWebView'
    New-Item -ItemType Directory -Force -Path $profileDir | Out-Null
    Set-Content -LiteralPath (Join-Path $profileDir 'Local State') -Value '{}' -Encoding ascii -NoNewline

    $code = Invoke-Pulso $P.InstalledExe @('--uninstall', '--quiet')
    Wait-Stage2
    $lines = Get-NewTrace
    Assert-That ($code -eq 0) "stage 1 exit code $code (expected 0)"
    Assert-That (Test-Trace $lines 'pending phone restore for 1 phone') 'stage 1 noticed the pending phone restore (4.7 question)'
    Assert-That (Test-Trace $lines 'stage2: removed everything') 'stage 2: removed everything'
    Assert-NothingInstalled 'after uninstall' -WithData
    $copies = (Get-State).TempCopies
    $script:Results['stage2_copy_left'] = @($copies).Count
    Add-Fact "stage-2 copy left in TEMP (documented leftover): $(@($copies).Count) $($copies -join ', ')"
    Assert-That (@($copies).Count -le 1) "at most one stage-2 copy left ($(@($copies).Count))"
    Remove-TempCopies
    Assert-That (@((Get-State).TempCopies).Count -eq 0) 'the leftover copy can be deleted (not locked)'
}

# T16 (SECURITY.md): DLLs planted beside the Setup exe and beside the stage-2 uninstall copy
# (in TEMP) are never loaded, through install, start, quit and uninstall. One canary DLL
# (tests/canary/canary.rs) is copied under the name of every DLL the exe imports or
# delay-loads (dumpbin /dependents) and of DLLs Windows commonly loads for a GUI app; when
# loaded it writes `<name>.loaded` beside itself.
Invoke-Phase 'DLL canaries beside Setup and the uninstall copy' {
    Reset-Install
    $canaryDir = Join-Path $work 'dll-canary'
    New-Item -ItemType Directory -Force -Path $canaryDir | Out-Null
    $canaryDll = Join-Path $canaryDir 'canary.dll'
    & rustc --edition 2024 --crate-type cdylib -O -o $canaryDll (Join-Path $root 'tests/canary/canary.rs')
    Assert-That (($LASTEXITCODE -eq 0) -and (Test-Path -LiteralPath $canaryDll)) "canary DLL built (rustc exit $LASTEXITCODE)"
    if (-not (Test-Path -LiteralPath $canaryDll)) { return }

    $names = [Collections.Generic.SortedSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($name in 'version.dll', 'dwmapi.dll', 'uxtheme.dll', 'cryptbase.dll', 'cryptsp.dll',
        'userenv.dll', 'profapi.dll', 'propsys.dll', 'winhttp.dll', 'iphlpapi.dll', 'dbghelp.dll',
        'dbgcore.dll', 'secur32.dll', 'sspicli.dll', 'wtsapi32.dll', 'winmm.dll', 'msimg32.dll',
        'dxgi.dll', 'd3d11.dll', 'dwrite.dll', 'powrprof.dll', 'wldp.dll', 'edputil.dll',
        'urlmon.dll', 'iertutil.dll', 'netapi32.dll', 'netutils.dll', 'srvcli.dll', 'mpr.dll',
        'ntmarta.dll', 'devobj.dll', 'cfgmgr32.dll', 'textinputframework.dll', 'coremessaging.dll',
        'windows.storage.dll', 'WebView2Loader.dll', 'umpdc.dll', 'kernel.appcore.dll', 'msasn1.dll',
        'wevtapi.dll', 'winnsi.dll', 'dhcpcsvc.dll', 'dnsapi.dll', 'ntasn1.dll', 'ncrypt.dll',
        'winsta.dll', 'wkscli.dll', 'logoncli.dll', 'samcli.dll', 'dsrole.dll', 'dcomp.dll',
        'dxcore.dll', 'wintypes.dll', 'mswsock.dll', 'dpapi.dll', 'apphelp.dll', 'oleacc.dll',
        'rsaenh.dll', 'winspool.drv') { $null = $names.Add($name) }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $dumpbin = $null
    if (Test-Path -LiteralPath $vswhere) {
        $dumpbin = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
            -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
    }
    if ($dumpbin -and (Test-Path -LiteralPath $dumpbin)) {
        & $dumpbin /nologo /dependents $setup | ForEach-Object { $_.Trim() } |
            Where-Object { ($_ -match '^[\w.\-]+\.dll$') -and ($_ -notmatch '^(api|ext)-ms-') } |
            ForEach-Object { $null = $names.Add($_) }
    } else {
        Add-Fact 'dumpbin not found: fixed list of DLL names only'
    }
    $script:Results['dll_canaries'] = @($names)
    Add-Fact "canary names ($($names.Count)): $(@($names) -join ', ')"

    $tempDir = [IO.Path]::GetTempPath().TrimEnd('\')
    $planted = [Collections.Generic.List[string]]::new()
    try {
        foreach ($folder in $downloads, $tempDir) {
            foreach ($name in $names) {
                $target = Join-Path $folder $name
                if (Test-Path -LiteralPath $target) { Add-Fact "not planted, already exists: $target"; continue }
                Copy-Item -LiteralPath $canaryDll -Destination $target
                $planted.Add($target)
            }
        }
        Add-Fact "planted $($planted.Count) canaries beside $setup and in $tempDir"

        $code = Invoke-Pulso $setup @('--install', '--quiet')
        Assert-That ($code -eq 0) "Setup --install --quiet beside the canaries: exit code $code (expected 0)"
        Assert-That (Wait-InstalledRunning) 'the installed copy started'
        # The DLLs the running app has loaded (WebView2 and the tray included) are probed
        # one by one below, beside the names above.
        foreach ($process in Get-InstalledProcess) {
            try {
                foreach ($module in $process.Modules) {
                    if ($module.ModuleName -match '^[\w.\-]+\.(dll|drv)$') { $null = $names.Add($module.ModuleName) }
                }
            } catch { Add-Fact "modules of the running Pulso not read: $_" }
        }
        Invoke-Quit
        $code = Invoke-Pulso $P.InstalledExe @('--uninstall', '--quiet')
        Wait-Stage2
        $lines = Get-NewTrace
        Assert-That ($code -eq 0) "uninstall stage 1 exit code $code (expected 0)"
        Assert-That (Test-Trace $lines 'stage2: removed everything') 'stage 2 ran from TEMP beside the canaries and removed everything'

        $loaded = @($planted | Where-Object { Test-Path -LiteralPath "$_.loaded" })
        $script:Results['dll_canaries_loaded'] = $loaded
        Assert-That ($loaded.Count -eq 0) "no canary DLL was loaded: [$($loaded -join ', ')]"
    } finally {
        Stop-AllPulso
        Wait-Stage2
        foreach ($path in $planted) {
            Remove-Item -LiteralPath $path, "$path.loaded" -Force -ErrorAction SilentlyContinue
        }
        Reset-Install
    }
    Assert-That (@($planted | Where-Object { Test-Path -LiteralPath $_ }).Count -eq 0) 'every canary was removed again'

    # Then one name at a time, so a failure names the DLL: a copy of Setup alone in a folder
    # with one canary, started with --quit (it only starts and exits). A canary bound at
    # startup either runs its DllMain (marker file) or lacks the imported function
    # (STATUS_ENTRYPOINT_NOT_FOUND, 0xC0000139).
    $script:Results['dll_canaries'] = @($names)
    Add-Fact "names probed one by one ($($names.Count)): $(@($names) -join ', ')"
    $probeRoot = Join-Path $work 'dll-probe'
    $hits = [Collections.Generic.List[string]]::new()
    foreach ($name in $names) {
        $dir = Join-Path $probeRoot ($name -replace '[^\w.\-]', '_')
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $probeExe = Join-Path $dir 'probe-setup.exe'
        Copy-Item -LiteralPath $setup -Destination $probeExe -Force
        Copy-Item -LiteralPath $canaryDll -Destination (Join-Path $dir $name) -Force
        try {
            $code = Invoke-Pulso $probeExe @('--quit') -TimeoutSeconds 20
            if ($code -ne 0) { $hits.Add(('{0} (exit 0x{1:X8})' -f $name, $code)) }
        } catch {
            $hits.Add("$name ($_)")
        }
        if (Test-Path -LiteralPath (Join-Path $dir "$name.loaded")) { $hits.Add("$name (loaded)") }
    }
    $script:Results['dll_canary_probe'] = @($hits)
    Assert-That ($hits.Count -eq 0) "Setup --quit with one canary beside it, each name: [$($hits -join ', ')]"
    try {
        Remove-Item -LiteralPath $probeRoot -Recurse -Force -ErrorAction Stop
    } catch { Add-Fact "probe folder not removed: $_" }
}

Invoke-Phase 'junction in place of the install directory' {
    Reset-Install
    $canary = Join-Path $work 'canary'
    New-Item -ItemType Directory -Force -Path $canary | Out-Null
    # Same bytes as Setup, so only the link check (not the hash check) can stop stage 2.
    $canaryExe = Join-Path $canary 'pulso.exe'
    Copy-Item -LiteralPath $setup -Destination $canaryExe -Force
    New-Item -ItemType Directory -Force -Path $P.ProgramsDir | Out-Null
    $null = New-Item -ItemType Junction -Path $P.InstallDir -Target $canary
    try {
        $code = Invoke-Pulso $setup @('--uninstall', '--quiet')
        Wait-Stage2
        $lines = Get-NewTrace
        Assert-That (Test-Trace $lines 'stage2: refused: link') 'stage 2 refused: link in the way'
        Assert-That (Test-Path -LiteralPath $canaryExe) 'the file behind the junction was not deleted'

        $code = Invoke-Pulso $setup @('--install', '--quiet')
        $lines = Get-NewTrace
        Assert-That ($code -eq 1) "installer exit code $code (expected 1: refused)"
        Assert-That (Test-Trace $lines 'install: refused: link') 'installer refused: link in the way'
        Assert-That (@(Get-InstalledProcess).Count -eq 0 -and @(Get-PulsoProcess).Count -eq 0) 'nothing was started'
        $behind = @(Get-ChildItem -LiteralPath $canary -Force | ForEach-Object { $_.Name })
        Assert-That ((@($behind).Count -eq 1) -and (@($behind)[0] -eq 'pulso.exe')) "nothing was written behind the junction: [$($behind -join ', ')]"
        $state = Get-State
        Assert-That ((-not $state.ShortcutExists) -and (-not $state.UninstallKeyExists) -and ($null -eq $state.RunValue)) 'no shortcut, uninstall key or Run value was created'
    } finally {
        if (Test-Path -LiteralPath $P.InstallDir) { [IO.Directory]::Delete($P.InstallDir, $false) }
        Remove-TempCopies
    }
    Assert-That (Test-Path -LiteralPath $canaryExe) 'canary file still there after removing the junction'
}

# ---- T17 (SECURITY.md): clean uninstall, refusal of reparse points -------------------------

# A folder of files that must survive: what a link planted by someone else would point to.
function New-LinkTarget([string]$Name) {
    $target = Join-Path $work "link-target-$Name"
    if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $target | Out-Null
    Set-Content -LiteralPath (Join-Path $target 'keep.txt') -Value 'not Pulso''s' -Encoding ascii
    $target
}

# Removes a link without touching what it points to.
function Remove-Link([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { [IO.Directory]::Delete($Path, $false) }
}

Invoke-Phase 'symbolic link in place of the install directory' {
    Reset-Install
    $target = New-LinkTarget 'install'
    $targetExe = Join-Path $target 'pulso.exe'
    # Same bytes as Setup, so only the link check (not the hash check) can stop stage 2.
    Copy-Item -LiteralPath $setup -Destination $targetExe -Force
    New-Item -ItemType Directory -Force -Path $P.ProgramsDir | Out-Null
    $null = New-Item -ItemType SymbolicLink -Path $P.InstallDir -Target $target
    try {
        $null = Invoke-Pulso $setup @('--uninstall', '--quiet')
        Wait-Stage2
        $lines = Get-NewTrace
        Assert-That (Test-Trace $lines 'stage2: refused: link') 'stage 2 refused: symbolic link in the way'

        $code = Invoke-Pulso $setup @('--install', '--quiet')
        $lines = Get-NewTrace
        Assert-That ($code -eq 1) "installer exit code $code (expected 1: refused)"
        Assert-That (Test-Trace $lines 'install: refused: link') 'installer refused: symbolic link in the way'
        Assert-That (@(Get-PulsoProcess).Count -eq 0) 'nothing was started'
        $behind = @(Get-ChildItem -LiteralPath $target -Force | ForEach-Object { $_.Name } | Sort-Object)
        Assert-That (($behind -join ',') -eq 'keep.txt,pulso.exe') "nothing written or deleted behind the link: [$($behind -join ', ')]"
        $state = Get-State
        Assert-That ((-not $state.ShortcutExists) -and (-not $state.UninstallKeyExists) -and ($null -eq $state.RunValue)) 'no shortcut, uninstall key or Run value was created'
    } finally {
        Remove-Link $P.InstallDir
        Remove-TempCopies
    }
    Assert-That (Test-Path -LiteralPath $targetExe) 'the file behind the symbolic link is still there'
}

# Each data folder the uninstaller removes, replaced by a junction and by a symbolic link to a
# folder that is not Pulso's: stage 2 must refuse before deleting anything (install folder,
# shortcut and registry included), and must leave the target untouched.
Invoke-Phase 'links in place of the settings, data and WebView2 folders' {
    foreach ($kind in 'Junction', 'SymbolicLink') {
        foreach ($folder in @(
                @{ Name = 'settings'; Path = $P.ConfigDir },
                @{ Name = 'data'; Path = $P.DataDir },
                @{ Name = 'webview'; Path = $P.WebViewDir })) {
            $case = "$($folder.Name) folder as $kind"
            Reset-Install
            $code = Invoke-Pulso $setup @('--install', '--quiet')
            Assert-That ($code -eq 0) "${case}: install exit code $code (expected 0)"
            $null = Wait-InstalledRunning
            Invoke-Quit
            $target = New-LinkTarget "$($folder.Name)-$kind"
            if (Test-Path -LiteralPath $folder.Path) { Remove-Item -LiteralPath $folder.Path -Recurse -Force }
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $folder.Path) | Out-Null
            $null = New-Item -ItemType $kind -Path $folder.Path -Target $target
            try {
                $null = Get-NewTrace
                $code = Invoke-Pulso $P.InstalledExe @('--uninstall', '--quiet')
                Wait-Stage2
                $lines = Get-NewTrace
                Assert-That (Test-Trace $lines 'stage2: refused: link') "${case}: stage 2 refused"
                Assert-That (Test-Path -LiteralPath (Join-Path $target 'keep.txt')) "${case}: the file behind the link is still there"
                $state = Get-State
                Assert-That ($state.InstallDirExists -and $state.ShortcutExists -and $state.UninstallKeyExists) "${case}: nothing was removed before the refusal"
            } finally {
                Remove-Link $folder.Path
                Remove-TempCopies
            }
            # Without the link, the same install uninstalls cleanly.
            $null = Get-NewTrace
            $code = Invoke-Pulso $P.InstalledExe @('--uninstall', '--quiet')
            Wait-Stage2
            $lines = Get-NewTrace
            Assert-That (Test-Trace $lines 'stage2: removed everything') "${case}: uninstall after removing the link removed everything"
            Assert-NothingInstalled "${case}, after the clean uninstall" -WithData
            Remove-TempCopies
        }
    }
}

# A junction INSIDE the data folder (where the Android tools are kept): the uninstaller removes
# Pulso's files around it, leaves the link in place, never deletes through it, and says so.
Invoke-Phase 'junction inside the data folder' {
    Reset-Install
    $code = Invoke-Pulso $setup @('--install', '--quiet')
    Assert-That ($code -eq 0) "install exit code $code (expected 0)"
    $null = Wait-InstalledRunning
    Invoke-Quit
    $target = New-LinkTarget 'inside-data'
    New-Item -ItemType Directory -Force -Path $P.DataDir | Out-Null
    $inner = Join-Path $P.DataDir 'platform-tools'
    if (Test-Path -LiteralPath $inner) { Remove-Item -LiteralPath $inner -Recurse -Force }
    $null = New-Item -ItemType Junction -Path $inner -Target $target
    try {
        $null = Get-NewTrace
        $null = Invoke-Pulso $P.InstalledExe @('--uninstall', '--quiet')
        Wait-Stage2
        $lines = Get-NewTrace
        Assert-That (Test-Trace $lines 'stage2: left behind: links left in place') 'stage 2 reported the link it left in place'
        Assert-That (Test-Path -LiteralPath (Join-Path $target 'keep.txt')) 'the file behind the inner junction is still there'
        $state = Get-State
        Assert-That ((-not $state.InstallDirExists) -and (-not $state.ShortcutExists) -and (-not $state.UninstallKeyExists) -and ($null -eq $state.RunValue)) 'install folder, shortcut and registry entries were removed'
        Assert-That (-not $state.ConfigDirExists) 'settings folder was removed'
    } finally {
        Remove-Link $inner
        Reset-Install
    }
}

# Uninstall started while Pulso runs (no --quit first) and with a phone change still journaled:
# stage 2 stops the running copy and leaves nothing behind.
Invoke-Phase 'uninstall while Pulso is running' {
    Reset-Install
    $code = Invoke-Pulso $setup @('--install', '--quiet')
    Assert-That ($code -eq 0) "install exit code $code (expected 0)"
    Assert-That (Wait-InstalledRunning) 'the installed copy is running'
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $journal = '{"version":1,"phones":{"CI0PENDING2":{"port":8080,"reverse_created":true,"original_stayon":0,"written_stayon":2,"applied_at":' + $now + '}}}'
    New-Item -ItemType Directory -Force -Path $P.DataDir | Out-Null
    Set-Content -LiteralPath (Join-Path $P.DataDir 'phone-journal.json') -Value $journal -Encoding ascii -NoNewline
    $null = Get-NewTrace
    $code = Invoke-Pulso $P.InstalledExe @('--uninstall', '--quiet')
    Wait-Stage2
    $lines = Get-NewTrace
    Assert-That ($code -eq 0) "stage 1 exit code $code (expected 0)"
    Assert-That (Test-Trace $lines 'stage2: removed everything') 'stage 2: removed everything'
    Assert-That (@(Get-InstalledProcess).Count -eq 0) 'the running copy was stopped'
    Assert-NothingInstalled 'after uninstalling a running Pulso' -WithData
    Remove-TempCopies
}

Invoke-Phase 'v0 running: mutex' {
    Reset-Install
    $mutex = [System.Threading.Mutex]::new($false, 'Local\pulso-tray')
    try {
        $code = Invoke-Pulso $setup @('--install', '--quiet')
        $lines = Get-NewTrace
        Assert-That ($code -eq 1) "installer exit code $code while v0's mutex exists (expected 1)"
        Assert-That (Test-Trace $lines 'older Pulso holds its mutex') 'v0 detected by its mutex'
        Assert-NothingInstalled 'while v0 runs'
    } finally {
        $mutex.Dispose()
    }
}

$v0Port = 8091
$fakeV0 = {
    param([int]$Port)
    $listener = [System.Net.HttpListener]::new()
    $listener.Prefixes.Add("http://localhost:$Port/")
    $listener.Start()
    while ($true) {
        $context = $listener.GetContext()
        $bytes = [Text.Encoding]::UTF8.GetBytes('{"ready":true,"time":"12:00","host":"V0","error":null}')
        $context.Response.ContentType = 'application/json'
        $context.Response.OutputStream.Write($bytes, 0, $bytes.Length)
        $context.Response.Close()
    }
}

Invoke-Phase 'v0 running on a non-default port' {
    Reset-Install
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($P.V0Shortcut)
    $link.TargetPath = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $link.Arguments = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"C:\pulso-v0\windows\tray.ps1`" -Port $v0Port"
    $link.Save()
    Assert-That (Test-Path -LiteralPath $P.V0Shortcut) "v0 Startup shortcut planted: $($P.V0Shortcut)"
    $job = Start-Job -ScriptBlock $fakeV0 -ArgumentList $v0Port
    try {
        $deadline = (Get-Date).AddSeconds(30)
        while (-not (Test-PortAnswers $v0Port) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
        Assert-That (Test-PortAnswers $v0Port) "fake v0 (HttpListener, Server: Microsoft-HTTPAPI) answers on $v0Port"

        $code = Invoke-Pulso $setup @('--install', '--quiet')
        $lines = Get-NewTrace
        Assert-That ($code -eq 1) "installer exit code $code while v0 runs (expected 1)"
        Assert-That (Test-Trace $lines "answers on port $v0Port") "v0 detected on port $v0Port"
        Assert-That (Test-PortAnswers $v0Port) 'nothing was killed: v0 still answers'
        Assert-That (Test-Path -LiteralPath $P.V0Shortcut) 'v0 Startup shortcut untouched while v0 runs'
        Assert-NothingInstalled 'while v0 runs'
    } finally {
        Stop-Job -Job $job -ErrorAction SilentlyContinue
        Remove-Job -Job $job -Force -ErrorAction SilentlyContinue
    }
    $deadline = (Get-Date).AddSeconds(15)
    while ((Test-PortAnswers $v0Port) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }

    $code = Invoke-Pulso $setup @('--install', '--quiet')
    $lines = Get-NewTrace
    Assert-That ($code -eq 0) "installer exit code $code after v0 stopped (expected 0)"
    Assert-That (-not (Test-Path -LiteralPath $P.V0Shortcut)) 'v0 Startup shortcut removed'
    Assert-That (Test-Trace $lines "port $v0Port carried") "port $v0Port carried over"
    $configFile = Join-Path $P.ConfigDir 'config.json'
    if (Test-Path -LiteralPath $configFile) {
        $config = Read-SharedText $configFile | ConvertFrom-Json
        Assert-That ($config.port -eq $v0Port) "config.json port = $($config.port)"
    } else {
        Assert-That $false "config.json written ($configFile)"
    }
    Assert-That ((Find-PulsoPort 60) -eq $v0Port) "the new Pulso answers on the carried port $v0Port"
    Invoke-Quit
    $code = Invoke-Pulso $P.InstalledExe @('--uninstall', '--quiet')
    Wait-Stage2
    $null = Get-NewTrace
    Assert-NothingInstalled 'after uninstall' -WithData
    Remove-TempCopies
}

Invoke-Phase 'plain launch shows the install dialog (observation, UI Automation)' -Observation {
    Reset-Install
    Add-Type -AssemblyName UIAutomationClient
    Add-Type -AssemblyName UIAutomationTypes
    $process = Start-Process -FilePath $setup -PassThru
    # Keeps the process handle, so ExitCode can be read after the process ended.
    $null = $process.Handle
    $cancelledBy = $null
    try {
        $A = [System.Windows.Automation.AutomationElement]
        $byPid = New-Object System.Windows.Automation.PropertyCondition($A::ProcessIdProperty, $process.Id)
        $window = $null
        $deadline = (Get-Date).AddSeconds(30)
        while (-not $window -and (Get-Date) -lt $deadline) {
            $window = $A::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Children, $byPid)
            if (-not $window) { Start-Sleep -Milliseconds 500 }
        }
        Assert-That ($null -ne $window) 'a dialog window appeared'
        if ($window) {
            $elements = @(Get-UiaDescendants $window)
            $names = @($elements | ForEach-Object { $_.Name } | Where-Object { $_ } | Select-Object -Unique)
            Add-Fact "dialog texts: $(($names | Select-Object -First 16) -join ' | ')"
            Assert-That (@($names | Where-Object { $_ -like '*Install Pulso on this PC*' }).Count -gt 0) 'the dialog asks "Install Pulso on this PC?"'
            Assert-That (@($names | Where-Object { $_ -like '*Android SDK terms*' }).Count -gt 0) 'the dialog names the Android SDK terms'
            Add-Fact "task dialog with the autostart checkbox: $(@($names | Where-Object { $_ -eq 'Start Pulso when I sign in' }).Count -gt 0)"
            try {
                Add-Type -AssemblyName System.Windows.Forms, System.Drawing
                $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
                $bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
                $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
                $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
                $bitmap.Save((Join-Path $OutDir 'install-dialog.png'))
                $graphics.Dispose(); $bitmap.Dispose()
            } catch { Add-Fact "screenshot failed: $($_.Exception.Message)" }

            # Ways to cancel, most direct first. How a task dialog exposes its Cancel (control
            # type, name with an accelerator, control or raw view) is not a product property,
            # so the absence of such an element is a fact, not a failure: what is asserted is
            # that the dialog can be cancelled and that nothing is installed afterwards.
            $invokePattern = [System.Windows.Automation.InvokePattern]::Pattern
            $steps = [System.Collections.Generic.List[object]]::new()
            $named = @($elements | Where-Object { $_.Key -eq 'cancel' })
            if (@($named).Count -gt 0) {
                Add-Fact "elements named Cancel: $((@($named) | ForEach-Object { "$($_.Type) class '$($_.Class)' invoke=$($_.CanInvoke)" }) -join '; ')"
            } else {
                $invokable = @($elements | Where-Object { $_.CanInvoke } | ForEach-Object { "$($_.Type) '$($_.Name)'" } | Select-Object -First 12)
                Add-Fact "no element named Cancel is exposed to UI Automation; invokable elements: $($invokable -join '; ')"
            }
            foreach ($item in @($named | Where-Object { $_.CanInvoke })) {
                $steps.Add([pscustomobject]@{
                        Label  = "InvokePattern on the $($item.Type) named '$($item.Name)' (class '$($item.Class)')"
                        Target = $item.Element
                        Action = { param($target) $target.GetCurrentPattern($invokePattern).Invoke() }
                    })
            }
            # A label inside the button: the button is the nearest ancestor that can be invoked.
            foreach ($item in @($named | Where-Object { -not $_.CanInvoke })) {
                try {
                    $ancestor = $item.Element
                    foreach ($level in 1..2) {
                        $ancestor = [System.Windows.Automation.TreeWalker]::RawViewWalker.GetParent($ancestor)
                        if ($null -eq $ancestor -or $ancestor -eq $window) { break }
                        if ([bool]$ancestor.GetCurrentPropertyValue($A::IsInvokePatternAvailableProperty)) {
                            $steps.Add([pscustomobject]@{
                                    Label  = "InvokePattern on the ancestor (level $level) of the $($item.Type) named '$($item.Name)'"
                                    Target = $ancestor
                                    Action = { param($target) $target.GetCurrentPattern($invokePattern).Invoke() }
                                })
                            break
                        }
                    }
                } catch { Add-Fact "no invokable ancestor for the $($item.Type) named '$($item.Name)': $($_.Exception.Message)" }
            }
            # The dialog allows cancellation (TDF_ALLOW_DIALOG_CANCELLATION; a message box
            # with a Cancel button behaves the same): closing the window or Esc is a Cancel.
            # The managed UI Automation client has no LegacyIAccessible pattern, so there is
            # no DoDefaultAction step.
            $steps.Add([pscustomobject]@{
                    Label  = 'WindowPattern.Close on the dialog window'
                    Target = $window
                    Action = { param($target) $target.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close() }
                })
            $steps.Add([pscustomobject]@{
                    Label  = 'WM_CLOSE to the dialog window (Process.CloseMainWindow)'
                    Target = $process
                    Action = { param($target) $target.Refresh(); if (-not $target.CloseMainWindow()) { throw 'the process has no main window' } }
                })
            $steps.Add([pscustomobject]@{
                    Label  = 'Escape key sent to the focused dialog'
                    Target = $window
                    Action = {
                        param($target)
                        Add-Type -AssemblyName System.Windows.Forms
                        $target.SetFocus()
                        [System.Windows.Forms.SendKeys]::SendWait('{ESC}')
                    }
                })
            foreach ($step in $steps) {
                try {
                    & $step.Action $step.Target
                } catch {
                    Add-Fact "$($step.Label): $($_.Exception.Message)"
                }
                if ($process.WaitForExit(8000)) { $cancelledBy = $step.Label; break }
                Add-Fact "$($step.Label): the dialog stayed open"
            }
            if ($cancelledBy) { Add-Fact "cancelled by: $cancelledBy" }
            Assert-That ($null -ne $cancelledBy) 'the dialog can be cancelled and the installer ends'
            if ($process.HasExited) { Assert-That ($process.ExitCode -eq 1) "exit code after Cancel $($process.ExitCode) (expected 1)" }
        }
    } finally {
        if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    }
    $lines = Get-NewTrace
    if ($cancelledBy) { Assert-That (Test-Trace $lines 'install: cancelled by the user') 'trace: cancelled by the user' }
    Assert-NothingInstalled 'after Cancel'
}

Invoke-Phase 'final state' {
    Stop-AllPulso
    Assert-NothingInstalled 'at the end'
    $verdict = if ($script:Failures.Count -eq 0) { 'all assertions passed' } else { "$($script:Failures.Count) assertion(s) failed" }
    Add-Fact "VERDICT: $verdict"
    if ($script:Results.Contains('stage2_copy_left')) { Add-Fact "stage-2 copy left in TEMP after uninstall: $($script:Results['stage2_copy_left'])" }
}

Write-InstallReport
Reset-Install

if ($script:Failures.Count -gt 0) {
    Write-Host "::error title=install-windows::$(ConvertTo-CommandData ("$($script:Failures.Count) assertion(s) failed:`n" + ($script:Failures -join "`n")))"
    exit 1
}
