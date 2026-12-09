<#
    common.ps1 - Functions shared by start.ps1, stop.ps1 and tray.ps1.
    Load with:  . (Join-Path $PSScriptRoot 'common.ps1')
#>

# Finds adb.exe. Order:
#   1. the platform-tools the Pulso installer downloaded ("platform-tools" next to "windows");
#   2. PATH;
#   3. the winget folder;
#   4. C:\platform-tools (last: any account on the PC can write to that folder).
function Find-Adb {
    $bundled = Join-Path (Split-Path -Parent $PSScriptRoot) 'platform-tools\adb.exe'
    if (Test-Path $bundled) { return $bundled }
    $cmd = Get-Command adb.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $winget = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet'
    foreach ($candidate in @(
            (Join-Path $winget 'Links\adb.exe'),
            (Get-ChildItem (Join-Path $winget 'Packages') -Filter 'Google.PlatformTools*' -Directory -ErrorAction SilentlyContinue |
                ForEach-Object { Join-Path $_.FullName 'platform-tools\adb.exe' }),
            'C:\platform-tools\adb.exe')) {
        if ($candidate -and (Test-Path $candidate)) { return $candidate }
    }
    return $null
}

# Creates the "Pulso" shortcut in the user's Startup folder (opens the tray icon at sign-in).
function New-StartupShortcut([string]$shortcutPath, [string]$trayScript, [int]$port) {
    $shell = New-Object -ComObject WScript.Shell
    $lnk = $shell.CreateShortcut($shortcutPath)
    $lnk.TargetPath = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $lnk.Arguments = "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$trayScript`" -Port $port"
    $lnk.WorkingDirectory = Split-Path -Parent $trayScript
    $lnk.WindowStyle = 7          # 7 = minimized (avoids a window flashing in front)
    $lnk.Description = 'Pulso - PC dashboard on your phone'
    $lnk.Save()
}
