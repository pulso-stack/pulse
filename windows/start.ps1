<#
    start.ps1 - Starts the Pulso dashboard and looks after the phone.

    What it does:
      1. Finds adb (Pulso folder, PATH, winget folder, C:\platform-tools).
      2. Starts server.ps1 in the background (and restarts it if it dies).
      3. Every 5 seconds checks "adb devices". When the phone shows up:
           - adb reverse tcp:PORT tcp:PORT    -> the phone's "localhost" now reaches the PC
             (undo: adb reverse --remove tcp:PORT; it also goes away when the cable is unplugged)
           - adb shell svc power stayon usb   -> the screen stays on while on USB
             (undo: adb shell svc power stayon false)
           - opens the page in the phone browser, once per connection.
         If the cable is unplugged and plugged back in, it does it all again.
      On Ctrl+C it undoes the reverse and the stay-on setting.

    Usage:
      powershell -ExecutionPolicy Bypass -File start.ps1
      powershell -ExecutionPolicy Bypass -File start.ps1 -Port 9090 -Serial YOUR_SERIAL
    To stop: Ctrl+C in this window, or run stop.ps1 (when it is hidden).
    Log file: pulso.log, in this folder.
#>
param(
    [ValidateRange(1024, 65535)]
    [int]$Port = 8080,

    # Phone serial (see "adb devices"). Empty = the first connected phone.
    [string]$Serial = '',

    # Package of the browser that opens the page. Empty = let Android choose
    # (it may show a chooser on the phone screen).
    [string]$Browser = 'com.android.chrome'
)

$ErrorActionPreference = 'Stop'
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$logFile = Join-Path $scriptDir 'pulso.log'
$url = "http://localhost:$Port"

# ---------------------------------------------------------------------------
# Simple log. The file starts over once it passes 1 MB.
# ---------------------------------------------------------------------------
if ((Test-Path $logFile) -and (Get-Item $logFile).Length -gt 1MB) { Remove-Item $logFile }
function Write-PulsoLog([string]$text) {
    $line = '{0:yyyy-MM-dd HH:mm:ss}  {1}' -f (Get-Date), $text
    Write-Host $line
    Add-Content -Path $logFile -Value $line -Encoding UTF8
}

# ---------------------------------------------------------------------------
# Only one start.ps1 at a time.
# ---------------------------------------------------------------------------
$mutex = New-Object System.Threading.Mutex($false, 'Local\pulso-start')
$hasMutex = $false
try { $hasMutex = $mutex.WaitOne(0) }
catch [System.Threading.AbandonedMutexException] { $hasMutex = $true }   # previous copy was killed
if (-not $hasMutex) {
    Write-PulsoLog 'Pulso is already running. Nothing to do.'
    exit 0
}

# Save this process id so stop.ps1 can find it (even when started with a relative path).
$pidFile = Join-Path $scriptDir 'pulso.pid'
Set-Content -Path $pidFile -Value $PID -Encoding ASCII

# Find adb.exe (function in common.ps1).
. (Join-Path $PSScriptRoot 'common.ps1')
$adb = Find-Adb
if ($adb) {
    Write-PulsoLog "adb: $adb"
} else {
    # Without adb the dashboard still works on the PC (http://localhost:PORT); only the phone is left out.
    Write-PulsoLog 'WARNING: adb.exe not found (looked in the Pulso folder, PATH, the winget folder and C:\platform-tools). The dashboard runs on the PC only.'
}

# Start the adb daemon before the loop, without redirecting its output. If the daemon were
# started inside Invoke-Adb it would inherit the redirected pipes and the read would never end.
if ($adb) { Start-Process -FilePath $adb -ArgumentList 'start-server' -WindowStyle Hidden -Wait }

# Runs adb with a timeout (an "offline" phone can hang adb).
# Returns @{ Code = <exit code>; Output = <text> }.
function Invoke-Adb([string[]]$arguments, [int]$timeoutSec = 15) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $adb
    # Each argument is quoted; inner quotes are removed (none of our arguments need them).
    $info.Arguments = ($arguments | ForEach-Object { '"' + ($_ -replace '"', '') + '"' }) -join ' '
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $p = [System.Diagnostics.Process]::Start($info)
    try {
        $out = $p.StandardOutput.ReadToEndAsync()
        $err = $p.StandardError.ReadToEndAsync()
        if (-not $p.WaitForExit($timeoutSec * 1000)) {
            try { $p.Kill() } catch { }
            return @{ Code = -1; Output = 'timed out' }
        }
        # Reading is bounded too, so the loop can never hang.
        if (-not [System.Threading.Tasks.Task]::WaitAll(@($out, $err), 2000)) {
            return @{ Code = -1; Output = 'timed out reading output' }
        }
        return @{ Code = $p.ExitCode; Output = ($out.Result + $err.Result).Trim() }
    } finally { $p.Dispose() }
}

# Lists serials in the "device" (ready) state. Also returns the ones that are
# "unauthorized" or "offline", just for the log. Ok = $false when adb itself failed.
function Get-Phones {
    $r = Invoke-Adb @('devices')
    $ready = @(); $waiting = @()
    foreach ($line in ($r.Output -split "`r?`n")) {
        # Serials with odd characters are ignored.
        if ($line -match '^([\w.:\-]+)\s+(device|unauthorized|offline)$') {
            if ($Matches[2] -eq 'device') { $ready += $Matches[1] } else { $waiting += "$($Matches[1]) ($($Matches[2]))" }
        }
    }
    return @{ Ok = ($r.Code -eq 0); Ready = $ready; Waiting = $waiting }
}

# ---------------------------------------------------------------------------
# Server
# ---------------------------------------------------------------------------
$script:server = $null
$script:serverStarted = [DateTime]::MinValue
$script:quickFailures = 0                   # how many times in a row the server died right after starting
$script:waitUntil = [DateTime]::MinValue    # pause before retrying when it keeps dying

function Test-Server {
    # Checks that whatever answers on the port really is Pulso (the JSON has a "ready" field).
    try {
        $r = Invoke-WebRequest "$url/api/stats" -UseBasicParsing -TimeoutSec 3
        return ($r.StatusCode -eq 200 -and $r.Content -match '"ready"')
    } catch { return $false }
}
function Start-ServerIfNeeded {
    if ($script:server -and -not $script:server.HasExited) { return }
    if ([DateTime]::Now -lt $script:waitUntil) { return }
    if (Test-Server) { return }   # a Pulso server is already running on this port
    if ($script:server) {
        $code = $script:server.ExitCode
        $script:server.Dispose(); $script:server = $null
        if (([DateTime]::Now - $script:serverStarted).TotalSeconds -lt 15) { $script:quickFailures++ } else { $script:quickFailures = 0 }
        if ($script:quickFailures -ge 3) {
            Write-PulsoLog "Server died $($script:quickFailures) times in a row (exit code $code). Port $Port may be in use by another program. Retrying in 60 s."
            $script:waitUntil = [DateTime]::Now.AddSeconds(60)
            $script:quickFailures = 0
            return
        }
        Write-PulsoLog "Server stopped (exit code $code). Restarting..."
    }
    $script:server = Start-Process -FilePath 'powershell.exe' -PassThru -WindowStyle Hidden -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass',
        '-File', ('"' + (Join-Path $scriptDir 'server.ps1') + '"'),
        '-Port', $Port)
    $null = $script:server.Handle   # cache the handle now so ExitCode/HasExited work later
    $script:serverStarted = [DateTime]::Now
    Write-PulsoLog "Server started (PID $($script:server.Id)) at $url"
}

# ---------------------------------------------------------------------------
# Main loop
# ---------------------------------------------------------------------------
$connected = $null      # serial of the phone already set up for this connection
$misses = 0             # consecutive polls without the phone (disconnected only after 3)
$lastNotice = ''        # avoids repeating the same log line every 5 s
$lastReverseNotice = ''
try {
    while ($true) {
        Start-ServerIfNeeded
        if (-not $adb) { Start-Sleep -Seconds 5; continue }   # no adb: just keep the server alive

        $phones = Get-Phones
        if (-not $phones.Ok) { Start-Sleep -Seconds 5; continue }   # transient adb failure: try again
        $target = $null
        if ($Serial) { if ($phones.Ready -contains $Serial) { $target = $Serial } }
        elseif ($phones.Ready.Count -gt 0) { $target = $phones.Ready[0] }

        if (-not $target) {
            $misses++
            if ($connected -and $misses -ge 3) { Write-PulsoLog "Phone $connected disconnected."; $connected = $null }
            $notice = if ($phones.Waiting.Count) { "Phone waiting: $($phones.Waiting -join ', '). See the README (unauthorized/offline)." } else { 'No phone connected.' }
            if ($notice -ne $lastNotice) { Write-PulsoLog $notice; $lastNotice = $notice }
        } else {
            $misses = 0; $lastNotice = ''
            # The reverse disappears when the cable is unplugged or adb restarts: always check.
            $rev = Invoke-Adb @('-s', $target, 'reverse', '--list')
            if ($rev.Output -notmatch "tcp:$Port\s+tcp:$Port") {
                $r = Invoke-Adb @('-s', $target, 'reverse', "tcp:$Port", "tcp:$Port")
                $msg = "adb reverse tcp:$Port -> $(if ($r.Code -eq 0) { 'ok' } else { 'failed: ' + $r.Output })"
                if ($msg -ne $lastReverseNotice) { Write-PulsoLog $msg; $lastReverseNotice = $msg }
            }
            if ($connected -ne $target) {
                Write-PulsoLog "Phone $target connected."
                $r = Invoke-Adb @('-s', $target, 'shell', 'svc', 'power', 'stayon', 'usb')
                Write-PulsoLog "Keep screen on while on USB -> $(if ($r.Code -eq 0) { 'ok' } else { 'failed: ' + $r.Output })"
                $open = @('-s', $target, 'shell', 'am', 'start', '-a', 'android.intent.action.VIEW', '-d', $url)
                if ($Browser) { $open += @('-p', $Browser) }
                $r = Invoke-Adb $open
                if ($r.Code -eq 0 -and $r.Output -notmatch 'Error') { Write-PulsoLog "Page opened on the phone ($url)." }
                else { Write-PulsoLog "Could not open the page: $($r.Output)  (is the browser '$Browser' enabled? see the README)" }
                $connected = $target
            }
        }
        Start-Sleep -Seconds 5
    }
} finally {
    # Reached on Ctrl+C. (If the process is killed, stop.ps1 does this cleanup.)
    if ($script:server -and -not $script:server.HasExited) {
        Write-PulsoLog 'Stopping the server...'
        Stop-Process -Id $script:server.Id -ErrorAction SilentlyContinue
    }
    # Undo what was done on the phone: remove the reverse and let the screen sleep again.
    if ($connected) {
        $null = Invoke-Adb @('-s', $connected, 'reverse', '--remove', "tcp:$Port") 5
        $null = Invoke-Adb @('-s', $connected, 'shell', 'svc', 'power', 'stayon', 'false') 5
        Write-PulsoLog "Phone $connected restored (reverse removed, screen sleeps normally again)."
    }
    Remove-Item $pidFile -ErrorAction SilentlyContinue
    $mutex.ReleaseMutex()
    Write-PulsoLog 'Pulso stopped.'
}
