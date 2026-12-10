# Measures which remote hosts Pulso contacts during a full run (issue #8). Run by hand, as
# administrator, on a clean Windows (Windows Sandbox or a fresh VM). Nothing here runs in CI.
#
#   powershell -ExecutionPolicy Bypass -File tools\measure-network.ps1 [-OutDir <folder>]
#
# While it runs:
#   - pktmon (built into Windows) captures every packet to capture.etl / capture.pcapng;
#   - every 500 ms the script lists the TCP connections and UDP endpoints owned by Pulso and
#     by every process it started (adb, WebView2), with remote address and port.
# Do the run in the window it opens a prompt for (download Setup, install, connect the phone,
# show, Preview on this PC, quit, uninstall), then press Enter. summary.md lists each remote
# address once, with the process, the port and the name the DNS cache knows for it.
#
# The capture files hold the full traffic of the machine during the run. Share summary.md, not
# the capture files, unless you have checked them.

[CmdletBinding()]
param(
    [string]$OutDir = (Join-Path ([Environment]::GetFolderPath('Desktop')) 'pulso-network')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$identity = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'pktmon needs an administrator PowerShell. Start PowerShell with "Run as administrator".'
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$etl = Join-Path $OutDir 'capture.etl'
$pcap = Join-Path $OutDir 'capture.pcapng'
$summary = Join-Path $OutDir 'summary.md'

# Pulso and every process below it (adb, msedgewebview2, the stage-2 uninstall copy).
function Get-PulsoTree {
    $all = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name)
    $ids = [Collections.Generic.HashSet[int]]::new()
    foreach ($process in $all) {
        if ($process.Name -like 'pulso*' -or $process.Name -like 'Pulso*') { $null = $ids.Add([int]$process.ProcessId) }
    }
    do {
        $added = $false
        foreach ($process in $all) {
            if ($ids.Contains([int]$process.ParentProcessId) -and $ids.Add([int]$process.ProcessId)) { $added = $true }
        }
    } while ($added)
    $names = @{}
    foreach ($process in $all) {
        if ($ids.Contains([int]$process.ProcessId)) { $names[[int]$process.ProcessId] = $process.Name }
    }
    $names
}

function Test-LocalAddress([string]$Address) {
    $Address -in @('0.0.0.0', '::', '127.0.0.1', '::1', '*') -or $Address -like '127.*' -or $Address -like 'fe80:*'
}

# Runs pktmon and returns its exit code. Windows PowerShell 5.1 turns any stderr line of a
# native command into an error record, which stops the script under
# ErrorActionPreference = 'Stop' even with 2>$null (pktmon writes "not running" to stderr).
# So stderr is merged into the output as plain text here, and only the exit code counts.
function Invoke-Pktmon {
    param([Parameter(Mandatory)][string[]]$Arguments, [switch]$Quiet)
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        # An empty stderr line comes back as the bare exception type name: dropped.
        $output = @(& pktmon @Arguments 2>&1 | ForEach-Object { "$_" } |
                Where-Object { $_ -ne 'System.Management.Automation.RemoteException' })
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    if (-not $Quiet) { $output | Out-Host }
    $code
}

# A capture left over from an earlier run would make "start" fail; "not running" is fine.
$null = Invoke-Pktmon -Arguments @('stop') -Quiet
$null = Invoke-Pktmon -Arguments @('filter', 'remove') -Quiet
$code = Invoke-Pktmon -Arguments @('start', '--capture', '--file-name', $etl)
if ($code -ne 0) { throw "pktmon start failed ($code)" }

$seen = @{}
$started = Get-Date
Write-Host ''
Write-Host 'Capturing. Now do the full run: download, install, connect the phone, show, Preview on'
Write-Host 'this PC, quit, uninstall. Then come back here and press Enter.'
$stop = $false
try {
    while (-not $stop) {
        $tree = Get-PulsoTree
        if ($tree.Count -gt 0) {
            $rows = @()
            $rows += @(Get-NetTCPConnection -ErrorAction SilentlyContinue | Where-Object { $tree.ContainsKey([int]$_.OwningProcess) } |
                    ForEach-Object { [pscustomobject]@{ Proto = 'TCP'; Pid = [int]$_.OwningProcess; Remote = $_.RemoteAddress; Port = $_.RemotePort } })
            $rows += @(Get-NetUDPEndpoint -ErrorAction SilentlyContinue | Where-Object { $tree.ContainsKey([int]$_.OwningProcess) } |
                    ForEach-Object { [pscustomobject]@{ Proto = 'UDP'; Pid = [int]$_.OwningProcess; Remote = $_.LocalAddress; Port = $_.LocalPort } })
            foreach ($row in $rows) {
                if ($row.Proto -eq 'TCP' -and (Test-LocalAddress $row.Remote)) { continue }
                $key = "$($row.Proto)|$($tree[$row.Pid])|$($row.Remote)|$($row.Port)"
                if (-not $seen.ContainsKey($key)) {
                    $seen[$key] = Get-Date
                    Write-Host "  new: $($row.Proto) $($tree[$row.Pid]) -> $($row.Remote):$($row.Port)"
                }
            }
        }
        if ([Console]::KeyAvailable -and [Console]::ReadKey($true).Key -eq 'Enter') { $stop = $true }
        Start-Sleep -Milliseconds 500
    }
} finally {
    $null = Invoke-Pktmon -Arguments @('stop')
}
$code = Invoke-Pktmon -Arguments @('etl2pcap', $etl, '--out', $pcap)
if ($code -ne 0) { Write-Warning "pktmon etl2pcap failed ($code); the capture is still in $etl" }

$dns = @{}
foreach ($entry in @(Get-DnsClientCache -ErrorAction SilentlyContinue)) {
    if ($entry.Data -and -not $dns.ContainsKey("$($entry.Data)")) { $dns["$($entry.Data)"] = $entry.Entry }
}

$os = Get-CimInstance Win32_OperatingSystem
$installed = Join-Path $env:LOCALAPPDATA 'Programs\Pulso\pulso.exe'
$lines = [Collections.Generic.List[string]]::new()
$lines.Add('# Pulso network measurement')
$lines.Add('')
$lines.Add("- Date: $($started.ToString('yyyy-MM-dd HH:mm')) to $((Get-Date).ToString('HH:mm'))")
$lines.Add("- Windows: $($os.Caption) $($os.Version)")
$lines.Add("- adb on PATH before the run: $([bool](Get-Command adb -ErrorAction SilentlyContinue))")
$lines.Add('- Pulso version: (write the version of the Setup file you used)')
$lines.Add('')
$lines.Add('| Protocol | Process | Remote address or local UDP endpoint | Port | Name in the DNS cache | First seen |')
$lines.Add('|---|---|---|---|---|---|')
foreach ($key in ($seen.Keys | Sort-Object)) {
    $proto, $process, $remote, $port = $key -split '\|'
    $name = if ($dns.ContainsKey($remote)) { $dns[$remote] } else { '' }
    $lines.Add("| $proto | $process | $remote | $port | $name | $($seen[$key].ToString('HH:mm:ss')) |")
}
if ($seen.Count -eq 0) { $lines.Add('| - | - | no connection seen | - | - | - |') }
$lines.Add('')
$lines.Add("Full capture (not for sharing without a look): $pcap")
if (Test-Path -LiteralPath $installed) { $lines.Add("Note: Pulso is still installed at $installed (uninstall was not part of this run).") }
Set-Content -LiteralPath $summary -Value $lines -Encoding UTF8
Write-Host ''
Write-Host "Summary: $summary"
