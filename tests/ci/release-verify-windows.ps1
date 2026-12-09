# release-rust.yml, job `verify-windows` (plan 6.4, signed releases only). Fails closed:
# when this script fails nothing is published.
#
#   - the signed file has a Valid Authenticode signature whose signer subject names
#     "SignPath Foundation"; the certificate chain and the timestamp are logged;
#   - every PE section of the signed file is byte-identical to the unsigned build artifact
#     (Authenticode only adds the certificate table), so the signed file is the file this
#     workflow built and tested; in particular the cargo-auditable section `.dep-v0`, which the
#     SBOM was generated from, is unchanged.
# Installed copy and uninstall temp copy: checked by tests/install-windows.ps1 (M7), which
# tests/ci/release-test-windows.ps1 runs against the signed file in the next step.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Signed,
    [Parameter(Mandatory = $true)][string]$Unsigned
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$Signed = (Resolve-Path -LiteralPath $Signed).ProviderPath
$Unsigned = (Resolve-Path -LiteralPath $Unsigned).ProviderPath
$failures = New-Object System.Collections.Generic.List[string]
$facts = [ordered]@{}

function Get-PeSection([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) { throw "$Path is not a PE file" }
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    if ([BitConverter]::ToUInt32($bytes, $pe) -ne 0x00004550) { throw "$Path has no PE signature" }
    $count = [BitConverter]::ToUInt16($bytes, $pe + 6)
    $optional = [BitConverter]::ToUInt16($bytes, $pe + 20)
    $table = $pe + 24 + $optional
    $sections = [ordered]@{}
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        for ($i = 0; $i -lt $count; $i++) {
            $entry = $table + 40 * $i
            $name = [Text.Encoding]::ASCII.GetString($bytes, $entry, 8).TrimEnd([char]0)
            $rawSize = [BitConverter]::ToUInt32($bytes, $entry + 16)
            $rawPointer = [BitConverter]::ToUInt32($bytes, $entry + 20)
            $hash = [BitConverter]::ToString($sha.ComputeHash($bytes, [int]$rawPointer, [int]$rawSize)).Replace('-', '')
            $sections[$name] = "$rawSize/$hash"
        }
    } finally {
        $sha.Dispose()
    }
    return $sections
}

# Signature.
$signature = Get-AuthenticodeSignature -LiteralPath $Signed
$facts['status'] = "$($signature.Status)"
$subject = if ($signature.SignerCertificate) { $signature.SignerCertificate.Subject } else { '' }
$facts['signer'] = $subject
if ($signature.Status -ne 'Valid') { $failures.Add("signature status is $($signature.Status): $($signature.StatusMessage)") }
if ($subject -notmatch 'SignPath Foundation') { $failures.Add("signer subject '$subject' does not name SignPath Foundation") }
if ($signature.TimeStamperCertificate) {
    $facts['timestamp'] = $signature.TimeStamperCertificate.Subject
} else {
    $facts['timestamp'] = 'none'
    Write-Host '::warning title=verify-windows::The signature has no timestamp.'
}
if ($signature.SignerCertificate) {
    $chain = New-Object Security.Cryptography.X509Certificates.X509Chain
    [void]$chain.Build($signature.SignerCertificate)
    $index = 0
    foreach ($element in $chain.ChainElements) {
        Write-Host "chain[$index]: $($element.Certificate.Subject) (thumbprint $($element.Certificate.Thumbprint))"
        $index++
    }
    $chain.Dispose()
}
$unsignedStatus = (Get-AuthenticodeSignature -LiteralPath $Unsigned).Status
$facts['unsigned_status'] = "$unsignedStatus"

# Same sections.
$signedSections = Get-PeSection $Signed
$unsignedSections = Get-PeSection $Unsigned
$facts['sections'] = ($unsignedSections.Keys -join ',')
if (-not $unsignedSections.Contains('.dep-v0')) { $failures.Add('the unsigned build has no .dep-v0 section (cargo-auditable data)') }
if (($signedSections.Keys -join ',') -ne ($unsignedSections.Keys -join ',')) {
    $failures.Add("section list differs: signed [$($signedSections.Keys -join ',')] vs unsigned [$($unsignedSections.Keys -join ',')]")
} else {
    foreach ($name in $unsignedSections.Keys) {
        if ($signedSections[$name] -ne $unsignedSections[$name]) { $failures.Add("section $name differs between the signed and the unsigned file") }
    }
}
$facts['signed_sha256'] = (Get-FileHash -LiteralPath $Signed -Algorithm SHA256).Hash.ToLowerInvariant()
$facts['unsigned_sha256'] = (Get-FileHash -LiteralPath $Unsigned -Algorithm SHA256).Hash.ToLowerInvariant()

$summary = ($facts.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join '; '
Write-Host "::notice title=verify-windows::$summary"
foreach ($failure in $failures) { Write-Host "::error title=verify-windows::$failure" }
if ($failures.Count) { exit 1 }
exit 0
