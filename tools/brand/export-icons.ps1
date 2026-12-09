<#
.SYNOPSIS
    Exports the Pulso brand SVGs to PNG and builds the Windows icon (pulso.ico).

.DESCRIPTION
    Renders the SVGs in assets/brand with Microsoft Edge in headless mode (signed by Microsoft, already
    installed with Windows), so nothing has to be downloaded, installed or compiled.

    1. Each SVG is wrapped in a tiny local HTML page inside a fresh temp folder
       ($env:TEMP\pulso-brand-export) and screenshotted by headless Edge with a transparent background.
       Every PNG is checked for its pixel size before it is copied to assets/brand/png/.
    2. assets/brand/pulso.ico is built from those PNGs: 16, 20, 24, 32, 40, 48 and 64 as 32-bit BGRA
       BMP (DIB) entries and 256 as a PNG-compressed entry. Windows rc.exe rejects PNG entries below
       256, which is why the small sizes are BMP. The 16 px frame is the hand-drawn tray-16.svg and the
       20 px frame is the hand-drawn app-icon-20.svg, because app-icon.svg is not legible below 24 px;
       24 px and up are app-icon.svg scaled. Each BMP entry carries a 1-bit AND mask built from the
       alpha channel (bit set = fully transparent pixel) for consumers that ignore alpha.
    3. A summary table is printed and the .ico directory is parsed back and verified.

    Writes only to assets/brand/png/, assets/brand/pulso.ico and the temp folder, which is deleted at
    the end. Safe to run again: every output is overwritten. Uses only what ships with Windows
    PowerShell 5.1 and .NET Framework (System.Drawing); no Add-Type. Exits with 1 on any failure.

.PARAMETER EdgePath
    Path to msedge.exe. Default: the standard Edge install folders.

.PARAMETER TimeoutSeconds
    How long a single Edge render may take before it is stopped and retried (up to 3 attempts). Default: 15.
    A normal render takes about a second. With a fresh profile, headless Edge sometimes hangs on
    one launch per run; the retry handles it.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\tools\brand\export-icons.ps1
#>
[CmdletBinding()]
param(
    [string]$EdgePath,
    [ValidateRange(5, 600)]
    [int]$TimeoutSeconds = 15
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

# System.Drawing is part of .NET Framework; load it by its full name (no Add-Type).
[void][System.Reflection.Assembly]::Load('System.Drawing, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b03f5f7f11d50a3a')

# $PSScriptRoot is empty inside param() defaults in Windows PowerShell 5.1, so resolve paths here.
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$brandDir = [System.IO.Path]::GetFullPath((Join-Path $scriptDir '..\..\assets\brand'))
$pngDir = Join-Path $brandDir 'png'
$icoPath = Join-Path $brandDir 'pulso.ico'
$tempDir = Join-Path $env:TEMP 'pulso-brand-export'
$profileDir = Join-Path $tempDir 'edge-profile'

$icoBmpSizes = @(16, 20, 24, 32, 40, 48, 64)
$icoPngSize = 256
# .ico frames that do not come from app-icon-<size>.png (hand-drawn pixel-grid sources).
$icoSourceOverrides = @{ 16 = 'tray-16.png' }

# ---------------------------------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------------------------------

function Resolve-EdgePath {
    param([string]$Preferred)
    $candidates = @()
    if ($Preferred) { $candidates += $Preferred }
    $candidates += @(
        'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe',
        'C:\Program Files\Microsoft\Edge\Application\msedge.exe'
    )
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
    }
    throw 'Microsoft Edge (msedge.exe) was not found. Pass -EdgePath.'
}

function ConvertTo-FileUri {
    param([string]$LocalPath)
    return ([System.Uri]([System.IO.Path]::GetFullPath($LocalPath))).AbsoluteUri
}

function Get-SvgAspectRatio {
    # Width / height from the SVG viewBox.
    param([string]$SvgPath)
    $xml = New-Object System.Xml.XmlDocument
    $xml.XmlResolver = $null
    $xml.Load($SvgPath)
    $parts = ($xml.DocumentElement.GetAttribute('viewBox').Trim() -split '[\s,]+')
    if ($parts.Count -ne 4) { throw "No usable viewBox in $SvgPath" }
    $inv = [System.Globalization.CultureInfo]::InvariantCulture
    $w = [double]::Parse($parts[2], $inv)
    $h = [double]::Parse($parts[3], $inv)
    if ($w -le 0 -or $h -le 0) { throw "Invalid viewBox in $SvgPath" }
    return $w / $h
}

function Stop-ExportEdge {
    # Stops only the Edge processes that use this script's private profile folder.
    $marker = $profileDir.ToLowerInvariant()
    $procs = @(Get-CimInstance -ClassName Win32_Process -Filter "Name='msedge.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -and $_.CommandLine.ToLowerInvariant().Contains($marker) })
    foreach ($proc in $procs) {
        Stop-Process -Id $proc.ProcessId -Force -ErrorAction SilentlyContinue
    }
    return $procs.Count
}

function Wait-ExportEdgeGone {
    for ($i = 0; $i -lt 20; $i++) {
        if ((Stop-ExportEdge) -eq 0) { return }
        Start-Sleep -Milliseconds 500
    }
}

function Get-PngSize {
    # Returns @(width, height) of an image file without keeping it locked.
    param([string]$Path)
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    $stream = New-Object System.IO.MemoryStream (, $bytes)
    try {
        $img = [System.Drawing.Image]::FromStream($stream)
        try { return @($img.Width, $img.Height) } finally { $img.Dispose() }
    } finally {
        $stream.Dispose()
    }
}

function Get-CornerAlpha {
    # Alpha of the top-left pixel: 0 means the background stayed transparent.
    param([string]$Path)
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    $stream = New-Object System.IO.MemoryStream (, $bytes)
    try {
        $bmp = New-Object System.Drawing.Bitmap $stream
        try { return $bmp.GetPixel(0, 0).A } finally { $bmp.Dispose() }
    } finally {
        $stream.Dispose()
    }
}

function Invoke-EdgeRender {
    # Renders one SVG at Width x Height px to a PNG with a transparent background.
    param(
        [string]$Edge,
        [string]$SvgPath,
        [int]$Width,
        [int]$Height,
        [string]$OutPng
    )
    $name = [System.IO.Path]::GetFileNameWithoutExtension($OutPng)
    $htmlPath = Join-Path $tempDir ($name + '.html')
    $tempPng = Join-Path $tempDir ($name + '.png')
    $svgUri = ConvertTo-FileUri $SvgPath
    $html = '<!DOCTYPE html><html><head><meta charset="utf-8"></head>' +
    '<body style="margin:0;background:transparent">' +
    '<img src="' + $svgUri + '" style="width:' + $Width + 'px;height:' + $Height + 'px;display:block">' +
    '</body></html>'
    [System.IO.File]::WriteAllText($htmlPath, $html, (New-Object System.Text.UTF8Encoding $false))

    $edgeArgs = @(
        '--headless=new',
        '--disable-gpu',
        '--hide-scrollbars',
        '--default-background-color=00000000',
        "--window-size=$Width,$Height",
        '--force-device-scale-factor=1',
        '--no-first-run',
        '--no-default-browser-check',
        '--disable-extensions',
        '--disable-sync',
        '--disable-background-networking',
        '--disable-component-update',
        "--user-data-dir=`"$profileDir`"",
        "--screenshot=`"$tempPng`"",
        "`"$(ConvertTo-FileUri $htmlPath)`""
    )

    $attempts = 3
    for ($attempt = 1; $attempt -le $attempts; $attempt++) {
        if (Test-Path -LiteralPath $tempPng) { Remove-Item -LiteralPath $tempPng -Force }
        $proc = Start-Process -FilePath $Edge -ArgumentList $edgeArgs -PassThru -WindowStyle Hidden
        $exited = $proc.WaitForExit($TimeoutSeconds * 1000)
        if (-not $exited) {
            Write-Warning "Edge did not finish $name within $TimeoutSeconds s (attempt $attempt of $attempts); stopping it."
            Wait-ExportEdgeGone
            continue
        }
        if ($proc.ExitCode -ne 0) {
            Write-Warning "Edge exited with code $($proc.ExitCode) for $name (attempt $attempt of $attempts)."
            Wait-ExportEdgeGone
            continue
        }
        if (-not (Test-Path -LiteralPath $tempPng)) {
            Write-Warning "Edge wrote no screenshot for $name (attempt $attempt of $attempts)."
            continue
        }
        $size = Get-PngSize $tempPng
        if ($size[0] -ne $Width -or $size[1] -ne $Height) {
            throw "$name is $($size[0])x$($size[1]) px, expected ${Width}x${Height}."
        }
        Copy-Item -LiteralPath $tempPng -Destination $OutPng -Force
        return
    }
    throw "Could not render $name after $attempts attempts."
}

function Get-BmpDib {
    # 32-bit BGRA DIB for an .ico entry: BITMAPINFOHEADER (height = 2*h), bottom-up XOR rows,
    # then the 1-bit AND mask (bottom-up, rows padded to 4 bytes, bit set where alpha is 0 so consumers
    # that ignore the alpha channel still get a transparent background). Alpha is straight (not
    # premultiplied). Fully transparent pixels are written as 0,0,0,0.
    param([string]$PngPath)
    $bytes = [System.IO.File]::ReadAllBytes($PngPath)
    $stream = New-Object System.IO.MemoryStream (, $bytes)
    $src = New-Object System.Drawing.Bitmap $stream
    try {
        $w = $src.Width
        $h = $src.Height
        $rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
        $data = $src.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly,
            [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try {
            $rowBytes = $w * 4
            $maskRowBytes = [int]([math]::Floor(($w + 31) / 32)) * 4
            $xor = New-Object byte[] ($rowBytes * $h)
            $mask = New-Object byte[] ($maskRowBytes * $h)
            $row = New-Object byte[] $rowBytes
            for ($y = 0; $y -lt $h; $y++) {
                # Format32bppArgb is B,G,R,A in memory, which is the DIB byte order.
                $ptr = [System.IntPtr]::Add($data.Scan0, $y * $data.Stride)
                [System.Runtime.InteropServices.Marshal]::Copy($ptr, $row, 0, $rowBytes)
                # Bottom-up: source row y goes to DIB row (h - 1 - y).
                $maskRowStart = ($h - 1 - $y) * $maskRowBytes
                for ($x = 0; $x -lt $w; $x++) {
                    if ($row[$x * 4 + 3] -eq 0) {
                        $row[$x * 4] = 0
                        $row[$x * 4 + 1] = 0
                        $row[$x * 4 + 2] = 0
                        $maskIndex = $maskRowStart + ($x -shr 3)
                        $mask[$maskIndex] = [byte]($mask[$maskIndex] -bor (0x80 -shr ($x -band 7)))
                    }
                }
                [System.Array]::Copy($row, 0, $xor, ($h - 1 - $y) * $rowBytes, $rowBytes)
            }
        } finally {
            $src.UnlockBits($data)
        }
    } finally {
        $src.Dispose()
        $stream.Dispose()
    }

    $maskBytes = $mask.Length
    $out = New-Object System.IO.MemoryStream
    $bw = New-Object System.IO.BinaryWriter $out
    $bw.Write([uint32]40)                       # biSize
    $bw.Write([int32]$w)                        # biWidth
    $bw.Write([int32]($h * 2))                  # biHeight (XOR + AND)
    $bw.Write([uint16]1)                        # biPlanes
    $bw.Write([uint16]32)                       # biBitCount
    $bw.Write([uint32]0)                        # biCompression = BI_RGB
    $bw.Write([uint32]($xor.Length + $maskBytes)) # biSizeImage
    $bw.Write([int32]0)                         # biXPelsPerMeter
    $bw.Write([int32]0)                         # biYPelsPerMeter
    $bw.Write([uint32]0)                        # biClrUsed
    $bw.Write([uint32]0)                        # biClrImportant
    $bw.Write($xor)
    $bw.Write($mask)
    $bw.Flush()
    $result = $out.ToArray()
    $bw.Dispose()
    return , $result
}

function New-IcoFile {
    # Entries: array of @{ Size = n; Data = byte[] }.
    param([object[]]$Entries, [string]$Path)
    $out = New-Object System.IO.MemoryStream
    $bw = New-Object System.IO.BinaryWriter $out
    $bw.Write([uint16]0)                        # ICONDIR.idReserved
    $bw.Write([uint16]1)                        # ICONDIR.idType = icon
    $bw.Write([uint16]$Entries.Count)           # ICONDIR.idCount
    $offset = 6 + 16 * $Entries.Count
    foreach ($e in $Entries) {
        $dim = if ($e.Size -ge 256) { 0 } else { $e.Size }
        $bw.Write([byte]$dim)                   # bWidth (0 = 256)
        $bw.Write([byte]$dim)                   # bHeight (0 = 256)
        $bw.Write([byte]0)                      # bColorCount
        $bw.Write([byte]0)                      # bReserved
        $bw.Write([uint16]1)                    # wPlanes
        $bw.Write([uint16]32)                   # wBitCount
        $bw.Write([uint32]$e.Data.Length)       # dwBytesInRes
        $bw.Write([uint32]$offset)              # dwImageOffset
        $offset += $e.Data.Length
    }
    foreach ($e in $Entries) { $bw.Write([byte[]]$e.Data) }
    $bw.Flush()
    [System.IO.File]::WriteAllBytes($Path, $out.ToArray())
    $bw.Dispose()
}

function Test-IcoFile {
    # Parses the .ico back and checks the directory and each image header. Returns row objects.
    param([string]$Path, [int[]]$ExpectedSizes)
    $b = [System.IO.File]::ReadAllBytes($Path)
    $problems = New-Object System.Collections.Generic.List[string]
    if ($b.Length -lt 6) { throw "$Path is too short." }
    $reserved = [System.BitConverter]::ToUInt16($b, 0)
    $type = [System.BitConverter]::ToUInt16($b, 2)
    $count = [System.BitConverter]::ToUInt16($b, 4)
    if ($reserved -ne 0) { $problems.Add("idReserved is $reserved") }
    if ($type -ne 1) { $problems.Add("idType is $type") }
    if ($count -ne $ExpectedSizes.Count) { $problems.Add("idCount is $count, expected $($ExpectedSizes.Count)") }
    $rows = @()
    $expectedOffset = 6 + 16 * $count
    for ($i = 0; $i -lt $count; $i++) {
        $p = 6 + 16 * $i
        $w = [int]$b[$p]; if ($w -eq 0) { $w = 256 }
        $h = [int]$b[$p + 1]; if ($h -eq 0) { $h = 256 }
        $planes = [System.BitConverter]::ToUInt16($b, $p + 4)
        $bpp = [System.BitConverter]::ToUInt16($b, $p + 6)
        $len = [System.BitConverter]::ToUInt32($b, $p + 8)
        $off = [System.BitConverter]::ToUInt32($b, $p + 12)
        $label = "entry $i (${w}x${h})"
        if ($i -lt $ExpectedSizes.Count -and $w -ne $ExpectedSizes[$i]) { $problems.Add("$label expected size $($ExpectedSizes[$i])") }
        if ($w -ne $h) { $problems.Add("$label is not square") }
        if ($b[$p + 2] -ne 0 -or $b[$p + 3] -ne 0) { $problems.Add("$label colour count/reserved not 0") }
        if ($planes -ne 1) { $problems.Add("$label planes = $planes") }
        if ($bpp -ne 32) { $problems.Add("$label bitcount = $bpp") }
        if ($off -ne $expectedOffset) { $problems.Add("$label offset $off, expected $expectedOffset") }
        if ($off + $len -gt $b.Length) { $problems.Add("$label runs past end of file"); continue }
        $expectedOffset = $off + $len

        $isPng = ($b[$off] -eq 0x89 -and $b[$off + 1] -eq 0x50 -and $b[$off + 2] -eq 0x4E -and $b[$off + 3] -eq 0x47)
        if ($isPng) {
            $format = 'PNG'
            # IHDR width/height are big-endian at offsets 16 and 20 of the PNG stream.
            $pw = ([int]$b[$off + 16] -shl 24) -bor ([int]$b[$off + 17] -shl 16) -bor ([int]$b[$off + 18] -shl 8) -bor [int]$b[$off + 19]
            $ph = ([int]$b[$off + 20] -shl 24) -bor ([int]$b[$off + 21] -shl 16) -bor ([int]$b[$off + 22] -shl 8) -bor [int]$b[$off + 23]
            if ($pw -ne $w -or $ph -ne $h) { $problems.Add("$label PNG IHDR is ${pw}x${ph}") }
            if ($w -lt 256) { $problems.Add("$label is PNG below 256 (rc.exe rejects it)") }
        } else {
            $format = 'BMP'
            $biSize = [System.BitConverter]::ToUInt32($b, $off)
            $biW = [System.BitConverter]::ToInt32($b, $off + 4)
            $biH = [System.BitConverter]::ToInt32($b, $off + 8)
            $biPlanes = [System.BitConverter]::ToUInt16($b, $off + 12)
            $biBpp = [System.BitConverter]::ToUInt16($b, $off + 14)
            $biComp = [System.BitConverter]::ToUInt32($b, $off + 16)
            $maskRow = [int]([math]::Floor(($w + 31) / 32)) * 4
            $expectedLen = 40 + $w * $h * 4 + $maskRow * $h
            if ($biSize -ne 40) { $problems.Add("$label biSize = $biSize") }
            if ($biW -ne $w -or $biH -ne 2 * $h) { $problems.Add("$label DIB is ${biW}x${biH}, expected ${w}x$(2 * $h)") }
            if ($biPlanes -ne 1 -or $biBpp -ne 32 -or $biComp -ne 0) { $problems.Add("$label DIB planes/bpp/compression = $biPlanes/$biBpp/$biComp") }
            if ($len -ne $expectedLen) {
                $problems.Add("$label is $len bytes, expected $expectedLen")
            } else {
                # The AND mask bit must be set exactly where the pixel's alpha is 0 (both are bottom-up).
                $xorStart = $off + 40
                $maskStart = $xorStart + $w * $h * 4
                $mismatches = 0
                for ($y = 0; $y -lt $h; $y++) {
                    for ($x = 0; $x -lt $w; $x++) {
                        $alphaIsZero = ($b[$xorStart + ($y * $w + $x) * 4 + 3] -eq 0)
                        $maskBit = (($b[$maskStart + $y * $maskRow + ($x -shr 3)] -band (0x80 -shr ($x -band 7))) -ne 0)
                        if ($alphaIsZero -ne $maskBit) { $mismatches++ }
                    }
                }
                if ($mismatches -gt 0) { $problems.Add("$label AND mask differs from alpha at $mismatches pixel(s)") }
            }
        }
        $rows += [pscustomobject]@{ Entry = $i; Size = "${w}x${h}"; Format = $format; Bpp = $bpp; Bytes = $len; Offset = $off }
    }
    if ($expectedOffset -ne $b.Length) { $problems.Add("file has $($b.Length - $expectedOffset) trailing bytes") }
    return [pscustomobject]@{ Rows = $rows; Problems = $problems }
}

# ---------------------------------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------------------------------

$edge = Resolve-EdgePath $EdgePath
Write-Host "Edge:   $edge"
Write-Host "Brand:  $brandDir"

foreach ($svg in @('app-icon.svg', 'app-icon-20.svg', 'tray-16.svg', 'tray-template-mac.svg', 'tray-template-mac@2x.svg',
        'avatar.svg', 'logo-horizontal.svg', 'logo-horizontal-dark.svg')) {
    if (-not (Test-Path -LiteralPath (Join-Path $brandDir $svg) -PathType Leaf)) { throw "Missing $svg in $brandDir" }
}

# Logos: height 128, width from the viewBox ratio.
$logoHeight = 128
$logoWidth = [int][math]::Round($logoHeight * (Get-SvgAspectRatio (Join-Path $brandDir 'logo-horizontal.svg')),
    [System.MidpointRounding]::AwayFromZero)

$jobs = @()
# app-icon.svg is only scaled down to 24 px. Below that the hand-drawn files are used:
# app-icon-20.svg at 20 px and tray-16.svg at 16 px (there is no app-icon-16.png).
foreach ($n in @(24, 32, 40, 48, 64, 128, 256, 512, 1024)) {
    $jobs += [pscustomobject]@{ Svg = 'app-icon.svg'; Out = "app-icon-$n.png"; W = $n; H = $n; Transparent = $true }
}
$jobs += [pscustomobject]@{ Svg = 'app-icon-20.svg'; Out = 'app-icon-20.png'; W = 20; H = 20; Transparent = $true }
$jobs += [pscustomobject]@{ Svg = 'tray-16.svg'; Out = 'tray-16.png'; W = 16; H = 16; Transparent = $true }
$jobs += [pscustomobject]@{ Svg = 'tray-template-mac.svg'; Out = 'tray-template-mac.png'; W = 18; H = 18; Transparent = $true }
$jobs += [pscustomobject]@{ Svg = 'tray-template-mac@2x.svg'; Out = 'tray-template-mac@2x.png'; W = 36; H = 36; Transparent = $true }
$jobs += [pscustomobject]@{ Svg = 'avatar.svg'; Out = 'avatar-460.png'; W = 460; H = 460; Transparent = $false }
$jobs += [pscustomobject]@{ Svg = 'logo-horizontal.svg'; Out = 'logo-horizontal.png'; W = $logoWidth; H = $logoHeight; Transparent = $true }
$jobs += [pscustomobject]@{ Svg = 'logo-horizontal-dark.svg'; Out = 'logo-horizontal-dark.png'; W = $logoWidth; H = $logoHeight; Transparent = $true }

$failed = $false
try {
    # Fresh temp folder (also removes leftovers from an interrupted run).
    if (Test-Path -LiteralPath $tempDir) {
        Wait-ExportEdgeGone
        Remove-Item -LiteralPath $tempDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $tempDir | Out-Null
    New-Item -ItemType Directory -Path $profileDir | Out-Null
    if (-not (Test-Path -LiteralPath $pngDir)) { New-Item -ItemType Directory -Path $pngDir | Out-Null }

    # 1. Render the PNGs.
    foreach ($job in $jobs) {
        Write-Host ("Render  {0,-28} {1,5} x {2,-5} <- {3}" -f $job.Out, $job.W, $job.H, $job.Svg)
        Invoke-EdgeRender -Edge $edge -SvgPath (Join-Path $brandDir $job.Svg) -Width $job.W -Height $job.H `
            -OutPng (Join-Path $pngDir $job.Out)
        $alpha = Get-CornerAlpha (Join-Path $pngDir $job.Out)
        if ($job.Transparent -and $alpha -ne 0) {
            throw "$($job.Out): background is not transparent (corner alpha $alpha)."
        }
        if (-not $job.Transparent -and $alpha -ne 255) {
            throw "$($job.Out): expected an opaque background (corner alpha $alpha)."
        }
    }

    # 2. Build pulso.ico.
    $entries = @()
    foreach ($n in $icoBmpSizes) {
        $sourcePng = if ($icoSourceOverrides.ContainsKey($n)) { $icoSourceOverrides[$n] } else { "app-icon-$n.png" }
        $sourceSize = Get-PngSize (Join-Path $pngDir $sourcePng)
        if ($sourceSize[0] -ne $n -or $sourceSize[1] -ne $n) {
            throw "$sourcePng is $($sourceSize[0])x$($sourceSize[1]) px, expected ${n}x${n} for the .ico."
        }
        $entries += @{ Size = $n; Data = (Get-BmpDib (Join-Path $pngDir $sourcePng)) }
    }
    $entries += @{ Size = $icoPngSize; Data = [System.IO.File]::ReadAllBytes((Join-Path $pngDir "app-icon-$icoPngSize.png")) }
    New-IcoFile -Entries $entries -Path $icoPath

    # 3. Summary and verification.
    Write-Host ''
    Write-Host 'Outputs'
    $summary = @()
    foreach ($job in $jobs) {
        $file = Join-Path $pngDir $job.Out
        $size = Get-PngSize $file
        $summary += [pscustomobject]@{
            File  = 'png/' + $job.Out
            Pixels = "$($size[0])x$($size[1])"
            Bytes = (Get-Item -LiteralPath $file).Length
        }
    }
    $summary += [pscustomobject]@{
        File  = 'pulso.ico'
        Pixels = (($icoBmpSizes + $icoPngSize) -join ',')
        Bytes = (Get-Item -LiteralPath $icoPath).Length
    }
    $summary | Format-Table -AutoSize | Out-String -Width 200 | Write-Host

    Write-Host 'pulso.ico directory (parsed back)'
    $check = Test-IcoFile -Path $icoPath -ExpectedSizes ($icoBmpSizes + $icoPngSize)
    $check.Rows | Format-Table -AutoSize | Out-String -Width 200 | Write-Host

    # Extra check: System.Drawing.Icon can open the file and pick a size.
    try {
        $icon = New-Object System.Drawing.Icon $icoPath, 32, 32
        try { Write-Host "System.Drawing.Icon opened pulso.ico; 32 px request -> $($icon.Width)x$($icon.Height)" } finally { $icon.Dispose() }
    } catch {
        Write-Warning "System.Drawing.Icon could not open pulso.ico: $($_.Exception.Message)"
    }

    if ($check.Problems.Count -gt 0) {
        foreach ($problem in $check.Problems) { Write-Host "ICO PROBLEM: $problem" -ForegroundColor Red }
        $failed = $true
    } else {
        Write-Host 'pulso.ico: directory OK.' -ForegroundColor Green
    }
} catch {
    Write-Host "FAILED: $($_.Exception.Message)" -ForegroundColor Red
    $failed = $true
} finally {
    Wait-ExportEdgeGone
    if (Test-Path -LiteralPath $tempDir) {
        Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path -LiteralPath $tempDir) { Write-Warning "Could not delete $tempDir" }
}

if ($failed) { exit 1 }
exit 0
