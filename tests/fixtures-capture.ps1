<#
.SYNOPSIS
    Captures redacted, read-only test fixtures from a real Windows PC (plan task S3).

.DESCRIPTION
    Dumps what the Rust metrics crate has to parse on Windows and cannot get from a CI runner:
    GPU performance-counter instances, nvidia-smi output, network adapter rows and counters,
    logical disks, the Authenticode signers of nvidia-smi.exe / adb.exe and `adb devices -l`.

    READ-ONLY: the script only queries (CIM, .NET, nvidia-smi queries, `adb version`,
    `adb devices -l`) and writes fixture files into -OutDir. It changes no setting on the PC and
    sends nothing to the phone.

    `adb devices` needs the adb server. Starting that server is a change (it listens on
    tcp 5037, can create the adb key pair in a fresh user profile and can make an unauthorized
    phone show the "Allow USB debugging?" dialog), so by default the script runs `adb devices -l`
    only when an adb process already exists and otherwise writes a placeholder line. Pass
    -StartAdbServer to allow the start; the script then stops the server again afterwards.

    Windows itself may contact the network while it verifies an Authenticode signature or builds
    a certificate chain (missing intermediate certificates are fetched through AIA). The script
    asks for no revocation check, but it cannot switch that download off in Windows PowerShell 5.1.

    No Get-Counter (its paths are localised, e.g. on pt-BR Windows): CIM classes only.
    No Add-Type and no compiled code (Smart App Control), so GetIfTable2 itself is not called:
    the closest views available to a script are captured instead (see the fixtures README).

    REDACTION happens before anything is written: computer name, user name, user profile path,
    phone serials, GPU serial/UUID, MAC addresses, GUIDs, volume serials, PnP instance ids, UNC
    paths and process names/pids are replaced with stable placeholders. IP addresses are never
    captured. After writing, every file in -OutDir is scanned again and the script fails if any
    of the real values is still present. Values are also matched in their JSON-escaped form. The
    script refuses to run when the computer, user or domain name is shorter than 3 characters,
    because such a value cannot be replaced safely.

.PARAMETER OutDir
    Folder for the fixture files. Default: crates/pulso-metrics/tests/fixtures/windows.

.PARAMETER Samples
    Number of samples for the time-based captures (GPU counters, nvidia-smi CSV, net counters).

.PARAMETER IntervalSeconds
    Pause between two samples. The real spacing is longer (the queries take time): use the
    recorded elapsedMs / Timestamp_Sys100NS values, not this number.

.PARAMETER StartAdbServer
    Allow `adb devices -l` to start the adb server when no adb process exists. The server is
    stopped again afterwards (`adb kill-server`). If another program starts its own adb server in
    the short time between the check and the stop, that server is stopped too.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\tests\fixtures-capture.ps1
#>
[CmdletBinding()]
param(
    [string]$OutDir,
    [ValidateRange(2, 30)][int]$Samples = 3,
    [ValidateRange(1, 10)][int]$IntervalSeconds = 1,
    [switch]$StartAdbServer
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

if (-not $OutDir) {
    $OutDir = Join-Path (Split-Path -Parent $PSScriptRoot) 'crates\pulso-metrics\tests\fixtures\windows'
}
if (-not (Test-Path -LiteralPath $OutDir)) {
    New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
}
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path

$inv = [Globalization.CultureInfo]::InvariantCulture
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

# ---------------------------------------------------------------------------------------------
# Redaction state
# ---------------------------------------------------------------------------------------------

# Literal secrets: real value -> placeholder. Applied case-insensitively to every output text.
$script:secrets = New-Object 'System.Collections.Generic.List[object]'
# Values that must not appear in the output but are never replaced blindly (only checked).
$script:checkOnly = New-Object 'System.Collections.Generic.List[string]'
$script:guidMap = @{}
$script:macMap = @{}
$script:pnpMap = @{}
$script:volMap = @{}
$script:phoneMap = @{}

# The text of a value as it appears inside a JSON string written by ConvertTo-Json
# (Windows PowerShell 5.1 escapes \ " ' & < > and control characters).
function Get-JsonEscaped {
    param([string]$Value)
    $json = ConvertTo-Json -InputObject $Value -Compress
    return $json.Substring(1, $json.Length - 2)
}

# -Identity: a name of this PC or user. It must be replaceable, so a value that is too short to
# replace safely stops the script instead of being skipped silently.
function Add-Secret {
    param([string]$Value, [string]$Placeholder, [switch]$Identity)
    if ([string]::IsNullOrWhiteSpace($Value)) { return }
    if ($Value.Length -lt 3) {
        if ($Identity) {
            throw ('A computer, user or domain name of this PC has only {0} character(s). It cannot be redacted safely (it would match unrelated text), so no fixture is written. Capture on another PC or account.' -f $Value.Length)
        }
        return
    }
    if ($Identity -and $Value.Length -lt 5) {
        Write-Warning ('A computer, user or domain name of this PC has only {0} characters: its replacement can hit unrelated text. Review the fixture diff for misplaced REDACTED-* placeholders.' -f $Value.Length)
    }
    # The JSON files are redacted after serialisation: register the escaped spelling as well.
    foreach ($form in @($Value, (Get-JsonEscaped $Value)) | Select-Object -Unique) {
        $known = $false
        foreach ($s in $script:secrets) { if ($s.Value -ieq $form) { $known = $true; break } }
        if (-not $known) { $script:secrets.Add([pscustomobject]@{ Value = $form; Placeholder = $Placeholder }) }
    }
}

function Add-CheckOnly {
    param([string]$Value)
    if ([string]::IsNullOrWhiteSpace($Value) -or $Value.Length -lt 3) { return }
    foreach ($form in @($Value, (Get-JsonEscaped $Value)) | Select-Object -Unique) {
        if (-not $script:checkOnly.Contains($form)) { $script:checkOnly.Add($form) }
    }
}

function Get-MacIndex {
    param([string]$Mac)
    $key = ($Mac -replace '[^0-9A-Fa-f]', '').ToUpperInvariant()
    if (-not $script:macMap.ContainsKey($key)) { $script:macMap[$key] = $script:macMap.Count + 1 }
    return [int]$script:macMap[$key]
}

# Registers one real MAC address (any notation) so that all three notations get replaced.
function Add-Mac {
    param([string]$Mac)
    if ([string]::IsNullOrWhiteSpace($Mac)) { return }
    $hex = ($Mac -replace '[^0-9A-Fa-f]', '').ToUpperInvariant()
    if ($hex.Length -ne 12 -or $hex -eq '000000000000') { return }
    $n = Get-MacIndex $hex
    $pairs = @(for ($i = 0; $i -lt 12; $i += 2) { $hex.Substring($i, 2) })
    $fake = @('02', '00', '00', '00', '00', $n.ToString('X2', $inv))
    Add-Secret ($pairs -join '-') ($fake -join '-')
    Add-Secret ($pairs -join ':') ($fake -join ':')
    Add-Secret $hex ($fake -join '')
}

function Get-PnpPlaceholder {
    param([string]$PnpId)
    if ([string]::IsNullOrEmpty($PnpId)) { return $PnpId }
    $cut = $PnpId.LastIndexOf('\')
    if ($cut -lt 0) { return $PnpId }
    $instance = $PnpId.Substring($cut + 1)
    if (-not $script:pnpMap.ContainsKey($instance)) {
        $script:pnpMap[$instance] = 'REDACTED-INSTANCE-{0}' -f ($script:pnpMap.Count + 1)
        # Short instance ids ("0000") are not identifying and would match unrelated text.
        if ($instance.Length -ge 8) { Add-CheckOnly $instance }
    }
    return $PnpId.Substring(0, $cut + 1) + $script:pnpMap[$instance]
}

function Get-VolumePlaceholder {
    param($Serial)
    if ($null -eq $Serial -or "$Serial" -eq '') { return $null }
    $text = "$Serial"
    # Win32_Volume gives the serial as a decimal number, Win32_LogicalDisk as 8 hex digits:
    # normalise to hex so both views of one volume share one placeholder.
    $hex = $text.ToUpperInvariant()
    $number = [uint64]0
    if ($Serial -isnot [string] -and [uint64]::TryParse($text, [ref]$number)) {
        $hex = $number.ToString('X8', $inv)
        Add-CheckOnly $text
    }
    if (-not $script:volMap.ContainsKey($hex)) {
        $script:volMap[$hex] = 'VOLSERIAL-{0}' -f ($script:volMap.Count + 1)
        Add-Secret $hex $script:volMap[$hex]
    }
    return $script:volMap[$hex]
}

$guidPattern = '[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}'
$guidPlaceholderPrefix = '00000000-0000-0000-0000-'
$macPattern = '(?<![0-9A-Fa-f])[0-9A-Fa-f]{2}([:-])[0-9A-Fa-f]{2}(?:\1[0-9A-Fa-f]{2}){4}(?![0-9A-Fa-f])'
$ipv4Pattern = '(?<![\d.])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?![\d.])'

# Applies every redaction rule to one output text. Call exactly once per text.
function Protect-Text {
    param([string]$Text)
    if ([string]::IsNullOrEmpty($Text)) { return $Text }

    # Longest secrets first, so a short value never breaks a longer one that contains it.
    foreach ($s in ($script:secrets | Sort-Object { $_.Value.Length } -Descending)) {
        $Text = [regex]::Replace($Text, [regex]::Escape($s.Value), $s.Placeholder.Replace('$', '$$'), 'IgnoreCase')
    }

    $Text = [regex]::Replace($Text, $guidPattern, {
            param($m)
            $key = $m.Value.ToUpperInvariant()
            if ($key.StartsWith($guidPlaceholderPrefix)) { return $m.Value }
            if (-not $script:guidMap.ContainsKey($key)) { $script:guidMap[$key] = $script:guidMap.Count + 1 }
            return $guidPlaceholderPrefix + ([int]$script:guidMap[$key]).ToString('D12', $inv)
        })

    # Any MAC-looking value that was not registered from an adapter.
    $Text = [regex]::Replace($Text, $macPattern, {
            param($m)
            if ($m.Value -match '^02[:-]00[:-]00[:-]00[:-]00[:-]') { return $m.Value }
            $sep = $m.Groups[1].Value
            $n = Get-MacIndex $m.Value
            return (@('02', '00', '00', '00', '00', $n.ToString('X2', $inv)) -join $sep)
        })
    return $Text
}

# nvidia-smi -q -x: identifying elements are blanked before the generic rules run.
function Protect-NvidiaXml {
    param([string]$Xml)
    # Every element whose name says it identifies this unit (serial, uuid, guid, pdi, host_id).
    $Xml = [regex]::Replace($Xml, '<(\w*(?:serial|uuid|guid)\w*|pdi|host_id)>([^<]*)</\1>', {
            param($m)
            $value = $m.Groups[2].Value.Trim()
            if (-not $value -or $value -match '^\[?N/A\]?$') { return $m.Value }
            Add-CheckOnly $value
            $tag = $m.Groups[1].Value
            return ('<{0}>REDACTED-GPU-{1}</{0}>' -f $tag, $tag.ToUpperInvariant())
        }, 'IgnoreCase')
    # The process list says what the user was running: keep the structure, drop the identity.
    $Xml = [regex]::Replace($Xml, '<pid>[^<]*</pid>', '<pid>0</pid>')
    $Xml = [regex]::Replace($Xml, '<process_name>[^<]*</process_name>', '<process_name>REDACTED-PROCESS</process_name>')
    return $Xml
}

# ---------------------------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------------------------

function Get-Prop {
    param($Object, [string]$Name)
    if ($null -eq $Object) { return $null }
    $p = $Object.PSObject.Properties[$Name]
    if ($null -eq $p) { return $null }
    $v = $p.Value
    if ($v -is [datetime]) { return $v.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ', $inv) }
    if ($v -is [enum]) { return [string]$v }
    # Keep arrays as arrays: a plain `return $v` unrolls a one-element array into a scalar and an
    # empty one into $null, which would change the JSON type of e.g. NetworkAddresses (string[]).
    if ($v -is [array]) { return , $v }
    return $v
}

# Copies the named properties into an ordered dictionary, applying the field-level redactions.
function Select-Fields {
    param($Object, [string[]]$Names)
    $row = [ordered]@{}
    foreach ($name in $Names) {
        $value = Get-Prop $Object $name
        switch -Regex ($name) {
            '^PnPDeviceID$' { $value = Get-PnpPlaceholder ([string]$value); break }
            '^(VolumeSerialNumber|SerialNumber)$' { $value = Get-VolumePlaceholder $value; break }
            '^ProviderName$' { if ($value) { Add-CheckOnly ([string]$value); $value = 'REDACTED-UNC-PATH' }; break }
            '^(MacAddress|PermanentAddress)$' { if ($value) { Add-Mac ([string]$value) }; break }
            '^NetworkAddresses$' { foreach ($a in @($value)) { if ($a) { Add-Mac ([string]$a) } }; break }
        }
        if ($null -ne $value -and $value -isnot [string] -and $value -is [System.Collections.IEnumerable]) {
            $value = @($value)
        }
        $row[$name] = $value
    }
    return $row
}

function Get-CimRows {
    param([string]$ClassName, [string]$Namespace = 'root/cimv2')
    try {
        return @(Get-CimInstance -Namespace $Namespace -ClassName $ClassName -ErrorAction Stop)
    } catch {
        Write-Warning ("{0}: {1}" -f $ClassName, $_.Exception.Message)
        return @()
    }
}

# JSON with one line per row: containers are pretty-printed down to $PrettyDepth, then compact.
function ConvertTo-FixtureJson {
    param($Value, [int]$PrettyDepth, [int]$Level = 0)
    if ($null -eq $Value) { return 'null' }
    $isDict = $Value -is [System.Collections.IDictionary]
    $isList = (-not $isDict) -and ($Value -isnot [string]) -and ($Value -is [System.Collections.IEnumerable])
    if ($Level -ge $PrettyDepth -or -not ($isDict -or $isList)) {
        return (ConvertTo-Json -InputObject $Value -Compress -Depth 12)
    }
    $pad = '  ' * ($Level + 1)
    $end = '  ' * $Level
    $parts = New-Object 'System.Collections.Generic.List[string]'
    if ($isDict) {
        foreach ($key in $Value.Keys) {
            $parts.Add($pad + (ConvertTo-Json -InputObject ([string]$key) -Compress) + ': ' +
                (ConvertTo-FixtureJson -Value $Value[$key] -PrettyDepth $PrettyDepth -Level ($Level + 1)))
        }
        if ($parts.Count -eq 0) { return '{}' }
        return "{`n" + ($parts -join ",`n") + "`n$end}"
    }
    foreach ($item in $Value) {
        $parts.Add($pad + (ConvertTo-FixtureJson -Value $item -PrettyDepth $PrettyDepth -Level ($Level + 1)))
    }
    if ($parts.Count -eq 0) { return '[]' }
    return "[`n" + ($parts -join ",`n") + "`n$end]"
}

$script:written = New-Object 'System.Collections.Generic.List[string]'

function Write-Fixture {
    param([string]$Name, [string]$Text)
    $path = Join-Path $OutDir $Name
    [System.IO.File]::WriteAllText($path, (Protect-Text $Text), $utf8NoBom)
    $script:written.Add($Name)
    Write-Host ("  wrote {0}" -f $Name)
}

function Write-JsonFixture {
    param([string]$Name, $Value, [int]$PrettyDepth = 3)
    Write-Fixture $Name ((ConvertTo-FixtureJson -Value $Value -PrettyDepth $PrettyDepth) + "`n")
}

# Runs a program with a timeout and returns its exit code and raw output (never throws).
function Invoke-Tool {
    param([string]$Path, [string]$Arguments, [int]$TimeoutMs = 10000)
    $result = [ordered]@{ exitCode = $null; timedOut = $false; stdout = ''; stderr = ''; error = $null }
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Path
    $info.Arguments = $Arguments
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $p = $null
    try {
        $p = [System.Diagnostics.Process]::Start($info)
        $out = $p.StandardOutput.ReadToEndAsync()
        $err = $p.StandardError.ReadToEndAsync()
        if (-not $p.WaitForExit($TimeoutMs)) {
            $result.timedOut = $true
            try { $p.Kill() } catch { Write-Verbose 'process already gone' }
        } else {
            $p.WaitForExit()
            $result.exitCode = $p.ExitCode
        }
        if ($out.Wait(2000)) { $result.stdout = $out.Result }
        if ($err.Wait(2000)) { $result.stderr = $err.Result }
    } catch {
        $result.error = $_.Exception.Message
    } finally {
        if ($p) { $p.Dispose() }
    }
    return $result
}

function Get-PortablePath {
    param([string]$Path)
    if (-not $Path) { return $Path }
    foreach ($pair in @(@($env:LOCALAPPDATA, '%LOCALAPPDATA%'), @($env:USERPROFILE, '%USERPROFILE%'), @($env:WINDIR, '%WINDIR%'))) {
        if ($pair[0] -and $Path.StartsWith($pair[0], [StringComparison]::OrdinalIgnoreCase)) {
            return $pair[1] + $Path.Substring($pair[0].Length)
        }
    }
    return $Path
}

function Get-SignerInfo {
    param([string]$Path)
    $entry = [ordered]@{ path = (Get-PortablePath $Path); exists = (Test-Path -LiteralPath $Path) }
    if (-not $entry.exists) { return $entry }
    $file = Get-Item -LiteralPath $Path
    $entry.length = $file.Length
    $entry.fileVersion = $file.VersionInfo.FileVersion
    $entry.productVersion = $file.VersionInfo.ProductVersion
    $entry.companyName = $file.VersionInfo.CompanyName
    $entry.sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    $sig = Get-AuthenticodeSignature -LiteralPath $Path
    $entry.status = [string]$sig.Status
    $entry.statusCode = [int]$sig.Status
    $entry.statusMessage = $sig.StatusMessage
    $entry.signatureType = [string](Get-Prop $sig 'SignatureType')
    $entry.isOSBinary = Get-Prop $sig 'IsOSBinary'
    foreach ($pair in @(@('signer', $sig.SignerCertificate), @('timeStamper', $sig.TimeStamperCertificate))) {
        $cert = $pair[1]
        if ($null -eq $cert) { $entry[$pair[0]] = $null; continue }
        $entry[$pair[0]] = [ordered]@{
            subject    = $cert.Subject
            issuer     = $cert.Issuer
            thumbprint = $cert.Thumbprint
            notBefore  = $cert.NotBefore.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ', $inv)
            notAfter   = $cert.NotAfter.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ', $inv)
        }
    }
    # Certificate chain as Windows builds it. No revocation check is requested; Windows may
    # still fetch a missing intermediate certificate over the network (AIA) and cache it, which
    # Windows PowerShell 5.1 cannot switch off.
    $entry.chain = @()
    if ($sig.SignerCertificate) {
        $chain = New-Object System.Security.Cryptography.X509Certificates.X509Chain
        try {
            $chain.ChainPolicy.RevocationMode = [System.Security.Cryptography.X509Certificates.X509RevocationMode]::NoCheck
            [void]$chain.Build($sig.SignerCertificate)
            $entry.chain = @($chain.ChainElements | ForEach-Object {
                    [ordered]@{ subject = $_.Certificate.Subject; thumbprint = $_.Certificate.Thumbprint }
                })
        } catch {
            Write-Warning ("certificate chain of {0}: {1}" -f $Path, $_.Exception.Message)
        } finally {
            $chain.Reset()
        }
    }
    return $entry
}

# ---------------------------------------------------------------------------------------------
# Secrets known before any capture
# ---------------------------------------------------------------------------------------------

Add-Secret $env:USERPROFILE '%USERPROFILE%'
Add-Secret $env:COMPUTERNAME 'REDACTED-HOST' -Identity
$dnsHostName = ''
try { $dnsHostName = [System.Net.Dns]::GetHostName() } catch { Write-Verbose 'no DNS host name' }
Add-Secret $dnsHostName 'REDACTED-HOST' -Identity
Add-Secret $env:USERNAME 'REDACTED-USER' -Identity
if ($env:USERPROFILE) { Add-Secret (Split-Path -Leaf $env:USERPROFILE) 'REDACTED-USER' -Identity }
if ($env:USERDOMAIN) { Add-Secret $env:USERDOMAIN 'REDACTED-HOST' -Identity }

# IP and MAC addresses of this PC: read only to prove later that none of them was written.
$dotNetInterfaces = @([System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces())
foreach ($nic in $dotNetInterfaces) {
    Add-Mac ($nic.GetPhysicalAddress().ToString())
    foreach ($ua in $nic.GetIPProperties().UnicastAddresses) {
        $ip = $ua.Address
        if ([System.Net.IPAddress]::IsLoopback($ip)) { continue }
        Add-CheckOnly (($ip.ToString() -split '%')[0])
    }
}

Write-Host ("Pulso fixture capture -> {0}" -f $OutDir)
$startedUtc = [datetime]::UtcNow

# ---------------------------------------------------------------------------------------------
# Tools
# ---------------------------------------------------------------------------------------------

$nvidiaSmi = Join-Path $env:WINDIR 'System32\nvidia-smi.exe'
$hasNvidiaSmi = Test-Path -LiteralPath $nvidiaSmi
# The exact query of the v0 server (windows/server.ps1).
$nvidiaQuery = '--query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total --format=csv,noheader,nounits'

$adb = $null
$adbCandidates = @()
$wingetPackages = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Packages'
if (Test-Path -LiteralPath $wingetPackages) {
    $adbCandidates += @(Get-ChildItem -Path (Join-Path $wingetPackages 'Google.PlatformTools*') -Directory -ErrorAction SilentlyContinue |
            ForEach-Object { Join-Path $_.FullName 'platform-tools\adb.exe' })
}
$adbCandidates += 'C:\platform-tools\adb.exe'
foreach ($candidate in $adbCandidates) {
    if (Test-Path -LiteralPath $candidate) { $adb = $candidate; break }
}

# ---------------------------------------------------------------------------------------------
# Time-based samples: GPU counters, nvidia-smi CSV, network counters
# ---------------------------------------------------------------------------------------------

$engineSamples = New-Object 'System.Collections.Generic.List[object]'
$memorySamples = New-Object 'System.Collections.Generic.List[object]'
$netSamples = New-Object 'System.Collections.Generic.List[object]'
$nvidiaCsv = New-Object System.Text.StringBuilder
$nvidiaCsvRuns = New-Object 'System.Collections.Generic.List[object]'
$clock = [System.Diagnostics.Stopwatch]::StartNew()

function Get-PerfStamp {
    param([object[]]$Rows)
    $stamp = [ordered]@{ Timestamp_Sys100NS = $null; Timestamp_PerfTime = $null; Frequency_PerfTime = $null; Frequency_Sys100NS = $null; uniform = $true }
    if ($Rows.Count -eq 0) { return $stamp }
    foreach ($k in @('Timestamp_Sys100NS', 'Timestamp_PerfTime', 'Frequency_PerfTime', 'Frequency_Sys100NS')) {
        $stamp[$k] = Get-Prop $Rows[0] $k
    }
    foreach ($r in $Rows) {
        if ((Get-Prop $r 'Timestamp_Sys100NS') -ne $stamp.Timestamp_Sys100NS) { $stamp.uniform = $false; break }
    }
    return $stamp
}

for ($i = 0; $i -lt $Samples; $i++) {
    if ($i -gt 0) { Start-Sleep -Seconds $IntervalSeconds }
    Write-Host ("  sample {0}/{1}" -f ($i + 1), $Samples)
    $t = $clock.ElapsedMilliseconds

    # GPU engines: one instance per process x adapter (LUID) x engine.
    $formatted = Get-CimRows 'Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine'
    $raw = Get-CimRows 'Win32_PerfRawData_GPUPerformanceCounters_GPUEngine'
    $engineSamples.Add([ordered]@{
            elapsedMs = $t
            formatted = [ordered]@{
                stamp = (Get-PerfStamp $formatted)
                rows  = @($formatted | ForEach-Object { Select-Fields $_ @('Name', 'UtilizationPercentage') })
            }
            raw       = [ordered]@{
                stamp = (Get-PerfStamp $raw)
                rows  = @($raw | ForEach-Object { Select-Fields $_ @('Name', 'UtilizationPercentage', 'RunningTime') })
            }
        })

    # GPU memory per adapter (LUID).
    $memory = [ordered]@{ elapsedMs = $clock.ElapsedMilliseconds }
    foreach ($spec in @(
            @('adapterFormatted', 'Win32_PerfFormattedData_GPUPerformanceCounters_GPUAdapterMemory', @('Name', 'DedicatedUsage', 'SharedUsage', 'TotalCommitted')),
            @('adapterRaw', 'Win32_PerfRawData_GPUPerformanceCounters_GPUAdapterMemory', @('Name', 'DedicatedUsage', 'SharedUsage', 'TotalCommitted')),
            @('localAdapterFormatted', 'Win32_PerfFormattedData_GPUPerformanceCounters_GPULocalAdapterMemory', @('Name', 'LocalUsage')),
            @('nonLocalAdapterFormatted', 'Win32_PerfFormattedData_GPUPerformanceCounters_GPUNonLocalAdapterMemory', @('Name', 'NonLocalUsage')))) {
        $fields = $spec[2]
        $memory[$spec[0]] = @(Get-CimRows $spec[1] | ForEach-Object { Select-Fields $_ $fields })
    }
    $memorySamples.Add($memory)

    # nvidia-smi, exact v0 query.
    if ($hasNvidiaSmi) {
        $run = Invoke-Tool $nvidiaSmi $nvidiaQuery 5000
        [void]$nvidiaCsv.Append($run.stdout)
        $nvidiaCsvRuns.Add([ordered]@{ elapsedMs = $clock.ElapsedMilliseconds; exitCode = $run.exitCode; timedOut = $run.timedOut; stdoutLength = $run.stdout.Length; stderr = $run.stderr; error = $run.error })
    }

    # Network byte counters, three views of the same interfaces.
    $perf = Get-CimRows 'Win32_PerfRawData_Tcpip_NetworkInterface'
    $net = [ordered]@{ elapsedMs = $clock.ElapsedMilliseconds }
    $net.perfRawTcpipStamp = Get-PerfStamp $perf
    $net.perfRawTcpip = @($perf | ForEach-Object { Select-Fields $_ @('Name', 'BytesReceivedPersec', 'BytesSentPersec', 'BytesTotalPersec', 'CurrentBandwidth') })
    $stats = @()
    try { $stats = @(Get-NetAdapterStatistics -IncludeHidden -ErrorAction SilentlyContinue) } catch { Write-Warning $_.Exception.Message }
    $net.netAdapterStatistics = @($stats | ForEach-Object {
            Select-Fields $_ @('Name', 'InterfaceDescription', 'ReceivedBytes', 'SentBytes', 'ReceivedUnicastBytes', 'SentUnicastBytes',
                'ReceivedUnicastPackets', 'SentUnicastPackets', 'ReceivedDiscardedPackets', 'OutboundDiscardedPackets')
        })
    $net.dotNetIPStatistics = @([System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() | ForEach-Object {
            $s = $_.GetIPStatistics()
            [ordered]@{ Id = $_.Id; Name = $_.Name; BytesReceived = $s.BytesReceived; BytesSent = $s.BytesSent }
        })
    $netSamples.Add($net)
}

# ---------------------------------------------------------------------------------------------
# One-shot captures
# ---------------------------------------------------------------------------------------------

Write-Host '  one-shot captures'

# Network adapters. Get-NetAdapter -IncludeHidden is the widest list a script can get
# (MSFT_NetAdapter, root/StandardCimv2); its fields mirror MIB_IF_ROW2 of GetIfTable2.
$netAdapterFields = @(
    'Name', 'InterfaceDescription', 'InterfaceName', 'InterfaceIndex', 'InterfaceGuid', 'NetLuid', 'NetLuidIndex',
    'InterfaceType', 'NdisMedium', 'NdisPhysicalMedium', 'MediaConnectState', 'InterfaceOperationalStatus',
    'InterfaceAdminStatus', 'HardwareInterface', 'ConnectorPresent', 'Virtual', 'Hidden', 'EndPointInterface',
    'IMFilter', 'WdmInterface', 'NotUserRemovable', 'iSCSIInterface', 'State', 'MediaDuplexState',
    'OperationalStatusDownMediaDisconnected', 'OperationalStatusDownLowPowerState', 'OperationalStatusDownInterfacePaused',
    'ReceiveLinkSpeed', 'TransmitLinkSpeed', 'Speed', 'MtuSize', 'PermanentAddress', 'NetworkAddresses',
    'PnPDeviceID', 'ComponentID', 'DriverDescription', 'HigherLayerInterfaceIndices', 'LowerLayerInterfaceIndices',
    # Script properties added by the NetAdapter module:
    'Status', 'MacAddress', 'LinkSpeed', 'MediaType', 'PhysicalMediaType', 'ifOperStatus', 'AdminStatus', 'MediaConnectionState')
$hiddenAdapters = @()
$visibleAdapters = @()
try { $hiddenAdapters = @(Get-NetAdapter -IncludeHidden -ErrorAction Stop) } catch { Write-Warning $_.Exception.Message }
try { $visibleAdapters = @(Get-NetAdapter -ErrorAction Stop) } catch { Write-Warning $_.Exception.Message }

$netDoc = [ordered]@{
    notes                      = @(
        'getNetAdapterIncludeHidden: Get-NetAdapter -IncludeHidden (MSFT_NetAdapter), closest script view of GetIfTable2 rows.',
        'getNetAdapterVisibleNames: what plain Get-NetAdapter lists.',
        'msftNetAdapterCimNames: Get-CimInstance MSFT_NetAdapter without the cmdlet (no hidden rows).',
        'win32NetworkAdapter: legacy Win32_NetworkAdapter rows.',
        'dotNetNetworkInterfaces: System.Net.NetworkInformation (GetAdaptersAddresses), enum names + numeric values.',
        'samples: byte counters a few seconds apart (see elapsedMs) from Win32_PerfRawData_Tcpip_NetworkInterface, Get-NetAdapterStatistics -IncludeHidden and .NET GetIPStatistics.',
        'GetIfTable2 itself was NOT called (needs P/Invoke; Add-Type is blocked by Smart App Control).')
    getNetAdapterIncludeHidden = @($hiddenAdapters | ForEach-Object { Select-Fields $_ $netAdapterFields })
    getNetAdapterVisibleNames  = @($visibleAdapters | ForEach-Object { [string]$_.Name })
    msftNetAdapterCimNames     = @(Get-CimRows 'MSFT_NetAdapter' 'root/StandardCimv2' | ForEach-Object { [string]$_.Name })
    win32NetworkAdapter        = @(Get-CimRows 'Win32_NetworkAdapter' | ForEach-Object {
            Select-Fields $_ @('DeviceID', 'Index', 'InterfaceIndex', 'Name', 'Description', 'ProductName', 'NetConnectionID',
                'AdapterType', 'AdapterTypeId', 'NetConnectionStatus', 'NetEnabled', 'PhysicalAdapter', 'Speed', 'MacAddress',
                'GUID', 'PnPDeviceID', 'ServiceName', 'Manufacturer', 'Installed', 'ConfigManagerErrorCode')
        })
    dotNetNetworkInterfaces    = @($dotNetInterfaces | ForEach-Object {
            [ordered]@{
                Id                        = $_.Id
                Name                      = $_.Name
                Description               = $_.Description
                NetworkInterfaceType      = [string]$_.NetworkInterfaceType
                NetworkInterfaceTypeValue = [int]$_.NetworkInterfaceType
                OperationalStatus         = [string]$_.OperationalStatus
                OperationalStatusValue    = [int]$_.OperationalStatus
                Speed                     = $_.Speed
                IsReceiveOnly             = $_.IsReceiveOnly
                SupportsMulticast         = $_.SupportsMulticast
                PhysicalAddressLength     = $_.GetPhysicalAddress().GetAddressBytes().Length
            }
        })
    samples                    = $netSamples
}

# Disks.
$disksDoc = [ordered]@{
    win32LogicalDisk = @(Get-CimRows 'Win32_LogicalDisk' | ForEach-Object {
            Select-Fields $_ @('DeviceID', 'DriveType', 'VolumeName', 'Size', 'FreeSpace', 'FileSystem', 'MediaType', 'Description',
                'Compressed', 'ProviderName', 'VolumeSerialNumber')
        })
    win32Volume      = @(Get-CimRows 'Win32_Volume' | ForEach-Object {
            Select-Fields $_ @('Name', 'DeviceID', 'DriveLetter', 'DriveType', 'Label', 'Capacity', 'FreeSpace', 'FileSystem',
                'BootVolume', 'SystemVolume', 'Automount', 'SerialNumber')
        })
}

# Video controllers (which adapters exist; hybrid graphics shows two).
$videoControllers = @(Get-CimRows 'Win32_VideoController' | ForEach-Object {
        Select-Fields $_ @('Name', 'AdapterCompatibility', 'VideoProcessor', 'AdapterRAM', 'DriverVersion', 'DriverDate', 'Status',
            'Availability', 'ConfigManagerErrorCode', 'CurrentHorizontalResolution', 'CurrentVerticalResolution', 'PnPDeviceID')
    })

# nvidia-smi full XML, once.
$nvidiaXmlRun = $null
if ($hasNvidiaSmi) { $nvidiaXmlRun = Invoke-Tool $nvidiaSmi '-q -x' 15000 }

# Signers.
$signerDoc = [ordered]@{
    nvidiaSmi = (Get-SignerInfo $nvidiaSmi)
    adb       = $(if ($adb) { Get-SignerInfo $adb } else { [ordered]@{ path = $null; exists = $false } })
}

# adb (read-only commands only).
$adbMeta = [ordered]@{ found = [bool]$adb; path = (Get-PortablePath $adb); serverWasRunning = $null; startAdbServerSwitch = [bool]$StartAdbServer; devicesQueried = $false; serverStoppedAfterwards = $false; deviceCount = 0 }
$adbVersionText = "adb not found on this PC`n"
$adbDevicesText = "adb not found on this PC`n"
if ($adb) {
    $versionRun = Invoke-Tool $adb 'version' 10000
    $adbVersionText = $versionRun.stdout
    $adbMeta.versionExitCode = $versionRun.exitCode

    # `adb devices` starts the adb server when none is running, and that is a change to the PC
    # (and possibly a dialog on the phone). Only do it when the caller asked for it.
    $adbMeta.serverWasRunning = [bool]@(Get-Process -Name adb -ErrorAction SilentlyContinue).Count
    if (-not $adbMeta.serverWasRunning -and -not $StartAdbServer) {
        $adbDevicesText = "adb server not running; not started`n"
        $adbMeta.note = 'adb devices was not run: no adb process existed and -StartAdbServer was not given'
        Write-Warning 'No adb server is running: adb devices was skipped. Start Pulso (or pass -StartAdbServer) to capture the device list.'
    } else {
        $adbMeta.devicesQueried = $true
        $devicesRun = Invoke-Tool $adb 'devices -l' 20000
        $adbMeta.devicesExitCode = $devicesRun.exitCode
        $adbMeta.devicesTimedOut = $devicesRun.timedOut
        $adbMeta.devicesStderr = $devicesRun.stderr
        $adbDevicesText = $devicesRun.stdout

        # Phone serials: first column of every device line.
        foreach ($line in ($devicesRun.stdout -split "`r?`n")) {
            if ($line -match '^(\S+)\s+(device|offline|unauthorized|recovery|sideload|bootloader|host|authorizing|connecting|no permissions)\b') {
                $serial = $Matches[1]
                if (-not $script:phoneMap.ContainsKey($serial)) {
                    $script:phoneMap[$serial] = 'PHONE-SERIAL-{0}' -f ($script:phoneMap.Count + 1)
                    Add-Secret $serial $script:phoneMap[$serial]
                }
            }
        }
        $adbMeta.deviceCount = $script:phoneMap.Count
        if ($script:phoneMap.Count -eq 0 -and -not $devicesRun.timedOut -and $devicesRun.exitCode -eq 0) {
            $adbMeta.note = 'no device was connected during the capture'
        }

        # Leave the PC as it was found: stop the adb server only if this script started it.
        if (-not $adbMeta.serverWasRunning) {
            [void](Invoke-Tool $adb 'kill-server' 10000)
            $adbMeta.serverStoppedAfterwards = $true
        }
    }
}

# ---------------------------------------------------------------------------------------------
# Capture metadata
# ---------------------------------------------------------------------------------------------

$os = @(Get-CimRows 'Win32_OperatingSystem')[0]
$currentVersion = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction SilentlyContinue
$computerName = [string]$env:COMPUTERNAME
$dnsName = [string]$dnsHostName

$meta = [ordered]@{
    script          = 'tests/fixtures-capture.ps1'
    capturedAtUtc   = $startedUtc.ToString('yyyy-MM-ddTHH:mm:ssZ', $inv)
    samples         = $Samples
    intervalSeconds = $IntervalSeconds
    os              = [ordered]@{
        caption        = (Get-Prop $os 'Caption')
        version        = (Get-Prop $os 'Version')
        buildNumber    = (Get-Prop $os 'BuildNumber')
        ubr            = (Get-Prop $currentVersion 'UBR')
        displayVersion = (Get-Prop $currentVersion 'DisplayVersion')
        architecture   = (Get-Prop $os 'OSArchitecture')
        osLanguage     = (Get-Prop $os 'OSLanguage')
        locale         = (Get-Prop $os 'Locale')
    }
    locale          = [ordered]@{
        culture         = (Get-Culture).Name
        uiCulture       = (Get-UICulture).Name
        installedUi     = [Globalization.CultureInfo]::InstalledUICulture.Name
        decimalSeparator = (Get-Culture).NumberFormat.NumberDecimalSeparator
        oemCodePage     = [Globalization.CultureInfo]::InstalledUICulture.TextInfo.OEMCodePage
    }
    powershell      = $PSVersionTable.PSVersion.ToString()
    # Host name source of the v0 server is the COMPUTERNAME environment variable. Value redacted.
    computerName    = [ordered]@{
        source                  = 'env:COMPUTERNAME'
        length                  = $computerName.Length
        isAscii                 = ($computerName -notmatch '[^\x20-\x7E]')
        dnsHostNameLength       = $dnsName.Length
        dnsHostNameEqualsIgnoreCase = ($dnsName -ieq $computerName)
        dnsHostNameEqualsExact  = ($dnsName -ceq $computerName)
    }
    nvidiaSmi       = [ordered]@{
        path      = (Get-PortablePath $nvidiaSmi)
        found     = $hasNvidiaSmi
        csvQuery  = $nvidiaQuery
        csvRuns   = $nvidiaCsvRuns
        xmlQuery  = '-q -x'
        xmlRun    = $(if ($nvidiaXmlRun) { [ordered]@{ exitCode = $nvidiaXmlRun.exitCode; timedOut = $nvidiaXmlRun.timedOut; stdoutLength = $nvidiaXmlRun.stdout.Length; stderr = $nvidiaXmlRun.stderr; error = $nvidiaXmlRun.error } } else { $null })
    }
    adb             = $adbMeta
    counts          = [ordered]@{
        gpuEngineInstancesPerSample = @($engineSamples | ForEach-Object { @($_.formatted.rows).Count })
        netAdaptersIncludeHidden    = $hiddenAdapters.Count
        netAdaptersVisible          = $visibleAdapters.Count
        logicalDisks                = @($disksDoc.win32LogicalDisk).Count
    }
}

# ---------------------------------------------------------------------------------------------
# Write (redaction is applied inside Write-Fixture)
# ---------------------------------------------------------------------------------------------

Write-JsonFixture 'gpu-engine.json' ([ordered]@{
        notes   = @(
            'Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine and Win32_PerfRawData_..._GPUEngine.',
            'Instance name: pid_PID_luid_0xHIGH_0xLOW_phys_N_eng_N_engtype_TYPE (TYPE can be empty).',
            'formatted.UtilizationPercentage is a percentage; raw.UtilizationPercentage is running time in 100 ns units (rate = delta / delta of stamp.Timestamp_Sys100NS).',
            'The formatted class reports no timestamps (stamp fields are null there).',
            'stamp holds the perf timestamps of the first row; stamp.uniform says whether every row of the sample had the same Timestamp_Sys100NS.')
        samples = $engineSamples
    }) 5
Write-JsonFixture 'gpu-memory.json' ([ordered]@{
        notes            = @(
            'GPUAdapterMemory / GPULocalAdapterMemory / GPUNonLocalAdapterMemory counters, values in bytes.',
            'Instance name: luid_0xHIGH_0xLOW_phys_N (plus _part_N for the local/non-local classes).',
            'videoControllers: Win32_VideoController rows for the same adapters (AdapterRAM is a 32-bit value and saturates at 4 GiB).')
        videoControllers = $videoControllers
        samples          = $memorySamples
    }) 4
Write-JsonFixture 'net-adapters.json' $netDoc 4
Write-JsonFixture 'disks.json' $disksDoc 2
Write-JsonFixture 'signer.json' $signerDoc 6
Write-Fixture 'adb-version.txt' $adbVersionText
Write-Fixture 'adb-devices.txt' $adbDevicesText
if ($hasNvidiaSmi) {
    Write-Fixture 'nvidia-smi.csv' $nvidiaCsv.ToString()
    Write-Fixture 'nvidia-smi.xml' (Protect-NvidiaXml $nvidiaXmlRun.stdout)
} else {
    Write-Warning 'nvidia-smi.exe not found: nvidia-smi.csv / nvidia-smi.xml not written.'
}
Write-JsonFixture 'capture-meta.json' $meta 6

# ---------------------------------------------------------------------------------------------
# Self-check: nothing that was redacted may be left in any file of the folder
# ---------------------------------------------------------------------------------------------

$failures = New-Object 'System.Collections.Generic.List[string]'
$warnings = New-Object 'System.Collections.Generic.List[string]'
$literals = @($script:secrets | ForEach-Object { $_.Value }) + @($script:checkOnly) | Sort-Object -Unique
$files = @(Get-ChildItem -LiteralPath $OutDir -File)
foreach ($file in $files) {
    $text = [System.IO.File]::ReadAllText($file.FullName)
    foreach ($literal in $literals) {
        if ($text.IndexOf($literal, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            # Never print the value itself: say which kind of value and where.
            $failures.Add(('{0}: contains a redacted value (length {1})' -f $file.Name, $literal.Length))
        }
    }
    foreach ($m in [regex]::Matches($text, $guidPattern)) {
        if (-not $m.Value.StartsWith($guidPlaceholderPrefix)) { $failures.Add(('{0}: GUID left at offset {1}' -f $file.Name, $m.Index)) }
    }
    foreach ($m in [regex]::Matches($text, $macPattern)) {
        if ($m.Value -notmatch '^02[:-]00[:-]00[:-]00[:-]00[:-]') { $failures.Add(('{0}: MAC-like value left at offset {1}' -f $file.Name, $m.Index)) }
    }
    foreach ($m in [regex]::Matches($text, $ipv4Pattern)) {
        # Version numbers look like IPv4 addresses; the real addresses of this PC are in $literals.
        $warnings.Add(('{0}: IPv4-like text "{1}" (check that it is a version number)' -f $file.Name, $m.Value))
    }
}

Write-Host ''
Write-Host ('Redaction check: {0} files, {1} literal values, {2} GUIDs, {3} MACs, {4} phone serials, {5} volume serials replaced.' -f `
        $files.Count, $literals.Count, $script:guidMap.Count, $script:macMap.Count, $script:phoneMap.Count, $script:volMap.Count)
foreach ($w in ($warnings | Sort-Object -Unique)) { Write-Host ("  note: {0}" -f $w) }
if ($failures.Count -gt 0) {
    foreach ($f in ($failures | Sort-Object -Unique)) { Write-Host ("  FAIL: {0}" -f $f) }
    Write-Host 'Redaction check FAILED: do not commit these files.'
    exit 1
}
Write-Host 'Redaction check passed.'
exit 0
