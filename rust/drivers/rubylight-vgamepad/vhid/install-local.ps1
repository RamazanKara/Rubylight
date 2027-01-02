# Installs, upgrades, or uninstalls Rubylight's user-mode HID minidriver (rubylight_vhid)
# in an elevated shell (intended for throw-away test VMs / local setup).
#
# Unlike rubylight_vgamepad, rubylight_vhid NEVER creates a persistent Root\ devnode:
# devices are created ephemerally per controller slot by Rubylight via SwDeviceCreate.
param(
    [switch]$Uninstall,
    [switch]$TrustDevCert,
    [string]$PackageDir = '',
    [string]$CertPath = ''
)

$ErrorActionPreference = 'Stop'
$vhidDir = $PSScriptRoot
$wsDir = Split-Path -Parent $vhidDir
$package = if ($PackageDir) { $PackageDir } else { Join-Path $wsDir 'target\vhid-package' }
$inf = Join-Path $package 'rubylight_vhid.inf'
$cer = if ($CertPath) { $CertPath } else { Join-Path $wsDir 'target\vhid-signing\rubylight-vhid-test.cer' }
$stateKey = 'HKLM:\SOFTWARE\Rubylight\VirtualHid'

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run install-local.ps1 from an elevated PowerShell prompt.'
}

function Remove-RubylightVhidDevices {
    $devices = Get-PnpDevice -PresentOnly:$false -ErrorAction SilentlyContinue | Where-Object {
        $_.InstanceId -like 'SWD\RubylightVhid\*'
    }
    foreach ($dev in $devices) {
        Write-Host "Removing device $($dev.InstanceId)..."
        & pnputil /remove-device $dev.InstanceId /subtree | Out-Null
    }
}

# Locale-independent lookup: never parse translated pnputil /enum-drivers text.
function Get-RubylightVhidPackages {
    Get-ChildItem "$env:SystemRoot\INF\oem*.inf" -ErrorAction SilentlyContinue | Where-Object {
        Select-String -LiteralPath $_.FullName -Pattern '^\s*CatalogFile\s*=\s*rubylight_vhid\.cat\s*$' -Quiet
    } | ForEach-Object Name
}

function Remove-RubylightVhidPackages {
    for ($attempt = 1; $attempt -le 2; $attempt++) {
        $oems = @(Get-RubylightVhidPackages | Select-Object -Unique)
        if ($oems.Count -eq 0) { return }
        $failed = @()
        foreach ($oem in $oems) {
            Write-Host "Deleting driver package $oem..."
            $out = & pnputil /delete-driver $oem /uninstall /force 2>&1
            if ($LASTEXITCODE -ne 0) {
                $failed += "$oem (exit $LASTEXITCODE): $(($out | Out-String).Trim())"
            }
        }
        if ($failed.Count -eq 0) { return }
        if ($attempt -eq 1) {
            Start-Sleep -Seconds 2
            Remove-RubylightVhidDevices
        } else {
            throw "Failed to delete driver package(s): $($failed -join '; ')"
        }
    }
}

function Remove-DevCertTrust {
    $recorded = Get-ItemProperty $stateKey -ErrorAction SilentlyContinue
    $thumbprint = if ($recorded) { $recorded.DevCertThumbprint } else { $null }
    foreach ($storeName in 'Root', 'TrustedPublisher') {
        $store = [System.Security.Cryptography.X509Certificates.X509Store]::new($storeName, 'LocalMachine')
        $store.Open('ReadWrite')
        try {
            $toRemove = @($store.Certificates | Where-Object {
                ($thumbprint -and $_.Thumbprint -eq $thumbprint) -or
                $_.Subject -like 'CN=Rubylight Virtual HID Test Signing*' -or
                $_.Subject -eq 'CN=Rubylight Virtual Gamepad Dev'
            })
            foreach ($c in $toRemove) { $store.Remove($c) }
        } finally {
            $store.Close()
        }
    }
    Remove-Item $stateKey -ErrorAction SilentlyContinue
}

if ($Uninstall) {
    Remove-RubylightVhidDevices
    Remove-RubylightVhidPackages
    Remove-DevCertTrust
    Write-Host 'Uninstalled rubylight_vhid, removed SWD\RubylightVhid\* devnodes and dev certificate.'
    exit 0
}

if (-not (Test-Path $inf)) {
    throw "Packaged INF not found: $inf. Run build-package.ps1 first."
}

if ($TrustDevCert) {
    if (-not (Test-Path $cer)) {
        throw "Dev certificate not found: $cer (pass -CertPath <path\to\rubylight-vhid-test.cer>)."
    }
    $cert = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new($cer)
    $public = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new($cert.RawData)
    foreach ($storeName in 'Root', 'TrustedPublisher') {
        $store = [System.Security.Cryptography.X509Certificates.X509Store]::new($storeName, 'LocalMachine')
        $store.Open('ReadWrite')
        try { $store.Add($public) } finally { $store.Close() }
    }
    if (-not (Test-Path $stateKey)) { New-Item $stateKey -Force | Out-Null }
    Set-ItemProperty $stateKey DevCertThumbprint $cert.Thumbprint
    Write-Host "Trusted dev certificate $($cert.Thumbprint) from $cer in LocalMachine\Root and TrustedPublisher."
}

Remove-RubylightVhidDevices
Remove-RubylightVhidPackages

Write-Host "Staging $inf into Windows Driver Store..."
& pnputil /add-driver $inf
if ($LASTEXITCODE -ne 0) { throw "pnputil /add-driver failed ($LASTEXITCODE)" }
Write-Host 'rubylight_vhid staged cleanly (no persistent Root\ devnodes created).'
