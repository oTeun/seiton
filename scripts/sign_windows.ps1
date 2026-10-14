<#
.SYNOPSIS
  Code signing helpers for the Windows release (issue #17). Used by .github/workflows/release.yml.

.DESCRIPTION
  -Mode detect       Picks the signing method from the configured secrets and variables and
                     writes SIGN_MODE (azure, certificate or none) to $env:GITHUB_ENV:
                     - azure when all six Azure Artifact Signing settings are set (fails when
                       only some are),
                     - certificate when exactly one of WINDOWS_CERT_PFX and
                       WINDOWS_CERT_THUMBPRINT is set (fails when both are),
                     - none otherwise, with an "Unsigned release" warning annotation.
                     Covered by scripts/sign_windows.tests.ps1.
  -Mode certificate  Signs the files with signtool and a code signing certificate, either
                     - a PFX file given base64-encoded in $env:WINDOWS_CERT_PFX (password in
                       $env:WINDOWS_CERT_PASSWORD), imported into the current user's
                       certificate store for the duration of the signing, or
                     - a certificate already in the runner's Windows certificate store (for
                       example on a hardware token), picked by SHA-1 thumbprint in
                       $env:WINDOWS_CERT_THUMBPRINT.
                     Timestamps with the RFC 3161 server in $env:SIGN_TIMESTAMP_URL.
  -Mode verify       Checks each file with `signtool verify /pa` and fails unless the signature
                     is valid and timestamped, and, when $env:SIGN_EXPECTED_SIGNER is set,
                     signed by a certificate with that common name.

  Azure Artifact Signing (formerly Trusted Signing) does not go through this script: the
  workflow uses azure/artifact-signing-action for it and then calls `-Mode verify`.

  See CONTRIBUTING.md, "Releases" > "Code signing".

.EXAMPLE
  pwsh scripts/sign_windows.ps1 -Mode verify -Files dist\seiton\seiton.exe
#>
param(
    [Parameter(Mandatory)]
    [ValidateSet('detect', 'certificate', 'verify')]
    [string]$Mode,

    [string[]]$Files
)

$ErrorActionPreference = 'Stop'

$AzureSettings = @('AZURE_TENANT_ID', 'AZURE_CLIENT_ID', 'AZURE_CLIENT_SECRET',
    'ARTIFACT_SIGNING_ENDPOINT', 'ARTIFACT_SIGNING_ACCOUNT', 'ARTIFACT_SIGNING_PROFILE')

function Get-SignMode {
    $missing = @($AzureSettings | Where-Object { -not [Environment]::GetEnvironmentVariable($_) })
    $pfx = [bool]$env:WINDOWS_CERT_PFX
    $thumbprint = [bool]$env:WINDOWS_CERT_THUMBPRINT
    if ($missing.Count -lt $AzureSettings.Count -and $missing.Count -gt 0) {
        # Half a setup is a mistake, not a choice: do not quietly ship unsigned.
        throw "Azure Artifact Signing is partly configured, missing: $($missing -join ', ')"
    }
    if ($pfx -and $thumbprint) {
        throw "both WINDOWS_CERT_PFX and WINDOWS_CERT_THUMBPRINT are set: remove the one that should not be used"
    }
    if ($missing.Count -eq 0) {
        if ($pfx -or $thumbprint) { Write-Host "Azure Artifact Signing is configured, ignoring the certificate settings" }
        return 'azure'
    }
    if ($pfx -or $thumbprint) { return 'certificate' }
    return 'none'
}

if ($Mode -eq 'detect') {
    $signMode = Get-SignMode
    if ($signMode -eq 'none') {
        "::warning title=Unsigned release::No code signing secrets are configured, so seiton.exe and the installer are NOT signed and Windows SmartScreen will warn on install. See CONTRIBUTING.md, Releases > Code signing."
    }
    if ($env:GITHUB_ENV) { "SIGN_MODE=$signMode" >> $env:GITHUB_ENV }
    Write-Host "Signing mode: $signMode"
    exit 0
}

if (-not $Files) { throw "-Mode $Mode needs -Files" }

# signtool.exe ships with the Windows SDK, which the runner already needs for gpui's fxc.exe.
function Find-SignTool {
    $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    $tool = Get-ChildItem $kits -Filter signtool.exe -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.Directory.Name -eq 'x64' -and $_.Directory.Parent.Name -match '^\d+(\.\d+)+$' } |
        Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
        Select-Object -First 1
    if (-not $tool) { throw "signtool.exe not found: install the Windows 10/11 SDK on the runner" }
    return $tool.FullName
}

$signtool = Find-SignTool
foreach ($file in $Files) {
    if (-not (Test-Path $file)) { throw "file to sign or verify not found: $file" }
}

if ($Mode -eq 'certificate') {
    if ($env:WINDOWS_CERT_PFX -and $env:WINDOWS_CERT_THUMBPRINT) {
        throw "both WINDOWS_CERT_PFX and WINDOWS_CERT_THUMBPRINT are set: remove the one that should not be used"
    }
    $timestamp = if ($env:SIGN_TIMESTAMP_URL) { $env:SIGN_TIMESTAMP_URL } else { 'http://timestamp.digicert.com' }
    $common = @('sign', '/fd', 'SHA256', '/tr', $timestamp, '/td', 'SHA256',
        '/d', 'Seiton', '/du', 'https://github.com/oTeun/seiton')
    $imported = $null
    try {
        if ($env:WINDOWS_CERT_PFX) {
            # Import the PFX into the current user's store straight from memory, so neither the
            # file nor its password ever reaches the disk or signtool's command line.
            $flags = [Security.Cryptography.X509Certificates.X509KeyStorageFlags]'UserKeySet, PersistKeySet'
            $pfx = [Security.Cryptography.X509Certificates.X509Certificate2]::new(
                [Convert]::FromBase64String($env:WINDOWS_CERT_PFX.Trim()), "$env:WINDOWS_CERT_PASSWORD", $flags)
            $thumb = $pfx.Thumbprint
            if (-not (Test-Path "Cert:\CurrentUser\My\$thumb")) {
                $store = [Security.Cryptography.X509Certificates.X509Store]::new('My', 'CurrentUser')
                $store.Open('ReadWrite')
                try { $store.Add($pfx) } finally { $store.Close() }
                $imported = "Cert:\CurrentUser\My\$thumb"
            }
            $cert = @('/sha1', $thumb)
        } elseif ($env:WINDOWS_CERT_THUMBPRINT) {
            # Current user store first, then the machine store (/sm).
            $thumb = $env:WINDOWS_CERT_THUMBPRINT -replace '\s', ''
            $cert = @('/sha1', $thumb)
            if (-not (Test-Path "Cert:\CurrentUser\My\$thumb")) { $cert += '/sm' }
        } else {
            throw "certificate signing needs WINDOWS_CERT_PFX or WINDOWS_CERT_THUMBPRINT"
        }

        # Timestamp servers fail now and then, so retry those. Anything else (no certificate,
        # a token that refuses) fails at once: retrying a hardware token can lock it.
        for ($attempt = 1; ; $attempt++) {
            & $signtool @common @cert $Files 2>&1 | Tee-Object -Variable output
            $code = $LASTEXITCODE
            if ($code -eq 0) { break }
            if (($output -join "`n") -notmatch 'timestamp') { throw "signtool sign failed (exit $code)" }
            if ($attempt -ge 3) { throw "signtool sign failed to timestamp $attempt times (exit $code)" }
            Write-Host "timestamping failed (exit $code), retrying in 10 s"
            Start-Sleep -Seconds 10
        }
    } finally {
        # Removes the certificate and its private key again; one that was already there stays.
        if ($imported) { Remove-Item $imported -DeleteKey -ErrorAction SilentlyContinue }
    }
    exit 0
}

# verify
foreach ($file in $Files) {
    & $signtool verify /pa /v $file
    if ($LASTEXITCODE -ne 0) { throw "signature check failed for $file" }
    $sig = Get-AuthenticodeSignature $file
    if ($sig.Status -ne 'Valid') { throw "signature of $file is $($sig.Status): $($sig.StatusMessage)" }
    if (-not $sig.TimeStamperCertificate) { throw "signature of $file has no timestamp" }
    # /pa accepts any publicly trusted signer; this pins it to ours.
    $signer = $sig.SignerCertificate.GetNameInfo('SimpleName', $false)
    if ($env:SIGN_EXPECTED_SIGNER -and $signer -ne $env:SIGN_EXPECTED_SIGNER) {
        throw "$file is signed by '$signer', expected '$env:SIGN_EXPECTED_SIGNER'"
    }
    "{0}: signed by {1}, timestamped by {2}" -f (Split-Path $file -Leaf), $sig.SignerCertificate.Subject,
        $sig.TimeStamperCertificate.Subject
}
