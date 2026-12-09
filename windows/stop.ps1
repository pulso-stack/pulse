<#
    stop.ps1 - Stops Pulso (the start.ps1 and server.ps1 from this folder).

    Useful when it was started hidden (from the Startup folder), with no window for Ctrl+C.
    It also undoes what was done on the phone, if it is connected:
      - adb reverse --remove tcp:PORT    (the phone's localhost no longer points at the PC)
      - adb shell svc power stayon false (the screen sleeps normally again)
    Use -KeepPhone to leave the phone alone.
    Use -All (used by the installer) to also close the tray icon and stop the adb daemon that
    Pulso downloaded (otherwise Windows cannot delete or update those files).

    Usage: powershell -ExecutionPolicy Bypass -File stop.ps1
#>
param(
    [ValidateRange(1024, 65535)]
    [int]$Port = 8080,
    [switch]$KeepPhone,
    [switch]$All
)

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path

# PowerShell processes (the command line is only visible for the user's own processes;
# no administrator rights needed).
$processes = @(Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" | Where-Object { $_.CommandLine -and $_.ProcessId -ne $PID })
$stopped = 0

# 0) With -All, close the tray icon (otherwise it would stay open with no dashboard).
if ($All) {
    $trayMatch = '-File "' + (Join-Path $scriptDir 'tray.ps1') + '"'
    foreach ($p in ($processes | Where-Object { $_.CommandLine.IndexOf($trayMatch, [StringComparison]::OrdinalIgnoreCase) -ge 0 })) {
        Stop-Process -Id $p.ProcessId -ErrorAction SilentlyContinue
        Write-Host "Closed: tray icon (PID $($p.ProcessId))"
    }
}

# 1) start.ps1 first (otherwise it restarts the server). Its PID is in pulso.pid;
#    only stop it if that PID really is a PowerShell running a start.ps1.
$pidFile = Join-Path $scriptDir 'pulso.pid'
if (Test-Path $pidFile) {
    $startPid = 0
    if ([int]::TryParse((Get-Content $pidFile -TotalCount 1), [ref]$startPid)) {
        $p = $processes | Where-Object { $_.ProcessId -eq $startPid -and $_.CommandLine -match 'start\.ps1' }
        if ($p) {
            Stop-Process -Id $startPid -ErrorAction SilentlyContinue
            Write-Host "Stopped: start.ps1 (PID $startPid)"
            $stopped++
        }
    }
    Remove-Item $pidFile -ErrorAction SilentlyContinue
}

# 2) Servers: start.ps1 always launches server.ps1 with its full path after -File.
$serverMatch = '-File "' + (Join-Path $scriptDir 'server.ps1') + '"'
foreach ($p in ($processes | Where-Object { $_.CommandLine.IndexOf($serverMatch, [StringComparison]::OrdinalIgnoreCase) -ge 0 })) {
    Stop-Process -Id $p.ProcessId -ErrorAction SilentlyContinue
    Write-Host "Stopped: server.ps1 (PID $($p.ProcessId))"
    $stopped++
}
if ($stopped -eq 0) { Write-Host 'Pulso was not running.' }

if (-not $KeepPhone) {
    . (Join-Path $PSScriptRoot 'common.ps1')
    $adb = Find-Adb
    # Only touch the phone if the adb daemon is already running. If it is not, the phone was not
    # set up in this session, and calling adb here would spawn the daemon and could hang this script.
    if ($adb -and (Get-Process adb -ErrorAction SilentlyContinue)) {
        $ready = @(& $adb devices 2>$null | Where-Object { $_ -match '^([\w.:\-]+)\s+device$' } | ForEach-Object { ($_ -split '\s+')[0] })
        foreach ($s in $ready) {
            & $adb -s $s reverse --remove "tcp:$Port" 2>$null | Out-Null
            & $adb -s $s shell svc power stayon false 2>$null | Out-Null
            Write-Host "Phone $s restored (reverse removed, screen sleeps normally again)."
        }
    }
}

# 3) With -All, stop the adb daemon running from the Pulso folder (only that one; an adb from
#    another program, such as Android Studio, is left alone).
if ($All) {
    $adbDir = Join-Path (Split-Path -Parent $scriptDir) 'platform-tools'
    foreach ($p in @(Get-Process adb -ErrorAction SilentlyContinue)) {
        if ($p.Path -and $p.Path.StartsWith($adbDir, [StringComparison]::OrdinalIgnoreCase)) {
            Stop-Process -Id $p.Id -ErrorAction SilentlyContinue
            Write-Host "Stopped: Pulso's adb (PID $($p.Id))"
        }
    }
}
