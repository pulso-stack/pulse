<#
.SYNOPSIS
    Validates the brand SVGs in assets/brand.

.DESCRIPTION
    Checks every *.svg file (and README.md) in the brand folder:
      - UTF-8 without BOM, LF line endings;
      - well-formed XML, no DOCTYPE, no processing instructions;
      - only plain shape elements (svg, title, g, rect, circle, path);
      - no scripts, links, styles, event attributes, url() references, images or text;
      - the expected viewBox, width and height for each known file;
      - only palette colours (template images: black only).
    Uses only what ships with Windows PowerShell 5.1 (System.Xml). Exits with 1 on any failure.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\tools\brand\validate.ps1
#>
[CmdletBinding()]
param(
    [string]$Path
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

# $PSScriptRoot is empty inside param() defaults in Windows PowerShell 5.1, so resolve the default here.
if (-not $Path) {
    $Path = Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) '..\..\assets\brand'
}

$svgNamespace = 'http://www.w3.org/2000/svg'
$allowedElements = @('svg', 'title', 'g', 'rect', 'circle', 'path')
$allowedAttributes = @(
    'xmlns', 'viewBox', 'width', 'height', 'shape-rendering', 'transform',
    'x', 'y', 'rx', 'cx', 'cy', 'r', 'd',
    'fill', 'fill-rule', 'stroke', 'stroke-width', 'stroke-linecap', 'stroke-linejoin'
)
$palette = @('#E8572E', '#2A1A14', '#FFD27A', '#FBEFE3')
$templateFiles = @('tray-template-mac.svg', 'tray-template-mac@2x.svg')

# File name -> expected canvas (width, height). viewBox must be "0 0 width height".
$expectedCanvas = @{
    'mark.svg'                 = @(512, 512)
    'app-icon.svg'             = @(512, 512)
    'app-icon-20.svg'          = @(20, 20)
    'tray-16.svg'              = @(16, 16)
    'tray-template-mac.svg'    = @(18, 18)
    'tray-template-mac@2x.svg' = @(36, 36)
    'avatar.svg'               = @(460, 460)
    'logo-horizontal.svg'      = @(1250, 512)
    'logo-horizontal-dark.svg' = @(1250, 512)
}

$script:failures = 0

function Add-Failure {
    param([string]$File, [string]$Message)
    $script:failures++
    Write-Host ("FAIL  {0}: {1}" -f $File, $Message)
}

function Test-TextEncoding {
    param([string]$File, [byte[]]$Bytes)
    if ($Bytes.Length -ge 3 -and $Bytes[0] -eq 0xEF -and $Bytes[1] -eq 0xBB -and $Bytes[2] -eq 0xBF) {
        Add-Failure $File 'starts with a UTF-8 BOM'
    }
    if ([Array]::IndexOf($Bytes, [byte]13) -ge 0) {
        Add-Failure $File 'contains CR (line endings must be LF)'
    }
    try {
        $strict = New-Object System.Text.UTF8Encoding($false, $true)
        [void]$strict.GetString($Bytes)
    } catch {
        Add-Failure $File 'is not valid UTF-8'
    }
}

function Test-SvgFile {
    param([System.IO.FileInfo]$Item)

    $name = $Item.Name
    $bytes = [System.IO.File]::ReadAllBytes($Item.FullName)
    Test-TextEncoding $name $bytes

    $settings = New-Object System.Xml.XmlReaderSettings
    $settings.DtdProcessing = [System.Xml.DtdProcessing]::Prohibit
    $settings.XmlResolver = $null
    $doc = New-Object System.Xml.XmlDocument
    $doc.XmlResolver = $null
    $stream = New-Object System.IO.MemoryStream(, $bytes)
    $reader = $null
    try {
        $reader = [System.Xml.XmlReader]::Create($stream, $settings)
        $doc.Load($reader)
    } catch {
        Add-Failure $name ("not well-formed XML: {0}" -f $_.Exception.Message)
        return
    } finally {
        if ($reader) { $reader.Close() }
        $stream.Dispose()
    }

    $root = $doc.DocumentElement
    if ($root.LocalName -ne 'svg' -or $root.NamespaceURI -ne $svgNamespace) {
        Add-Failure $name 'root element is not <svg> in the SVG namespace'
        return
    }

    if ($expectedCanvas.ContainsKey($name)) {
        $w = $expectedCanvas[$name][0]
        $h = $expectedCanvas[$name][1]
        $viewBox = "0 0 $w $h"
        if ($root.GetAttribute('viewBox') -ne $viewBox) {
            Add-Failure $name ("viewBox is '{0}', expected '{1}'" -f $root.GetAttribute('viewBox'), $viewBox)
        }
        if ($root.GetAttribute('width') -ne "$w" -or $root.GetAttribute('height') -ne "$h") {
            Add-Failure $name ("width/height are {0}x{1}, expected {2}x{3}" -f $root.GetAttribute('width'), $root.GetAttribute('height'), $w, $h)
        }
    } else {
        Add-Failure $name 'unknown file: add it to $expectedCanvas in validate.ps1'
    }

    $titles = @($root.ChildNodes | Where-Object { $_.NodeType -eq 'Element' -and $_.LocalName -eq 'title' })
    if ($titles.Count -ne 1) {
        Add-Failure $name 'must have exactly one <title> child'
    }

    $isTemplate = $templateFiles -contains $name
    foreach ($node in $doc.SelectNodes('//node()')) {
        switch ($node.NodeType) {
            'ProcessingInstruction' { Add-Failure $name 'contains a processing instruction' }
            'CDATA' { Add-Failure $name 'contains a CDATA section' }
            'EntityReference' { Add-Failure $name 'contains an entity reference' }
            'Element' {
                if ($node.NamespaceURI -ne $svgNamespace) {
                    Add-Failure $name ("element <{0}> is not in the SVG namespace" -f $node.Name)
                }
                if ($allowedElements -cnotcontains $node.LocalName) {
                    Add-Failure $name ("element <{0}> is not allowed" -f $node.Name)
                }
                foreach ($attr in $node.Attributes) {
                    $attrName = $attr.Name
                    $value = $attr.Value
                    if ($allowedAttributes -cnotcontains $attrName) {
                        Add-Failure $name ("attribute '{0}' on <{1}> is not allowed" -f $attrName, $node.Name)
                    }
                    if ($attrName -eq 'xmlns') {
                        if ($value -ne $svgNamespace) {
                            Add-Failure $name ("unexpected namespace '{0}'" -f $value)
                        }
                        continue
                    }
                    if ($value -match '(?i)url\s*\(|javascript:|data:|https?:|//|@import|&#') {
                        Add-Failure $name ("attribute '{0}' on <{1}> holds a reference: '{2}'" -f $attrName, $node.Name, $value)
                    }
                    if ($attrName -eq 'fill' -or $attrName -eq 'stroke') {
                        if ($value -eq 'none') { continue }
                        if ($isTemplate) {
                            if ($value -cne '#000000') {
                                Add-Failure $name ("template image must be black only, found {0}='{1}'" -f $attrName, $value)
                            }
                        } elseif ($palette -cnotcontains $value) {
                            Add-Failure $name ("{0}='{1}' is not a palette colour" -f $attrName, $value)
                        }
                    }
                }
            }
        }
    }
}

$folder = (Resolve-Path -LiteralPath $Path).ProviderPath
$svgFiles = @(Get-ChildItem -LiteralPath $folder -Filter '*.svg' -File | Sort-Object Name)
if ($svgFiles.Count -eq 0) {
    Add-Failure $folder 'no SVG files found'
}

foreach ($item in $svgFiles) {
    $before = $script:failures
    Test-SvgFile $item
    if ($script:failures -eq $before) {
        Write-Host ("ok    {0}" -f $item.Name)
    }
}

foreach ($expected in ($expectedCanvas.Keys | Sort-Object)) {
    if (-not (Test-Path -LiteralPath (Join-Path $folder $expected))) {
        Add-Failure $expected 'file is missing'
    }
}

$readme = Join-Path $folder 'README.md'
if (Test-Path -LiteralPath $readme) {
    $before = $script:failures
    Test-TextEncoding 'README.md' ([System.IO.File]::ReadAllBytes($readme))
    if ($script:failures -eq $before) {
        Write-Host 'ok    README.md'
    }
} else {
    Add-Failure 'README.md' 'file is missing'
}

if ($script:failures -gt 0) {
    Write-Host ("{0} problem(s) found." -f $script:failures)
    exit 1
}
Write-Host ("All {0} SVG files passed." -f $svgFiles.Count)
exit 0
