<#
.SYNOPSIS
  Tests for `sign_windows.ps1 -Mode detect`, the step that decides whether a release ships
  signed (#17). Plain PowerShell, no Pester needed: `pwsh scripts/sign_windows.tests.ps1`.
  Exits non-zero when a case fails. The release workflow runs it before "Signing mode".
#>
$ErrorActionPreference = 'Stop'

$script = Join-Path $PSScriptRoot 'sign_windows.ps1'
$settings = @('AZURE_TENANT_ID', 'AZURE_CLIENT_ID', 'AZURE_CLIENT_SECRET',
    'ARTIFACT_SIGNING_ENDPOINT', 'ARTIFACT_SIGNING_ACCOUNT', 'ARTIFACT_SIGNING_PROFILE',
    'WINDOWS_CERT_PFX', 'WINDOWS_CERT_THUMBPRINT', 'GITHUB_ENV')
$azure = $settings[0..5]

# Runs detect with exactly the given settings set and returns the SIGN_MODE it wrote, the
# lines it printed, or the error it threw.
function Invoke-Detect([string[]]$Set) {
    $saved = @{}
    foreach ($name in $settings) {
        $saved[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name, $null)
    }
    $envFile = New-TemporaryFile
    try {
        foreach ($name in $Set) { [Environment]::SetEnvironmentVariable($name, 'x') }
        $env:GITHUB_ENV = $envFile.FullName
        try {
            $output = & $script -Mode detect 6>&1 | ForEach-Object { "$_" }
        } catch {
            return @{ Error = "$_" }
        }
        $mode = (Get-Content $envFile | Select-String '^SIGN_MODE=(.*)$').Matches.Groups[1].Value
        return @{ Mode = $mode; Output = $output -join "`n" }
    } finally {
        Remove-Item $envFile -ErrorAction SilentlyContinue
        foreach ($name in $settings) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    }
}

$failures = 0
function Assert-Case([string]$Name, [string[]]$Set, [string]$Mode, [string]$ErrorLike, [string]$OutputLike) {
    $result = Invoke-Detect $Set
    $problem = if ($ErrorLike) {
        if (-not $result.Error) { "expected an error like '$ErrorLike', got mode '$($result.Mode)'" }
        elseif ($result.Error -notlike $ErrorLike) { "expected an error like '$ErrorLike', got '$($result.Error)'" }
    } elseif ($result.Error) {
        "unexpected error: $($result.Error)"
    } elseif ($result.Mode -ne $Mode) {
        "expected mode '$Mode', got '$($result.Mode)'"
    } elseif ($OutputLike -and $result.Output -notlike $OutputLike) {
        "expected output like '$OutputLike', got '$($result.Output)'"
    }
    if ($problem) {
        Write-Host "FAIL $Name`: $problem"
        $script:failures++
    } else {
        Write-Host "ok   $Name"
    }
}

Assert-Case 'nothing configured ships unsigned with a warning' @() -Mode none -OutputLike '*::warning title=Unsigned release::*'
Assert-Case 'all Azure settings sign with Azure' $azure -Mode azure
foreach ($name in $azure) {
    Assert-Case "Azure without $name fails" ($azure | Where-Object { $_ -ne $name }) -ErrorLike "*partly configured, missing: $name"
}
Assert-Case 'one Azure setting fails' @('AZURE_TENANT_ID') -ErrorLike '*partly configured*'
Assert-Case 'PFX signs with the certificate' @('WINDOWS_CERT_PFX') -Mode certificate
Assert-Case 'thumbprint signs with the certificate' @('WINDOWS_CERT_THUMBPRINT') -Mode certificate
Assert-Case 'PFX and thumbprint together fail' @('WINDOWS_CERT_PFX', 'WINDOWS_CERT_THUMBPRINT') -ErrorLike '*both WINDOWS_CERT_PFX and WINDOWS_CERT_THUMBPRINT*'
Assert-Case 'Azure wins over a certificate' ($azure + 'WINDOWS_CERT_PFX') -Mode azure -OutputLike '*ignoring the certificate settings*'
Assert-Case 'partial Azure fails even with a certificate' @('AZURE_CLIENT_ID', 'WINDOWS_CERT_THUMBPRINT') -ErrorLike '*partly configured*'

if ($failures) { throw "$failures signing mode case(s) failed" }
Write-Host 'all signing mode cases passed'
