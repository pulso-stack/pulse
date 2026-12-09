<#
    tray.ps1 - Pulso icon in the Windows notification area (next to the clock).

    This is what the "Pulso" Start Menu shortcut opens. For people who never use a terminal:
      - starts the dashboard (start.ps1) hidden;
      - menu: Open dashboard on this PC, Open on phone, Start with Windows, View log, Quit;
      - "Quit" stops everything and undoes what was done on the phone (via stop.ps1).

    Uses only Windows Forms, which ships with Windows (nothing compiled).
    Manual use: powershell -NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File tray.ps1
#>
param(
    [ValidateRange(1024, 65535)]
    [int]$Port = 8080,

    # Used by the installer: only create the startup shortcut and exit.
    [switch]$EnableStartupOnly
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
. (Join-Path $PSScriptRoot 'common.ps1')

$scriptDir = $PSScriptRoot
$url = "http://localhost:$Port"
$logFile = Join-Path $scriptDir 'pulso.log'
$startupShortcut = Join-Path ([Environment]::GetFolderPath('Startup')) 'Pulso.lnk'
$trayScript = Join-Path $scriptDir 'tray.ps1'
$powershell = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'

if ($EnableStartupOnly) {
    New-StartupShortcut $startupShortcut $trayScript $Port
    exit 0
}

# Only one icon at a time.
$mutex = New-Object System.Threading.Mutex($false, 'Local\pulso-tray')
$hasMutex = $false
try { $hasMutex = $mutex.WaitOne(0) } catch [System.Threading.AbandonedMutexException] { $hasMutex = $true }
if (-not $hasMutex) {
    # Already open: just open the dashboard in the browser and exit.
    Start-Process $url
    exit 0
}

# ---------------------------------------------------------------------------
# Start the dashboard (start.ps1) hidden.
# ---------------------------------------------------------------------------
Start-Process -FilePath $powershell -WindowStyle Hidden -ArgumentList @(
    '-NoProfile', '-ExecutionPolicy', 'Bypass',
    '-File', ('"' + (Join-Path $scriptDir 'start.ps1') + '"'),
    '-Port', $Port) | Out-Null

# ---------------------------------------------------------------------------
# Fallback icon drawn in code (dark circle with a green heartbeat line),
# used when assets\pulso.ico is not there.
# ---------------------------------------------------------------------------
function New-PulsoIcon {
    $bmp = New-Object System.Drawing.Bitmap 32, 32
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.Clear([System.Drawing.Color]::Transparent)
    $background = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(20, 25, 37))
    $g.FillEllipse($background, 0, 0, 31, 31)
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(129, 199, 132)), 3
    $pen.LineJoin = 'Round'
    $points = [System.Drawing.Point[]]@(
        (New-Object System.Drawing.Point 4, 17), (New-Object System.Drawing.Point 11, 17),
        (New-Object System.Drawing.Point 14, 8), (New-Object System.Drawing.Point 18, 25),
        (New-Object System.Drawing.Point 21, 17), (New-Object System.Drawing.Point 28, 17))
    $g.DrawLines($pen, $points)
    $g.Dispose(); $pen.Dispose(); $background.Dispose()
    return [System.Drawing.Icon]::FromHandle($bmp.GetHicon())
}

# ---------------------------------------------------------------------------
# Menu actions
# ---------------------------------------------------------------------------
function Open-OnPhone {
    $ErrorActionPreference = 'Continue'   # adb messages on stderr are not errors
    $adb = Find-Adb
    if (-not $adb) {
        [System.Windows.Forms.MessageBox]::Show('adb was not found. Reinstall Pulso with the "Download the Android tools" option checked.', 'Pulso') | Out-Null
        return
    }
    $serial = & $adb devices 2>$null | Where-Object { $_ -match '^([\w.:\-]+)\s+device$' } | ForEach-Object { ($_ -split '\s+')[0] } | Select-Object -First 1
    if (-not $serial) {
        [System.Windows.Forms.MessageBox]::Show("No phone connected.`n`nPlug the phone in over USB and tap 'Allow USB debugging' on its screen.", 'Pulso') | Out-Null
        return
    }
    & $adb -s $serial shell am start -a android.intent.action.VIEW -d $url -p com.android.chrome 2>&1 | Out-Null
}

function Set-StartWithWindows([bool]$enable) {
    if ($enable) { New-StartupShortcut $startupShortcut $trayScript $Port }
    elseif (Test-Path $startupShortcut) { Remove-Item $startupShortcut }
}

# Short status text (shown when hovering the icon; 63 characters max).
function Get-Status {
    if (-not (Test-Path (Join-Path $scriptDir 'pulso.pid'))) { return 'Pulso: stopped (open it from the Start Menu)' }
    $serverOk = $false
    try { $serverOk = (Invoke-WebRequest "$url/api/stats" -UseBasicParsing -TimeoutSec 1).Content -match '"ready":true' } catch { }
    $phone = 'phone not connected'
    if (Test-Path $logFile) {
        $last = Get-Content $logFile -Tail 50 -Encoding UTF8 | Where-Object { $_ -match 'Phone \S+ (connected|disconnected)|No phone connected|Phone waiting' } | Select-Object -Last 1
        if ($last -match 'Phone \S+ connected') { $phone = 'phone connected' }
        elseif ($last -match 'Phone waiting') { $phone = 'authorize the phone' }
    }
    $text = 'Pulso: ' + $(if ($serverOk) { 'running' } else { 'starting...' }) + ', ' + $phone
    if ($text.Length -gt 63) { $text = $text.Substring(0, 63) }
    return $text
}

# ---------------------------------------------------------------------------
# Icon and menu
# ---------------------------------------------------------------------------
$icon = New-Object System.Windows.Forms.NotifyIcon
$iconFile = Join-Path (Split-Path -Parent $scriptDir) 'assets\pulso.ico'
$icon.Icon = if (Test-Path $iconFile) { New-Object System.Drawing.Icon $iconFile, 32, 32 } else { New-PulsoIcon }
$icon.Text = 'Pulso: starting...'
$icon.Visible = $true

$menu = New-Object System.Windows.Forms.ContextMenuStrip
$itemOpen = $menu.Items.Add('Open dashboard on this PC')
$itemOpen.Font = New-Object System.Drawing.Font($itemOpen.Font, [System.Drawing.FontStyle]::Bold)
$itemOpen.Add_Click({ Start-Process $url })
$itemPhone = $menu.Items.Add('Open on phone')
$itemPhone.Add_Click({ Open-OnPhone })
[void]$menu.Items.Add((New-Object System.Windows.Forms.ToolStripSeparator))
$itemStartup = New-Object System.Windows.Forms.ToolStripMenuItem 'Start with Windows'
$itemStartup.CheckOnClick = $true
$itemStartup.Checked = Test-Path $startupShortcut
$itemStartup.Add_Click({ Set-StartWithWindows $itemStartup.Checked })
[void]$menu.Items.Add($itemStartup)
$itemLog = $menu.Items.Add('View log')
$itemLog.Add_Click({ if (Test-Path $logFile) { Start-Process notepad.exe -ArgumentList "`"$logFile`"" } })
[void]$menu.Items.Add((New-Object System.Windows.Forms.ToolStripSeparator))
$itemQuit = $menu.Items.Add('Quit')
$itemQuit.Add_Click({
    $icon.Text = 'Pulso: stopping...'
    # stop.ps1 stops start.ps1 and the server and undoes what was done on the phone.
    Start-Process -FilePath $powershell -WindowStyle Hidden -Wait -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass',
        '-File', ('"' + (Join-Path $scriptDir 'stop.ps1') + '"'), '-Port', $Port)
    $icon.Visible = $false
    $icon.Dispose()
    [System.Windows.Forms.Application]::Exit()
})
$icon.ContextMenuStrip = $menu
$icon.Add_MouseDoubleClick({ Start-Process $url })

# Refresh the icon text every 5 s.
$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 5000
$timer.Add_Tick({ try { $icon.Text = Get-Status } catch { } })
$timer.Start()

if (Find-Adb) {
    $icon.ShowBalloonTip(5000, 'Pulso is running',
        'Plug your phone in over USB. Right-click this icon for options.',
        [System.Windows.Forms.ToolTipIcon]::Info)
} else {
    $icon.ShowBalloonTip(15000, 'Pulso: adb is missing',
        'The dashboard works on this PC, but the phone cannot be reached without the Android tools. Reinstall Pulso with "Download the Android tools" checked.',
        [System.Windows.Forms.ToolTipIcon]::Warning)
}

try {
    [System.Windows.Forms.Application]::Run()
} finally {
    $timer.Stop()
    if ($icon.Visible) { $icon.Visible = $false; $icon.Dispose() }
    $mutex.ReleaseMutex()
}
