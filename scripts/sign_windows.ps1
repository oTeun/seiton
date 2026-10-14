<#
.SYNOPSIS
  Code signing helpers for the Windows release (issue #17). Used by .github/workflows/release.yml.

.DESCRIPTION
  -Mode certificate  Signs the files with signtool and a code signing certificate, either
                     - a PFX file given base64-encoded in $env:WINDOWS_CERT_PFX (password in
                       $env:WINDOWS_CERT_PASSWORD), or
                     - a certificate already in the runner's Windows certificate store (for
                       example on a hardware token), picked by SHA-1 thumbprint in
                       $env:WINDOWS_CERT_THUMBPRINT.
                     Timestamps with the RFC 3161 server in $env:SIGN_TIMESTAMP_URL.
  -Mode verify       Checks each file with `signtool verify /pa` and fails unless the signature
                     is valid and timestamped.

  Azure Artifact Signing (formerly Trusted Signing) does not go through this script: the
  workflow uses azure/artifact-signing-action for it and then calls `-Mode verify`.

  See CONTRIBUTING.md, "Releases" > "Code signing".

.EXAMPLE
  pwsh scripts/sign_windows.ps1 -Mode verify -Files dist\seiton\seiton.exe
#>
param(
    [Parameter(Mandatory)]
    [ValidateSet('certificate', 'verify')]
    [string]$Mode,

    [Parameter(Mandatory)]
    [string[]]$Files
)

$ErrorActionPreference = 'Stop'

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
    $timestamp = if ($env:SIGN_TIMESTAMP_URL) { $env:SIGN_TIMESTAMP_URL } else { 'http://timestamp.digicert.com' }
    $common = @('sign', '/fd', 'SHA256', '/tr', $timestamp, '/td', 'SHA256',
        '/d', 'Seiton', '/du', 'https://github.com/oTeun/seiton')
    $pfx = $null
    try {
        if ($env:WINDOWS_CERT_PFX) {
            $pfx = Join-Path ($env:RUNNER_TEMP ?? [IO.Path]::GetTempPath()) "seiton-sign-$PID.pfx"
            [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WINDOWS_CERT_PFX.Trim()))
            $cert = @('/f', $pfx)
            if ($env:WINDOWS_CERT_PASSWORD) { $cert += @('/p', $env:WINDOWS_CERT_PASSWORD) }
        } elseif ($env:WINDOWS_CERT_THUMBPRINT) {
            # Current user store first, then the machine store (/sm).
            $thumb = $env:WINDOWS_CERT_THUMBPRINT -replace '\s', ''
            $cert = @('/sha1', $thumb)
            if (-not (Test-Path "Cert:\CurrentUser\My\$thumb")) { $cert += '/sm' }
        } else {
            throw "certificate signing needs WINDOWS_CERT_PFX or WINDOWS_CERT_THUMBPRINT"
        }

        # Timestamp servers fail now and then; retry a few times before giving up.
        for ($attempt = 1; ; $attempt++) {
            & $signtool @common @cert $Files
            if ($LASTEXITCODE -eq 0) { break }
            if ($attempt -ge 3) { throw "signtool sign failed (exit $LASTEXITCODE)" }
            Write-Host "signtool sign failed (exit $LASTEXITCODE), retrying in 10 s"
            Start-Sleep -Seconds 10
        }
    } finally {
        if ($pfx) { Remove-Item $pfx -Force -ErrorAction SilentlyContinue }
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
    "{0}: signed by {1}, timestamped by {2}" -f (Split-Path $file -Leaf), $sig.SignerCertificate.Subject,
        $sig.TimeStamperCertificate.Subject
}
