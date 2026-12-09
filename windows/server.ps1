<#
    server.ps1 - Pulso dashboard server (Windows)

    What it does:
      - Serves HTTP ONLY on http://localhost:<port>/ (no administrator rights needed).
      - GET /           -> index.html
      - GET /api/stats  -> JSON with the PC metrics
      - Anything else   -> 404 / 405. There is no endpoint that runs commands.

    How it collects:
      - A background runspace reads the metrics every second and caches the latest result
        as JSON. HTTP requests only read that cache, so they are answered immediately.
      - It uses the CIM "PerfRawData" classes (raw counters) and computes rates from two
        consecutive samples. CIM class names are never localized, so this works on any
        Windows language (Get-Counter paths are translated and would break).
        The "PerfFormattedData" classes give the same numbers but take ~270 ms per query.
      - If nvidia-smi.exe exists (signed by NVIDIA), it is used for GPU temperature/usage.

    Usage:
      powershell -ExecutionPolicy Bypass -File server.ps1            (port 8080)
      powershell -ExecutionPolicy Bypass -File server.ps1 -Port 9090
    To stop: Ctrl+C (or stop.ps1 when it was started by start.ps1).
#>
param(
    [ValidateRange(1024, 65535)]
    [int]$Port = 8080
)

$ErrorActionPreference = 'Stop'
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
# The page lives one folder up (shared by Windows and macOS).
$htmlPath = Join-Path (Split-Path -Parent $scriptDir) 'index.html'

# ---------------------------------------------------------------------------
# State shared between the collector runspace and the HTTP loop.
# ---------------------------------------------------------------------------
$state = [hashtable]::Synchronized(@{
    Json    = '{"ready":false}'   # latest JSON
    Running = $true               # set to $false to stop the collector
    Error   = $null               # latest collector error (diagnostics only)
})

# ---------------------------------------------------------------------------
# Collector (runs in its own runspace).
# ---------------------------------------------------------------------------
$collector = {
    param($state)

    $ErrorActionPreference = 'Stop'
    $inv = [Globalization.CultureInfo]::InvariantCulture
    $session = New-CimSession   # reused local session (faster than one per query)

    # Optional nvidia-smi: System32 first (installed by the driver), then PATH.
    # Only used when its digital signature is valid.
    $nvidiaSmi = $null
    $candidates = @("$env:WINDIR\System32\nvidia-smi.exe")
    $cmd = Get-Command nvidia-smi.exe -ErrorAction SilentlyContinue
    if ($cmd) { $candidates += $cmd.Source }
    foreach ($c in $candidates) {
        if ((Test-Path $c) -and (Get-AuthenticodeSignature $c).Status -eq 'Valid') { $nvidiaSmi = $c; break }
    }

    # Runs nvidia-smi with a 3 s timeout (a hung driver must not hang the collector).
    function Read-NvidiaSmi {
        $info = New-Object System.Diagnostics.ProcessStartInfo
        $info.FileName = $nvidiaSmi
        $info.Arguments = '--query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total --format=csv,noheader,nounits'
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardOutput = $true
        $p = [System.Diagnostics.Process]::Start($info)
        try {
            $out = $p.StandardOutput.ReadToEndAsync()
            if (-not $p.WaitForExit(3000) -or -not $out.Wait(1000)) { try { $p.Kill() } catch { }; return $null }
            if ($p.ExitCode -ne 0) { return $null }
            return ($out.Result -split "`r?`n")[0]
        } finally { $p.Dispose() }
    }

    function Get-Cim([string]$class, [string[]]$props) {
        Get-CimInstance -CimSession $session -ClassName $class -Property $props
    }

    # Previous samples (to compute deltas).
    $prevCpu = @{}; $prevNet = @{}; $prevGpu = @{}
    $disks = @(); $nvidia = $null; $cycle = 0; $luid = $null

    while ($state.Running) {
        $started = [DateTime]::UtcNow
        try {
            # ---- CPU (total and per core) -------------------------------------
            # The raw PercentProcessorTime counts IDLE time in 100 ns units.
            # usage % = 100 * (1 - idleElapsed / timeElapsed)
            $cores = @(); $cpuTotal = $null
            foreach ($p in (Get-Cim 'Win32_PerfRawData_PerfOS_Processor' @('Name', 'PercentProcessorTime', 'Timestamp_Sys100NS'))) {
                $a = $prevCpu[$p.Name]
                if ($a) {
                    $dt = [double]($p.Timestamp_Sys100NS - $a.Timestamp_Sys100NS)
                    if ($dt -gt 0) {
                        $usage = 100.0 * (1.0 - ([double]($p.PercentProcessorTime - $a.PercentProcessorTime) / $dt))
                        $usage = [Math]::Round([Math]::Min(100, [Math]::Max(0, $usage)), 1)
                        if ($p.Name -eq '_Total') { $cpuTotal = $usage }
                        else { $cores += [pscustomobject]@{ n = [int]$p.Name; usage = $usage } }
                    }
                }
                $prevCpu[$p.Name] = $p
            }
            $cores = @($cores | Sort-Object n | ForEach-Object { $_.usage })

            # ---- RAM and uptime -----------------------------------------------
            $os = Get-Cim 'Win32_OperatingSystem' @('TotalVisibleMemorySize', 'FreePhysicalMemory', 'LastBootUpTime')
            $ramTotal = [double]$os.TotalVisibleMemorySize * 1KB
            $ramUsed = $ramTotal - [double]$os.FreePhysicalMemory * 1KB
            $uptimeSec = [long]([DateTime]::Now - $os.LastBootUpTime).TotalSeconds

            # ---- Network (sum of physical interfaces) -------------------------
            # Byte counters are cumulative; rate = delta / elapsed seconds.
            # Virtual adapters (Hyper-V, WSL, VPN...) are skipped so traffic is not counted twice.
            $down = 0.0; $up = 0.0
            foreach ($r in (Get-Cim 'Win32_PerfRawData_Tcpip_NetworkInterface' @('Name', 'BytesReceivedPersec', 'BytesSentPersec', 'Timestamp_PerfTime', 'Frequency_PerfTime'))) {
                if ($r.Name -match 'Hyper-V|vEthernet|Loopback|isatap|Teredo|WFP|QoS|Virtual|TAP|WireGuard|Tunnel') { continue }
                $a = $prevNet[$r.Name]
                if ($a -and $r.Frequency_PerfTime -gt 0) {
                    $sec = [double]($r.Timestamp_PerfTime - $a.Timestamp_PerfTime) / $r.Frequency_PerfTime
                    if ($sec -gt 0) {
                        $down += [Math]::Max(0, [double]($r.BytesReceivedPersec - $a.BytesReceivedPersec) / $sec)
                        $up   += [Math]::Max(0, [double]($r.BytesSentPersec - $a.BytesSentPersec) / $sec)
                    }
                }
                $prevNet[$r.Name] = $r
            }

            # ---- nvidia-smi (every 2 s), if present ---------------------------
            if ($nvidiaSmi -and ($cycle % 2 -eq 0)) {
                try {
                    $c = @("$(Read-NvidiaSmi)".Split(',') | ForEach-Object { $_.Trim() })
                    if ($c.Count -ge 5) {
                        $num = { param($t) $v = 0.0; if ([double]::TryParse($t, [Globalization.NumberStyles]::Float, $inv, [ref]$v)) { $v } else { $null } }
                        $nvidia = @{
                            name  = $c[0]
                            temp  = & $num $c[1]
                            usage = & $num $c[2]
                            memMB = & $num $c[3]
                            totMB = & $num $c[4]
                        }
                    } else { $nvidia = $null }   # failed: do not keep showing stale values
                } catch { $nvidia = $null }
            }

            # ---- GPU from Windows counters (any vendor) -----------------------
            # Instances are named "pid_X_luid_Y_phys_0_eng_N_engtype_Type". Processes are summed
            # per engine (eng_N) of each adapter (luid); adapter usage is its busiest engine,
            # like Task Manager. Own try block: if these classes are missing (e.g. basic display
            # driver), everything else still works.
            $gpuUsage = $null; $gpuMem = @{}
            try {
                # This query returns hundreds of instances and costs ~45 MB of RAM in PowerShell,
                # so it only runs when nvidia-smi is not providing GPU usage.
                $perEngine = @{}; $newGpu = @{}
                $instances = @()
                if (-not ($nvidia -and $null -ne $nvidia.usage)) {
                    $instances = Get-Cim 'Win32_PerfRawData_GPUPerformanceCounters_GPUEngine' @('Name', 'UtilizationPercentage', 'Timestamp_Sys100NS')
                }
                foreach ($e in $instances) {
                    $newGpu[$e.Name] = $e
                    $a = $prevGpu[$e.Name]
                    if (-not $a) { continue }
                    $dt = [double]($e.Timestamp_Sys100NS - $a.Timestamp_Sys100NS)
                    if ($dt -le 0) { continue }
                    if ($e.Name -match 'luid_(0x[0-9A-Fa-f]+_0x[0-9A-Fa-f]+)_phys_\d+_eng_(\d+)_engtype_') {
                        $key = $Matches[1] + '|' + $Matches[2]
                        $perEngine[$key] = [double]$perEngine[$key] + 100.0 * [double]($e.UtilizationPercentage - $a.UtilizationPercentage) / $dt
                    }
                }
                $prevGpu = $newGpu   # replace everything: instances of exited processes disappear

                # Video memory per adapter (direct value, in bytes).
                foreach ($m in (Get-Cim 'Win32_PerfRawData_GPUPerformanceCounters_GPUAdapterMemory' @('Name', 'DedicatedUsage', 'SharedUsage'))) {
                    if ($m.Name -match 'luid_(0x[0-9A-Fa-f]+_0x[0-9A-Fa-f]+)_phys') { $gpuMem[$Matches[1]] = $m }
                }
                # "Main" adapter = the one using the most dedicated memory (usually the discrete GPU).
                # Picked once and kept, so it does not flip between integrated and discrete.
                if (-not $luid -or -not $gpuMem.ContainsKey($luid)) {
                    $luid = $null; $max = -1
                    foreach ($k in $gpuMem.Keys) { if ([double]$gpuMem[$k].DedicatedUsage -gt $max) { $max = [double]$gpuMem[$k].DedicatedUsage; $luid = $k } }
                }
                if ($luid -and @($instances).Count -gt 0) {
                    $gpuUsage = 0.0
                    foreach ($k in $perEngine.Keys) { if ($k.StartsWith($luid + '|') -and $perEngine[$k] -gt $gpuUsage) { $gpuUsage = $perEngine[$k] } }
                    $gpuUsage = [Math]::Round([Math]::Min(100, $gpuUsage), 1)
                }
            } catch { $luid = $null; $gpuMem = @{}; $gpuUsage = $null }

            # ---- Disks (every 10 s, they change slowly) -----------------------
            if ($cycle % 10 -eq 0) {
                $disks = @(Get-CimInstance -CimSession $session -ClassName Win32_LogicalDisk -Filter 'DriveType=3' -Property DeviceID, VolumeName, Size, FreeSpace |
                    Where-Object { $_.Size -gt 0 } |
                    ForEach-Object {
                        [ordered]@{
                            name  = $_.DeviceID
                            label = $_.VolumeName
                            total = [double]$_.Size
                            free  = [double]$_.FreeSpace
                            usage = [Math]::Round(100.0 * (1 - [double]$_.FreeSpace / [double]$_.Size), 1)
                        }
                    })
            }

            # GPU object from both sources (nvidia-smi wins).
            $gpu = $null
            if (($luid -and $gpuMem.ContainsKey($luid)) -or $nvidia) {
                $gpu = [ordered]@{
                    name     = $null
                    usage    = $gpuUsage
                    temp     = $null
                    memUsed  = $null
                    memTotal = $null
                }
                if ($luid -and $gpuMem.ContainsKey($luid)) { $gpu.memUsed = [double]$gpuMem[$luid].DedicatedUsage }
                if ($nvidia) {
                    $gpu.name = $nvidia.name
                    if ($null -ne $nvidia.temp)  { $gpu.temp = [Math]::Round($nvidia.temp, 0) }
                    if ($null -ne $nvidia.usage) { $gpu.usage = $nvidia.usage }
                    if ($null -ne $nvidia.memMB) { $gpu.memUsed = $nvidia.memMB * 1MB }
                    if ($null -ne $nvidia.totMB) { $gpu.memTotal = $nvidia.totMB * 1MB }
                }
            }

            $data = [ordered]@{
                ready  = ($null -ne $cpuTotal)
                time   = [DateTime]::Now.ToString('s')
                host   = $env:COMPUTERNAME
                uptime = $uptimeSec
                cpu    = [ordered]@{ total = $cpuTotal; cores = $cores }
                ram    = [ordered]@{ used = $ramUsed; total = $ramTotal }
                disks  = $disks
                net    = [ordered]@{ down = [Math]::Round($down); up = [Math]::Round($up) }
                gpu    = $gpu
                error  = $state.Error    # latest collector error (null = all good)
            }
            $state.Json = ConvertTo-Json $data -Depth 5 -Compress
            $state.Error = $null
        } catch {
            $state.Error = "$_"
        }
        $cycle++
        # Once a minute ask .NET to release unused memory (keeps the process small).
        if ($cycle % 60 -eq 0) { [GC]::Collect(); [GC]::WaitForPendingFinalizers() }

        # Sleep for the rest of the second, in short slices so stopping is quick.
        $remaining = 1000 - ([DateTime]::UtcNow - $started).TotalMilliseconds
        while ($remaining -gt 0 -and $state.Running) {
            Start-Sleep -Milliseconds ([Math]::Min(200, [int]$remaining))
            $remaining -= 200
        }
    }
    Remove-CimSession $session
}

# ---------------------------------------------------------------------------
# Start the collector in the background.
# ---------------------------------------------------------------------------
$runspace = [runspacefactory]::CreateRunspace()
$runspace.Open()
$ps = [powershell]::Create()
$ps.Runspace = $runspace
[void]$ps.AddScript($collector).AddArgument($state)
$task = $ps.BeginInvoke()

# ---------------------------------------------------------------------------
# HTTP server.
# ---------------------------------------------------------------------------
$listener = New-Object System.Net.HttpListener
# "localhost" only: HTTP.sys rejects requests with any other Host header
# (blocks network access and DNS rebinding).
$listener.Prefixes.Add("http://localhost:$Port/")
try {
    $listener.Start()
} catch {
    Write-Host "ERROR: could not open port $Port. Another program may be using it." -ForegroundColor Red
    Write-Host "Details: $_"
    $state.Running = $false
    exit 1
}
Write-Host "Pulso: server at http://localhost:$Port/  (Ctrl+C to stop)"

$utf8 = New-Object System.Text.UTF8Encoding($false)

function Send-Response($ctx, [int]$status, [string]$type, [byte[]]$body) {
    $resp = $ctx.Response
    $resp.StatusCode = $status
    $resp.ContentType = $type
    $resp.Headers['Cache-Control'] = 'no-store'
    $resp.Headers['X-Content-Type-Options'] = 'nosniff'
    $resp.Headers['Referrer-Policy'] = 'no-referrer'
    $resp.ContentLength64 = $body.Length
    $resp.OutputStream.Write($body, 0, $body.Length)
    $resp.OutputStream.Close()
}

try {
    while ($listener.IsListening) {
        # BeginGetContext + short waits, so Ctrl+C can interrupt the script.
        $async = $listener.BeginGetContext($null, $null)
        while (-not $async.AsyncWaitHandle.WaitOne(250)) { }
        $ctx = $listener.EndGetContext($async)
        try {
            $req = $ctx.Request
            $path = $req.Url.AbsolutePath
            if ($req.HttpMethod -ne 'GET' -and $req.HttpMethod -ne 'HEAD') {
                $ctx.Response.Headers['Allow'] = 'GET, HEAD'
                Send-Response $ctx 405 'text/plain; charset=utf-8' $utf8.GetBytes('Method not allowed')
            } elseif ($path -eq '/api/stats') {
                Send-Response $ctx 200 'application/json; charset=utf-8' $utf8.GetBytes($state.Json)
            } elseif ($path -eq '/' -or $path -eq '/index.html') {
                # Read on every request: the HTML can be edited without restarting.
                Send-Response $ctx 200 'text/html; charset=utf-8' ([IO.File]::ReadAllBytes($htmlPath))
            } else {
                Send-Response $ctx 404 'text/plain; charset=utf-8' $utf8.GetBytes('Not found')
            }
        } catch {
            # e.g. the client closed the connection midway. Ignore and continue.
            try { $ctx.Response.Abort() } catch { }
        }
    }
} finally {
    Write-Host 'Pulso: stopping...'
    $state.Running = $false
    $listener.Stop(); $listener.Close()
    [void]$task.AsyncWaitHandle.WaitOne(3000)
    $ps.Dispose(); $runspace.Dispose()
}
