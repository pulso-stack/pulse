<#
    make-icon.ps1 - Draws the Pulso icon (dark circle with a green heartbeat line)
    and saves assets/pulso.png (1024 px) and assets/pulso.ico (16 to 256 px).
    Uses only System.Drawing, which ships with Windows. Run it again to change the drawing.
#>
Add-Type -AssemblyName System.Drawing
$assetsDir = Join-Path (Split-Path -Parent $PSScriptRoot) 'assets'

function New-PulsoImage([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.Clear([System.Drawing.Color]::Transparent)
    $scale = $size / 32.0
    $background = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(20, 25, 37))
    $g.FillEllipse($background, 0, 0, $size - 1, $size - 1)
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(129, 199, 132)), ([Math]::Max(1.5, 3 * $scale))
    $pen.LineJoin = 'Round'; $pen.StartCap = 'Round'; $pen.EndCap = 'Round'
    $pts = @(@(4, 17), @(11, 17), @(14, 8), @(18, 25), @(21, 17), @(28, 17)) |
        ForEach-Object { New-Object System.Drawing.PointF ([float]($_[0] * $scale)), ([float]($_[1] * $scale)) }
    $g.DrawLines($pen, [System.Drawing.PointF[]]$pts)
    $g.Dispose(); $pen.Dispose(); $background.Dispose()
    return $bmp
}

function Get-Png([System.Drawing.Bitmap]$bmp) {
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    return , $ms.ToArray()
}

$large = New-PulsoImage 1024
$large.Save((Join-Path $assetsDir 'pulso.png'), [System.Drawing.Imaging.ImageFormat]::Png)

# .ico holding several PNG images (format accepted since Windows Vista).
$sizes = 16, 32, 48, 256
$pngs = foreach ($s in $sizes) { , (Get-Png (New-PulsoImage $s)) }
$ms = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $ms
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $bytes = $pngs[$i]
    $w.Write([byte]($s % 256)); $w.Write([byte]($s % 256))   # 256 becomes 0, as the format requires
    $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$bytes.Length); $w.Write([uint32]$offset)
    $offset += $bytes.Length
}
foreach ($bytes in $pngs) { $w.Write($bytes) }
[IO.File]::WriteAllBytes((Join-Path $assetsDir 'pulso.ico'), $ms.ToArray())
Write-Host "Icons saved to $assetsDir"
