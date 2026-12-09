<#
    smoke.ps1 - Quick test of the server (the same test works for Windows and macOS).
    Runs on Windows PowerShell 5.1 and on PowerShell 7.

    Usage: ./tests/smoke.ps1 -Url http://localhost:8080
#>
param([string]$Url = 'http://localhost:8080')

$ErrorActionPreference = 'Stop'
$failures = 0
function Assert-That([bool]$ok, [string]$description) {
    if ($ok) { Write-Host "  ok   $description" } else { Write-Host "  FAIL $description"; $script:failures++ }
}

# Sends an HTTP request without throwing on 4xx (so 400/404/405 can be tested).
function Send-Request([string]$method, [string]$path, [string]$hostHeader) {
    $req = [System.Net.HttpWebRequest]::Create("$Url$path")
    $req.Method = $method
    $req.Timeout = 5000
    if ($hostHeader) { $req.Host = $hostHeader }
    if ($method -eq 'POST') { $req.ContentLength = 0 }
    try { $resp = $req.GetResponse() } catch [System.Net.WebException] { $resp = $_.Exception.Response; if (-not $resp) { throw } }
    $reader = New-Object System.IO.StreamReader($resp.GetResponseStream())
    $body = $reader.ReadToEnd(); $reader.Close()
    $r = [pscustomobject]@{ Status = [int]$resp.StatusCode; ContentType = $resp.ContentType; Body = $body }
    $resp.Close()
    return $r
}

# Waits for the first complete sample (up to 30 s).
Write-Host "Waiting for the server at $Url ..."
$stats = $null
$deadline = (Get-Date).AddSeconds(30)
while ((Get-Date) -lt $deadline) {
    try {
        $r = Send-Request 'GET' '/api/stats'
        $d = $r.Body | ConvertFrom-Json
        if ($d.ready -and $null -ne $d.cpu.total) { $stats = $d; break }
    } catch { }
    Start-Sleep -Seconds 1
}
if (-not $stats) { throw 'The server did not answer with data within 30 s.' }
Write-Host ($r.Body)

Write-Host 'API /api/stats:'
Assert-That ($r.ContentType -like 'application/json*') 'Content-Type is JSON'
Assert-That ($stats.ready -eq $true) 'ready is true'
Assert-That ($stats.cpu.total -ge 0 -and $stats.cpu.total -le 100) 'cpu.total between 0 and 100'
Assert-That ($stats.ram.total -gt 0 -and $stats.ram.used -gt 0 -and $stats.ram.used -le $stats.ram.total) 'ram used/total coherent'
Assert-That (@($stats.disks).Count -ge 1) 'at least one disk'
Assert-That ($stats.net.down -ge 0 -and $stats.net.up -ge 0) 'net down/up >= 0'
Assert-That ([string]$stats.host -ne '') 'host is not empty'
Assert-That ($stats.uptime -gt 0) 'uptime > 0'
Assert-That ($null -eq $stats.error) 'error is null'

Write-Host 'Page and security rules:'
$p = Send-Request 'GET' '/'
Assert-That ($p.Status -eq 200 -and $p.Body -match '<title>') 'GET / returns the page'
Assert-That ((Send-Request 'GET' '/nothing').Status -eq 404) 'unknown path -> 404'
Assert-That ((Send-Request 'GET' '/../README.md').Status -eq 404) 'outside the folder -> 404'
Assert-That ((Send-Request 'POST' '/api/stats').Status -eq 405) 'POST -> 405'
$port = ([uri]$Url).Port
Assert-That ((Send-Request 'GET' '/api/stats' "127.0.0.1:$port").Status -eq 400) 'Host other than localhost -> 400'
Assert-That ((Send-Request 'GET' '/api/stats' 'example.com').Status -eq 400) 'External Host (DNS rebinding) -> 400'

if ($failures) { throw "$failures test(s) failed." }
Write-Host 'All tests passed.'
