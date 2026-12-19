# app.yml, job `ui-windows` (plan 6.2, milestone M6): drives the shipped pulso.exe on the
# GitHub-hosted Windows runner. Nothing here runs on a user's PC.
#
#  1. Preflight: the WebView2 runtime version (registry), or a failure when it is absent.
#  2. `--ui-selftest` once without a scripted state, then once per state of plan table 4.5
#     (`--ui-state <key> --ui-hold 3`): every report must say selftest_ok, a screenshot is
#     taken of each state, and UI Automation looks for the status text (recorded as a
#     warning when it cannot find it; the self-test report is the gate).
#  3. Every action of table 4.5 is reachable from the setup view in at least one state.
#  4. Lifecycle against a fake adb server (a tiny smart-socket server below): the phone is
#     set up (reverse + stay awake), an idle tray-only process has no webview child, a second
#     launch keeps one process and shows the window, the first close shows the hint and keeps
#     the window, the next close destroys it and leaves no webview process, and `--quit`
#     puts the phone back (reverse removed, stay awake restored) and ends within 10 s.
#  5. Quit with a hung adb server (accepts, never answers) also ends within 10 s.
#  6. The Claude Code hook under Git Bash, from a path with a space: the GUI-subsystem exe gets
#     its standard input and bash waits for it (the state file exists when bash returns); a
#     missing program or one that does not know the flag neither blocks nor prints; the
#     status line bridge prints its line, and its wrapper hands the input on to the user's
#     command, also when pulso.exe is missing.
#
# Phases 2 to 6 belong to two parts, which app.yml runs side by side on two runners:
#   -Part states     phases 2 and 3 (the self-test of every state);
#   -Part lifecycle  phases 4, 5 and 6 (lifecycle, quit, Claude Code hook);
#   -Part all        everything, one phase after another (the default; the release uses it).
# The preflight, the clean profile and the report run in every part. Phase 6 uses the settings
# left by phases 4 and 5, so these three stay together; nothing else passes from phase to phase.
# $phaseParts below gives each phase its one part. The run fails when the phases that ran are
# not the phases of the part, and tests/ci/policy.sh fails when app.yml does not run every part.
#
# Output: screenshots, reports, the fake adb logs and Pulso's log under -OutDir, one
# ::notice with the facts and one ::error per failed gate.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [ValidateSet('all', 'states', 'lifecycle')][string]$Part = 'all'
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Continue'

$Exe = (Resolve-Path -LiteralPath $Exe).ProviderPath
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).ProviderPath
$processName = [IO.Path]::GetFileNameWithoutExtension($Exe)
$logDir = Join-Path $env:LOCALAPPDATA 'Pulso\logs'
$dataDir = Join-Path $env:LOCALAPPDATA 'Pulso'

$facts = [ordered]@{}
$failures = New-Object System.Collections.Generic.List[string]
$warnings = New-Object System.Collections.Generic.List[string]

# The part of each phase. A new phase needs a line here and an `if (Enter-Phase '<name>')` block.
$phaseParts = [ordered]@{
    'Self-test of every state'            = 'states'
    'Lifecycle against a fake adb server' = 'lifecycle'
    'Quit with a hung adb server'         = 'lifecycle'
    'Claude Code hook under Git Bash'     = 'lifecycle'
}
$phasesExpected = @($phaseParts.Keys | Where-Object { $Part -eq 'all' -or $phaseParts[$_] -eq $Part })
$phasesRun = New-Object System.Collections.Generic.List[string]
$title = if ($Part -eq 'all') { 'ui-windows' } else { "ui-windows $Part" }
if ($phasesExpected.Count -eq 0) {
    Write-Host "::error title=${title}::no phase belongs to the part '$Part'; nothing would be tested"
    exit 1
}
$facts['part'] = $Part

# Every action named in plan table 4.5 (wire names of crates/pulso-app/src/commands.rs).
$tableActions = @(
    'try_again', 'use_tools_folder', 'open_log_folder', 'open_download_page', 'download_tools',
    'show_on_phone', 'use_another_port', 'open_help', 'copy_report', 'choose_phone',
    'use_automatic_phone', 'preview_on_pc', 'accept_terms', 'view_terms'
)

function ConvertTo-CommandData([string]$Text) {
    $Text.Replace('%', '%25').Replace("`r", '%0D').Replace("`n", '%0A')
}

function Add-Failure([string]$Text) {
    $failures.Add($Text)
    Write-Host "FAIL: $Text"
}

# Does this run include the phase? Also records it, for the check in the report.
function Enter-Phase([string]$Name) {
    if (-not $phaseParts.Contains($Name)) {
        Add-Failure "the phase '$Name' belongs to no part (see `$phaseParts)"
        return $false
    }
    if ($phasesExpected -notcontains $Name) { return $false }
    $phasesRun.Add($Name)
    Write-Host "$(Get-Date -Format 'HH:mm:ss') phase: $Name"
    return $true
}

function Wait-Until([int]$Seconds, [scriptblock]$Condition) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return [bool](& $Condition)
}

function Get-PulsoProcess { @(Get-Process -Name $processName -ErrorAction SilentlyContinue) }

function Get-WebViewCount { @(Get-Process -Name 'msedgewebview2' -ErrorAction SilentlyContinue).Count }

function Stop-Pulso {
    foreach ($p in (Get-PulsoProcess)) {
        try { $p.Kill() } catch { Write-Host "kill failed: $($_.Exception.Message)" }
    }
    Start-Sleep -Seconds 1
}

# No settings, no markers, no journal, no log.
function Clear-Profile {
    Remove-Item -LiteralPath $dataDir -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath (Join-Path $env:APPDATA 'Pulso') -Recurse -Force -ErrorAction SilentlyContinue
}

function Test-LogContains([string]$Text) {
    if (-not (Test-Path -LiteralPath $logDir)) { return $false }
    foreach ($file in (Get-ChildItem -LiteralPath $logDir -Filter '*.log' -File)) {
        if (Select-String -LiteralPath $file.FullName -SimpleMatch -Pattern $Text -Quiet) { return $true }
    }
    return $false
}

function Save-Screenshot([string]$Path) {
    try {
        Add-Type -AssemblyName System.Windows.Forms
        Add-Type -AssemblyName System.Drawing
        $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
        $bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
        $graphics.Dispose()
        $bitmap.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Dispose()
        return $true
    } catch {
        Write-Host "screenshot failed: $($_.Exception.Message)"
        return $false
    }
}

# UI Automation: is an element whose name contains $Text on screen in process $ProcessId?
function Test-UiaText([int]$ProcessId, [string]$Text) {
    try {
        Add-Type -AssemblyName UIAutomationClient
        Add-Type -AssemblyName UIAutomationTypes
        $root = [System.Windows.Automation.AutomationElement]::RootElement
        $byPid = New-Object System.Windows.Automation.PropertyCondition(
            [System.Windows.Automation.AutomationElement]::ProcessIdProperty, $ProcessId)
        $windows = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $byPid)
        $deadline = (Get-Date).AddSeconds(5)
        while ((Get-Date) -lt $deadline) {
            foreach ($window in $windows) {
                $all = $window.FindAll([System.Windows.Automation.TreeScope]::Descendants,
                    [System.Windows.Automation.Condition]::TrueCondition)
                foreach ($element in $all) {
                    if ("$($element.Current.Name)".Contains($Text)) { return $true }
                }
            }
            Start-Sleep -Milliseconds 500
            $windows = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $byPid)
        }
    } catch {
        Write-Host "UI Automation failed: $($_.Exception.Message)"
    }
    return $false
}

# ---------------------------------------------------------------------------------------------
# A fake adb server: the smart-socket replies Pulso's wire client needs, one phone FAKE0001,
# and the phone-side state (reverse rule, stay awake) in memory. Every request is logged.
# With -Hang it accepts connections and never answers.
# ---------------------------------------------------------------------------------------------
$fakeAdb = {
    param([int]$Port, [string]$LogPath, [bool]$Hang)
    $listener = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, $Port)
    $listener.Start()
    $held = New-Object System.Collections.ArrayList
    $ascii = [System.Text.Encoding]::ASCII
    $stayOn = 0
    $reversePort = 0
    $suffix = '; echo __pulso_rc=$?'

    function Read-Exact($Stream, [int]$Count) {
        $buffer = New-Object byte[] $Count
        $offset = 0
        while ($offset -lt $Count) {
            $read = $Stream.Read($buffer, $offset, $Count - $offset)
            if ($read -le 0) { return $null }
            $offset += $read
        }
        return , $buffer
    }

    function Send-Text($Stream, [string]$Text) {
        $bytes = [System.Text.Encoding]::ASCII.GetBytes($Text)
        $Stream.Write($bytes, 0, $bytes.Length)
        $Stream.Flush()
    }

    function Send-Block($Stream, [string]$Text) {
        Send-Text $Stream ('OKAY' + ('{0:x4}' -f $Text.Length) + $Text)
    }

    while ($true) {
        # Never blocked in AcceptTcpClient: Stop-Job cannot interrupt that call and gives up only
        # after two minutes. A client that connects meanwhile waits in the backlog.
        while (-not $listener.Pending()) { Start-Sleep -Milliseconds 20 }
        $client = $listener.AcceptTcpClient()
        if ($Hang) {
            [void]$held.Add($client)
            Add-Content -LiteralPath $LogPath -Value 'accepted (hung)'
            continue
        }
        try {
            $client.ReceiveTimeout = 5000
            $stream = $client.GetStream()
            while ($true) {
                $prefix = Read-Exact $stream 4
                if ($null -eq $prefix) { break }
                $length = [Convert]::ToInt32($ascii.GetString($prefix), 16)
                $body = Read-Exact $stream $length
                if ($null -eq $body) { break }
                $request = $ascii.GetString($body)
                Add-Content -LiteralPath $LogPath -Value $request
                if ($request -eq 'host:version') { Send-Block $stream '0029'; break }
                if ($request -eq 'host:devices-l' -or $request -eq 'host:devices') {
                    Send-Block $stream "FAKE0001               device product:fake model:Fake_Phone device:fake transport_id:1`n"
                    break
                }
                if ($request -like 'host:transport:*') { Send-Text $stream 'OKAY'; continue }
                if ($request -eq 'reverse:list-forward') {
                    $list = ''
                    if ($reversePort -gt 0) { $list = "host-1 tcp:$reversePort tcp:$reversePort`n" }
                    Send-Block $stream $list
                    break
                }
                if ($request -like 'reverse:forward:*') {
                    if ($request -match 'tcp:(\d+);') { $reversePort = [int]$Matches[1] }
                    Send-Text $stream 'OKAYOKAY'
                    break
                }
                if ($request -like 'reverse:killforward:*') {
                    $reversePort = 0
                    Send-Text $stream 'OKAYOKAY'
                    break
                }
                if ($request -like 'shell:*') {
                    $command = $request.Substring(6)
                    if ($command.EndsWith($suffix)) { $command = $command.Substring(0, $command.Length - $suffix.Length) }
                    $output = ''
                    if ($command -eq 'settings get global stay_on_while_plugged_in') { $output = "$stayOn`n" }
                    elseif ($command -eq 'svc power stayon usb') { $stayOn = 2 }
                    elseif ($command -eq 'svc power stayon false') { $stayOn = 0 }
                    elseif ($command -eq 'svc power stayon ac') { $stayOn = 1 }
                    elseif ($command -match '^settings put global stay_on_while_plugged_in (\d)$') { $stayOn = [int]$Matches[1] }
                    elseif ($command -eq 'pm list packages -e') { $output = "package:com.android.chrome`n" }
                    elseif ($command -like 'am start *') { $output = "Starting: Intent { act=android.intent.action.VIEW }`n" }
                    Send-Text $stream ('OKAY' + $output + "__pulso_rc=0`n")
                    break
                }
                if ($request -eq 'host:kill') { Send-Text $stream 'OKAY'; break }
                Send-Text $stream ('FAIL' + ('{0:x4}' -f 7) + 'unknown')
                break
            }
        } catch {
            Add-Content -LiteralPath $LogPath -Value "error: $($_.Exception.Message)"
        } finally {
            $client.Close()
        }
    }
}

# ---------------------------------------------------------------------------------------------
# 1. Preflight
# ---------------------------------------------------------------------------------------------
$clientGuid = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
$webview2 = 'absent'
foreach ($key in @(
        "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\$clientGuid",
        "HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$clientGuid",
        "HKCU:\Software\Microsoft\EdgeUpdate\Clients\$clientGuid")) {
    $item = Get-ItemProperty -LiteralPath $key -Name 'pv' -ErrorAction SilentlyContinue
    if ($item -and $item.pv -and $item.pv -ne '0.0.0.0') { $webview2 = "$($item.pv)"; break }
}
$facts['webview2_runtime'] = $webview2
$os = Get-CimInstance Win32_OperatingSystem
$facts['os'] = "$($os.Caption) $($os.Version)"
if ($webview2 -eq 'absent') {
    Write-Host "::error title=${title}::The WebView2 runtime is absent on this runner; the window cannot be tested."
    exit 1
}

Stop-Pulso
# A clean profile: nothing from an earlier step.
Clear-Profile

function Invoke-SelfTest([string]$Name, [string[]]$Extra, [switch]$Screenshot) {
    $json = Join-Path $OutDir "selftest-$Name.json"
    $rendered = "$json.rendered"
    Remove-Item -LiteralPath $json, $rendered -ErrorAction SilentlyContinue
    $arguments = @('--ui-selftest', "`"$json`"") + $Extra
    $process = Start-Process -FilePath $Exe -ArgumentList $arguments -PassThru
    $null = $process.Handle
    if ($Screenshot) {
        if (Wait-Until 60 { Test-Path -LiteralPath $rendered }) {
            Start-Sleep -Milliseconds 700
            $null = Save-Screenshot (Join-Path $OutDir "screenshot-$Name.png")
        } else {
            Add-Failure "${Name}: the window never rendered the state"
        }
    }
    $code = -999
    if ($process.WaitForExit(120000)) { $code = [int]$process.ExitCode } else { try { $process.Kill() } catch { Write-Host 'kill failed' } }
    $report = $null
    if (Test-Path -LiteralPath $json) { $report = Get-Content -LiteralPath $json -Raw | ConvertFrom-Json }
    return [pscustomobject]@{ Code = $code; Report = $report; ProcessId = $process.Id }
}

# ---------------------------------------------------------------------------------------------
# 2. Self-test, plain and per state
# ---------------------------------------------------------------------------------------------
if (Enter-Phase 'Self-test of every state') {
    $plain = Invoke-SelfTest 'plain' @() -Screenshot
    $facts['selftest_plain_exit'] = $plain.Code
    if ($plain.Code -ne 0 -or $null -eq $plain.Report -or -not $plain.Report.selftest_ok) {
        Add-Failure "plain --ui-selftest failed (exit $($plain.Code))"
    }
    if ($null -eq $plain.Report) {
        Write-Host "::error title=${title}::no self-test report; stopping"
        exit 1
    }
    $facts['webview_version'] = "$($plain.Report.webview_version)"
    $facts['window_url'] = "$($plain.Report.window_url)"
    $facts['dll_policy'] = "$($plain.Report.dll_policy)"
    $facts['probe'] = "$($plain.Report.probe.fragment)"
    # The self-test sent the main window to http://localhost:<port>/; the guard must have logged it.
    $facts['navigation_block_logged'] = Test-LogContains 'navigation away from the bundled page was blocked'
    if (-not $facts['navigation_block_logged']) { Add-Failure 'the navigation guard did not log a blocked navigation' }

    $reachable = @{}
    $states = @($plain.Report.all_states)
    $facts['states'] = $states.Count
    $passed = 0
    foreach ($state in $states) {
        $run = Invoke-SelfTest $state @('--ui-state', $state, '--ui-hold', '3') -Screenshot
        if ($run.Code -ne 0 -or $null -eq $run.Report -or -not $run.Report.selftest_ok) {
            $flags = ''
            if ($null -ne $run.Report) {
                $flags = ($run.Report.flags.PSObject.Properties | Where-Object { -not $_.Value } | ForEach-Object { $_.Name }) -join ','
            }
            Add-Failure "state ${state}: self-test failed (exit $($run.Code); false flags: $flags)"
            continue
        }
        $passed += 1
        foreach ($action in @($run.Report.page.actions)) { $reachable["$action"] = $true }
    }
    $facts['states_passed'] = $passed
    $missing = @($tableActions | Where-Object { -not $reachable.ContainsKey($_) })
    $facts['table_actions_missing'] = if ($missing.Count) { $missing -join ',' } else { 'none' }
    if ($missing.Count) { Add-Failure "actions of table 4.5 never reachable from the setup view: $($missing -join ', ')" }

    # UI Automation sees the status text of one state (informational).
    $uiaRun = Start-Process -FilePath $Exe -ArgumentList @('--ui-selftest', "`"$(Join-Path $OutDir 'selftest-uia.json')`"", '--ui-state', 'no_phone', '--ui-hold', '15') -PassThru
    $null = $uiaRun.Handle
    $uiaFound = $false
    if (Wait-Until 60 { Test-Path -LiteralPath (Join-Path $OutDir 'selftest-uia.json.rendered') }) {
        $uiaFound = Test-UiaText $uiaRun.Id 'Plug your phone into this PC with a USB cable.'
    }
    $null = $uiaRun.WaitForExit(120000)
    $facts['uia_status_text_found'] = $uiaFound
    if (-not $uiaFound) { $warnings.Add('UI Automation did not find the status text of no_phone') }

    # The log of this phase, then a clean profile for whatever runs next.
    Stop-Pulso
    if (Test-Path -LiteralPath $logDir) {
        Copy-Item -LiteralPath $logDir -Destination (Join-Path $OutDir 'pulso-logs-selftest') -Recurse -Force
    }
    Clear-Profile
}

# ---------------------------------------------------------------------------------------------
# 4. Lifecycle against the fake adb server
# ---------------------------------------------------------------------------------------------
if (Enter-Phase 'Lifecycle against a fake adb server') {
    $fakeLog = Join-Path $OutDir 'fake-adb.log'
    $fakePort = 5137
    $fake = Start-Job -ScriptBlock $fakeAdb -ArgumentList $fakePort, $fakeLog, $false
    Start-Sleep -Seconds 3
    function Test-FakeSaw([string]$Text) {
        (Test-Path -LiteralPath $fakeLog) -and [bool](Select-String -LiteralPath $fakeLog -SimpleMatch -Pattern $Text -Quiet)
    }

    $env:ANDROID_ADB_SERVER_PORT = "$fakePort"
    $webviewBaseline = Get-WebViewCount
    $first = Start-Process -FilePath $Exe -ArgumentList '--autostart' -PassThru
    $null = $first.Handle
    $facts['phone_reverse_added'] = Wait-Until 60 { Test-FakeSaw 'reverse:forward:norebind:tcp:' }
    $facts['phone_stay_awake_set'] = Wait-Until 30 { Test-FakeSaw 'shell:svc power stayon usb' }
    $facts['phone_page_opened'] = Wait-Until 30 { Test-FakeSaw 'shell:am start -a android.intent.action.VIEW' }
    if (-not $facts['phone_reverse_added']) { Add-Failure 'the phone loop never added the reverse rule on the fake adb server' }
    if (-not $facts['phone_stay_awake_set']) { Add-Failure 'the phone loop never turned stay awake on' }

    $first.Refresh()
    if ($first.HasExited) {
        Add-Failure "the tray-only process exited early (code $($first.ExitCode))"
    } else {
        $facts['idle_working_set_bytes'] = $first.WorkingSet64
        $facts['idle_webview_processes'] = (Get-WebViewCount) - $webviewBaseline
        if ($facts['idle_webview_processes'] -gt 0) { Add-Failure 'a webview process exists while only the tray is shown' }

        # Second launch: exits by itself, the first instance shows its window.
        $second = Start-Process -FilePath $Exe -PassThru
        $null = $second.Handle
        $facts['second_launch_exited'] = $second.WaitForExit(20000)
        $facts['second_launch_forwarded'] = Wait-Until 15 { Test-LogContains 'lifecycle: second launch shows the window' }
        $facts['processes_after_second_launch'] = @(Get-PulsoProcess).Count
        if (-not $facts['second_launch_forwarded'] -or $facts['processes_after_second_launch'] -ne 1) {
            Add-Failure 'single instance: the second launch was not forwarded or left a second process'
        }
        $facts['window_created'] = Wait-Until 45 { Test-LogContains 'lifecycle: window created' }
        Start-Sleep -Seconds 3
        $null = Save-Screenshot (Join-Path $OutDir 'screenshot-lifecycle-window.png')

        # First close: the hint is shown inside the window, which stays.
        $first.Refresh()
        if ($first.MainWindowHandle -ne [IntPtr]::Zero) { $null = $first.CloseMainWindow() }
        $facts['close_hint_shown'] = Wait-Until 15 { Test-LogContains 'lifecycle: close hint shown' }
        Start-Sleep -Seconds 2
        $null = Save-Screenshot (Join-Path $OutDir 'screenshot-lifecycle-close-hint.png')
        if (-not $facts['close_hint_shown']) { Add-Failure 'the first close did not show the still-running hint' }

        # Second close while the hint is on screen counts as its OK: the hint is recorded, the
        # window is destroyed and its webview goes away.
        $first.Refresh()
        if ($first.MainWindowHandle -ne [IntPtr]::Zero) { $null = $first.CloseMainWindow() }
        $facts['window_destroyed'] = Wait-Until 15 { Test-LogContains 'lifecycle: window main destroyed' }
        $facts['close_hint_recorded'] = Test-Path -LiteralPath (Join-Path $dataDir 'close-hint-shown')
        if (-not $facts['close_hint_recorded']) { Add-Failure 'the second close did not record the still-running hint' }
        Start-Sleep -Seconds 5
        $first.Refresh()
        $facts['alive_after_close'] = -not $first.HasExited
        $facts['webview_processes_after_close'] = (Get-WebViewCount) - $webviewBaseline
        if (-not $facts['window_destroyed']) { Add-Failure 'the window was not destroyed on close' }
        if (-not $facts['alive_after_close']) { Add-Failure 'the process ended when its window closed' }
        if ($facts['webview_processes_after_close'] -gt 0) { Add-Failure 'msedgewebview2.exe left after the window closed' }

        # Quit: the phone is put back and the process ends within 10 s.
        $watch = [Diagnostics.Stopwatch]::StartNew()
        $quit = Start-Process -FilePath $Exe -ArgumentList '--quit' -PassThru
        $null = $quit.Handle
        $facts['quit_exited'] = $first.WaitForExit(15000)
        $facts['quit_ms'] = $watch.ElapsedMilliseconds
        $null = $quit.WaitForExit(15000)
        if (-not $facts['quit_exited'] -or $facts['quit_ms'] -gt 10000) { Add-Failure "Quit took $($facts['quit_ms']) ms (limit 10000)" }
        $facts['restore_reverse_removed'] = Test-FakeSaw 'reverse:killforward:tcp:'
        $facts['restore_stay_awake'] = Test-FakeSaw 'shell:svc power stayon false'
        if (-not $facts['restore_reverse_removed']) { Add-Failure 'Quit did not remove the reverse rule' }
        if (-not $facts['restore_stay_awake']) { Add-Failure 'Quit did not put stay awake back' }
    }
    Stop-Pulso
    Stop-Job -Job $fake -ErrorAction SilentlyContinue
    Receive-Job -Job $fake -ErrorAction SilentlyContinue | Out-Null
    Remove-Job -Job $fake -Force -ErrorAction SilentlyContinue
}

# ---------------------------------------------------------------------------------------------
# 5. Quit with a hung adb server
# ---------------------------------------------------------------------------------------------
if (Enter-Phase 'Quit with a hung adb server') {
    $hungLog = Join-Path $OutDir 'fake-adb-hung.log'
    $hungPort = 5139
    $hung = Start-Job -ScriptBlock $fakeAdb -ArgumentList $hungPort, $hungLog, $true
    Start-Sleep -Seconds 3
    $env:ANDROID_ADB_SERVER_PORT = "$hungPort"
    $stuck = Start-Process -FilePath $Exe -ArgumentList '--autostart' -PassThru
    $null = $stuck.Handle
    Start-Sleep -Seconds 8
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $quit = Start-Process -FilePath $Exe -ArgumentList '--quit' -PassThru
    $null = $quit.Handle
    $facts['hung_quit_exited'] = $stuck.WaitForExit(15000)
    $facts['hung_quit_ms'] = $watch.ElapsedMilliseconds
    $null = $quit.WaitForExit(15000)
    if (-not $facts['hung_quit_exited'] -or $facts['hung_quit_ms'] -gt 10000) {
        Add-Failure "Quit with a hung adb server took $($facts['hung_quit_ms']) ms (limit 10000)"
    }
    Remove-Item Env:\ANDROID_ADB_SERVER_PORT -ErrorAction SilentlyContinue
    Stop-Pulso
    Stop-Job -Job $hung -ErrorAction SilentlyContinue
    Remove-Job -Job $hung -Force -ErrorAction SilentlyContinue
}

# ---------------------------------------------------------------------------------------------
# 6. Claude Code hook under Git Bash
# ---------------------------------------------------------------------------------------------
if (Enter-Phase 'Claude Code hook under Git Bash') {
    # Claude Code runs `"<path with a space>/pulso.exe" --ai-hook` with Git Bash and the event on
    # standard input. The GUI-subsystem exe must get that input, print nothing, and bash must wait
    # for it: the state file exists as soon as bash returns.
    $gitBash = Join-Path $env:ProgramFiles 'Git\bin\bash.exe'
    $configFile = Join-Path $env:APPDATA 'Pulso\config.json'
    $configBefore = $null
    if (Test-Path -LiteralPath $configFile) { $configBefore = [IO.File]::ReadAllText($configFile) }
    $utf8 = New-Object Text.UTF8Encoding($false)
    if (-not (Test-Path -LiteralPath $gitBash)) {
        Add-Failure "Git Bash not found at $gitBash"
    } else {
        $hookDir = Join-Path $OutDir 'Pulso Hook'
        New-Item -ItemType Directory -Force -Path $hookDir | Out-Null
        Copy-Item -LiteralPath $Exe -Destination (Join-Path $hookDir 'pulso.exe') -Force
        $config = New-Object PSObject
        if ($configBefore) { $config = $configBefore | ConvertFrom-Json }
        $config | Add-Member -NotePropertyName 'ai_waiting' -NotePropertyValue $true -Force
        $config | Add-Member -NotePropertyName 'ai_usage' -NotePropertyValue $true -Force
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $configFile) | Out-Null
        [IO.File]::WriteAllText($configFile, ($config | ConvertTo-Json -Depth 4), $utf8)
        $program = (Join-Path $hookDir 'pulso.exe').Replace('\', '/')
        $script = Join-Path $OutDir 'hook-command.sh'
        # The entry as Pulso writes it (hook_command in pulso-core/src/ai/claude.rs).
        $guard = '>/dev/null 2>&1 || true'
        [IO.File]::WriteAllText($script, "`"$program`" --ai-hook $guard`n", $utf8)
        $session = 'ui-windows-hook-check'
        $hookEvent = '{"session_id":"' + $session + '","hook_event_name":"Notification","notification_type":"permission_prompt","message":"x"}'
        $stateFile = Join-Path $dataDir "ai\session-claude-$session.json"
        Remove-Item -LiteralPath $stateFile -ErrorAction SilentlyContinue
        $hookOutput = $hookEvent | & $gitBash $script.Replace('\', '/') 2>&1
        $facts['hook_bash_exit'] = $LASTEXITCODE
        $facts['hook_output'] = "$hookOutput"
        $facts['hook_state_written'] = Test-Path -LiteralPath $stateFile
        $facts['hook_state'] = ''
        if ($facts['hook_state_written']) {
            $facts['hook_state'] = "$(([IO.File]::ReadAllText($stateFile) | ConvertFrom-Json).state)"
        }
        if ($facts['hook_bash_exit'] -ne 0) { Add-Failure "the hook under Git Bash exited with $($facts['hook_bash_exit'])" }
        if ($facts['hook_output']) { Add-Failure "the hook printed something: $($facts['hook_output'])" }
        if ($facts['hook_state'] -ne 'waiting') {
            Add-Failure 'the hook under Git Bash did not write the waiting state before bash returned'
        }
        # Nothing behind the entry may block Claude Code (exit code 2) or print: the program is gone,
        # it is another version that does not know the flag, or it gets arguments it does not know.
        # "alone" is the real hook without the ending of the entry, which would hide a failure.
        $gone = "$($hookDir.Replace('\', '/'))/gone.exe"
        $hookCases = @(
            @{ Name = 'alone'; Command = "`"$program`" --ai-hook"; Exit = 0 },
            @{ Name = 'missing'; Command = "`"$gone`" --ai-hook $guard"; Exit = 0 },
            @{ Name = 'other_version'; Command = "`"$program`" --no-such-flag $guard"; Exit = 0 },
            @{ Name = 'more_arguments'; Command = "`"$program`" --ai-hook --no-such-flag"; Exit = 0 },
            @{ Name = 'unknown_flag'; Command = "`"$program`" --no-such-flag 2>/dev/null"; Exit = 64 }
        )
        foreach ($case in $hookCases) {
            $caseScript = Join-Path $OutDir "hook-$($case.Name).sh"
            [IO.File]::WriteAllText($caseScript, "$($case.Command)`n", $utf8)
            $caseOutput = $hookEvent | & $gitBash $caseScript.Replace('\', '/') 2>&1
            $caseExit = $LASTEXITCODE
            $facts["hook_$($case.Name)_exit"] = $caseExit
            if ($caseExit -ne $case.Exit) { Add-Failure "the hook case $($case.Name) exited with $caseExit (expected $($case.Exit))" }
            if ("$caseOutput") { Add-Failure "the hook case $($case.Name) printed: $caseOutput" }
        }
        # The status line bridge: alone it prints Pulso's line; wrapping the user's command (here
        # `cat`) it hands the input on unchanged, also when pulso.exe is missing (`|| cat`).
        $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        $statusInput = '{"model":{"display_name":"Opus"},"rate_limits":{"five_hour":{"used_percentage":23,"resets_at":' + ($now + 3600) + '},"seven_day":{"used_percentage":41,"resets_at":' + ($now + 86400) + '}}}'
        $usageFile = Join-Path $dataDir 'ai\usage-claude.json'
        Remove-Item -LiteralPath $usageFile -ErrorAction SilentlyContinue
        $plainScript = Join-Path $OutDir 'statusline-plain.sh'
        [IO.File]::WriteAllText($plainScript, "`"$program`" --statusline`n", $utf8)
        $plainOutput = ($statusInput | & $gitBash $plainScript.Replace('\', '/') 2>&1) -join "`n"
        $facts['statusline_plain_output'] = $plainOutput
        $facts['statusline_usage_written'] = Test-Path -LiteralPath $usageFile
        if ($plainOutput -notmatch '5h 23%') { Add-Failure "the status line under Git Bash printed: $plainOutput" }
        if (-not $facts['statusline_usage_written']) { Add-Failure 'the status line bridge did not store the usage numbers' }
        foreach ($case in @(@{ Name = 'wrapped'; Program = $program }, @{ Name = 'missing'; Program = "$($hookDir.Replace('\', '/'))/gone.exe" })) {
            $wrapScript = Join-Path $OutDir "statusline-$($case.Name).sh"
            $wrapText = "{ `"$($case.Program)`" --statusline --pass-through || cat; } | (`ncat`n)`n"
            [IO.File]::WriteAllText($wrapScript, $wrapText, $utf8)
            $wrapOutput = (($statusInput | & $gitBash $wrapScript.Replace('\', '/') 2>$null) -join "`n").Trim()
            $facts["statusline_$($case.Name)_passes_input"] = ($wrapOutput -eq $statusInput)
            if ($wrapOutput -ne $statusInput) { Add-Failure "the $($case.Name) status line did not hand the input on: $wrapOutput" }
        }
        Remove-Item -LiteralPath $usageFile -ErrorAction SilentlyContinue

        Remove-Item -LiteralPath $stateFile -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $hookDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    if ($null -eq $configBefore) {
        Remove-Item -LiteralPath $configFile -ErrorAction SilentlyContinue
    } else {
        [IO.File]::WriteAllText($configFile, $configBefore, $utf8)
    }
}

# ---------------------------------------------------------------------------------------------
# 7. Report
# ---------------------------------------------------------------------------------------------
if (Test-Path -LiteralPath $logDir) {
    Copy-Item -LiteralPath $logDir -Destination (Join-Path $OutDir 'pulso-logs') -Recurse -Force
}
$facts['phases_run'] = $phasesRun -join ', '
if (($phasesRun -join '|') -ne ($phasesExpected -join '|')) {
    Add-Failure "the phases that ran ($($phasesRun -join ', ')) are not those of the part '$Part' ($($phasesExpected -join ', '))"
}
$facts['gate_failures'] = $failures.Count
$facts | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $OutDir 'facts-ui-windows.json') -Encoding UTF8
$summary = ($facts.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join '; '
Write-Host "::notice title=$title facts::$(ConvertTo-CommandData $summary)"
foreach ($warning in $warnings) { Write-Host "::warning title=${title}::$(ConvertTo-CommandData $warning)" }
foreach ($failure in $failures) { Write-Host "::error title=$title gate::$(ConvertTo-CommandData $failure)" }
if ($env:GITHUB_STEP_SUMMARY) {
    $lines = @("## App - Windows UI ($Part)", '', '| Fact | Value |', '|---|---|')
    $lines += $facts.GetEnumerator() | ForEach-Object { "| $($_.Key) | $("$($_.Value)".Replace('|', '\|')) |" }
    [IO.File]::AppendAllLines($env:GITHUB_STEP_SUMMARY, [string[]]$lines)
}
if ($failures.Count) { exit 1 }
exit 0
