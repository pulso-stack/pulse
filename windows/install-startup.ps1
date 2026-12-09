<#
    install-startup.ps1 - Makes Pulso start by itself when you sign in to Windows.

    Creates a "Pulso.lnk" shortcut in your Startup folder (current user only; no administrator needed).
    The shortcut opens the Pulso tray icon (tray.ps1), which starts the dashboard.
    To undo: remove-startup.ps1
#>
param(
    [ValidateRange(1024, 65535)]
    [int]$Port = 8080
)
. (Join-Path $PSScriptRoot 'common.ps1')
$shortcut = Join-Path ([Environment]::GetFolderPath('Startup')) 'Pulso.lnk'
New-StartupShortcut $shortcut (Join-Path $PSScriptRoot 'tray.ps1') $Port

Write-Host "Shortcut created: $shortcut"
Write-Host 'Pulso will start hidden at your next sign-in. To start it now, run tray.ps1.'