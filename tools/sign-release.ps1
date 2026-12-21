#requires -Version 7.0
# Sign a verified copy of the Sideview distribution with an existing, publicly
# trusted code-signing identity. The current user must have permission to use it.
[CmdletBinding(SupportsShouldProcess, ConfirmImpact='High')]
param(
    [ValidatePattern('^[A-Fa-f0-9]{40}$')][string]$CertificateThumbprint,
    [uri]$TimestampUrl,
    [switch]$CheckOnly
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$source = Join-Path $root 'Sideview-Windows-x64.zip'
$expected = (Get-FileHash -LiteralPath (Join-Path $root 'Sideview.exe') -Algorithm SHA256).Hash
$stage = Join-Path $root ("target\sign-" + [guid]::NewGuid().ToString('N'))
$bundle = Join-Path $stage 'bundle'
Expand-Archive -LiteralPath $source -DestinationPath $bundle
$exe = Join-Path $bundle 'Sideview.exe'
if ((Get-FileHash -LiteralPath $exe).Hash -ne $expected) { throw "Package differs from the local build." }
if ((Get-AuthenticodeSignature -LiteralPath $exe).Status -ne 'NotSigned') { throw "Expected an unsigned build." }
foreach ($file in (Get-ChildItem -LiteralPath $bundle -Force -File -Recurse)) {
    if ($file.FullName -ne $exe -and $file.Extension -notin @('.txt','.html')) {
        throw "Unexpected file in package."
    }
}
Write-Output "Verified the input executable, SHA-256 $expected"
if ($CheckOnly) { return }
if (!$CertificateThumbprint -or !$TimestampUrl.IsAbsoluteUri -or $TimestampUrl.Scheme -notin @('http','https')) {
    throw 'Supply -CertificateThumbprint and the certificate provider -TimestampUrl.'
}
$certificate = Get-ChildItem -LiteralPath Cert:\CurrentUser\My -CodeSigningCert |
    Where-Object Thumbprint -eq $CertificateThumbprint | Select-Object -First 1
if (!$certificate -or !$certificate.HasPrivateKey -or $certificate.Subject -eq $certificate.Issuer -or !$certificate.Verify()) {
    throw 'A valid publicly trusted code-signing certificate with an accessible signing key is required.'
}
$tool = (Get-Command signtool.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (!$tool) {
    $tool = (Get-ChildItem -Path (Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Windows Kits\10\bin\*\x64\signtool.exe') |
        Sort-Object FullName -Descending | Select-Object -First 1).FullName
}
if (!$tool) { throw 'Install SignTool from the Windows SDK.' }
if (!$PSCmdlet.ShouldProcess("Sideview.exe ($expected)", "Sign as $($certificate.Subject) and timestamp via $TimestampUrl")) { return }
& $tool sign /s My /sha1 $CertificateThumbprint /fd SHA256 /tr $TimestampUrl.AbsoluteUri /td SHA256 /d Sideview $exe
if ($LASTEXITCODE) { throw "Signing failed with code $LASTEXITCODE." }
& $tool verify /pa /tw $exe
if ($LASTEXITCODE) { throw "Windows signature verification failed." }
$signature = Get-AuthenticodeSignature -LiteralPath $exe
if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate -or $signature.SignerCertificate.Thumbprint -ne $CertificateThumbprint) {
    throw 'The timestamp, signing identity or Windows trust check failed.'
}
$guide = Join-Path $bundle 'START HERE.txt'
$text = (Get-Content -Raw -LiteralPath $guide).Split("This build is unsigned.",[StringSplitOptions]::None)[0]
Set-Content -LiteralPath $guide -Value ($text + "Check the publisher on the Digital Signatures tab in file properties. If Windows blocks this build, keep protection enabled and report the message to the publisher.")
$zip = Join-Path $stage 'Sideview-Windows-x64-signed.zip'
Compress-Archive -Path (Join-Path $bundle '*') -DestinationPath $zip -CompressionLevel Optimal
Write-Output $zip
Get-FileHash -LiteralPath $zip -Algorithm SHA256
