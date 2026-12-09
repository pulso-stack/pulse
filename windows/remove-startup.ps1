<#
    remove-startup.ps1 - Undoes install-startup.ps1 (deletes the shortcut from the Startup folder).
    It does not stop Pulso if it is running now; use stop.ps1 for that.
#>
$shortcut = Join-Path ([Environment]::GetFolderPath('Startup')) 'Pulso.lnk'
if (Test-Path $shortcut) {
    Remove-Item $shortcut
    Write-Host "Shortcut removed: $shortcut"
} else {
    Write-Host 'There was no Pulso shortcut in the Startup folder.'
}