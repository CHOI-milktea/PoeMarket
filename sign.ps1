# Signs the built exe with the release certificate. build.bat calls this.
#
# The certificate is the one whose thumbprint is SIGNER in src\update.rs - the
# same value the in-app updater checks, so a build signed here is exactly what
# the updater accepts. The private key stays in the Windows certificate store
# and never goes into the repository; without it nobody (including someone who
# takes over the GitHub account) can make a build the updater will install.
#
# No such certificate on this machine (e.g. someone else building from source):
# the exe is left unsigned, which runs fine but cannot be shipped as an update.
#
# Make a certificate once, then put its thumbprint into SIGNER in src\update.rs:
#   $c = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=PoeMarket" `
#        -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddYears(10)
#   $c.Thumbprint
param(
    [string]$Exe = "dist\PoeMarket\PoeMarket.exe"
)

$ErrorActionPreference = "Stop"
$src = Join-Path $PSScriptRoot "src\update.rs"

$m = Select-String -LiteralPath $src -Pattern 'const SIGNER: &str = "([0-9A-Fa-f]{40})"' | Select-Object -First 1
if (-not $m) {
    Write-Host "SIGNER not found in $src."
    exit 1
}
$thumb = $m.Matches[0].Groups[1].Value.ToUpper()

$cert = Get-ChildItem Cert:\CurrentUser\My, Cert:\LocalMachine\My -ErrorAction SilentlyContinue |
        Where-Object { $_.Thumbprint -eq $thumb -and $_.HasPrivateKey } | Select-Object -First 1
if (-not $cert) {
    Write-Host "No signing certificate $thumb on this machine - left unsigned."
    Write-Host "(An unsigned build runs, but the updater will not install it.)"
    exit 0
}

# The timestamp keeps the signature valid after the certificate expires.
try {
    $r = Set-AuthenticodeSignature -FilePath $Exe -Certificate $cert `
         -TimestampServer "http://timestamp.digicert.com"
} catch {
    Write-Host "Timestamp server unreachable, signing without one."
    $r = Set-AuthenticodeSignature -FilePath $Exe -Certificate $cert
}

# A self-signed root reports UnknownError/NotTrusted even though the signature is
# intact; what matters is that it is signed (not NotSigned/HashMismatch) by us.
$s = Get-AuthenticodeSignature -FilePath $Exe
$signer = if ($s.SignerCertificate) { $s.SignerCertificate.Thumbprint.ToUpper() } else { "" }
if ($s.Status -eq "NotSigned" -or $s.Status -eq "HashMismatch" -or $signer -ne $thumb) {
    Write-Host "Signing failed: status $($s.Status), signer $signer"
    exit 1
}
Write-Host "Signed by $($cert.Subject) ($thumb)"
exit 0
