# Installs, upgrades, or uninstalls Rubylight's user-mode HID minidriver (rubylight_vhid)
# in an elevated shell (intended for throw-away test VMs / local setup).
#
# Unlike rubylight_vgamepad, rubylight_vhid NEVER creates a persistent Root\ devnode:
# devices are created ephemerally per controller slot by Rubylight via SwDeviceCreate.
param(
    [switch]$Uninstall,
    [switch]$TrustDevCert,
    [string]$PackageDir = ''
)

$ErrorActionPreference = 'Stop'
$vhidDir = $PSScriptRoot
$wsDir = Split-Path -Parent $vhidDir
$package = if ($PackageDir) { $PackageDir } else { Join-Path $wsDir 'target\vhid-package' }
$inf = Join-Path $package 'rubylight_vhid.inf'
$cer = Join-Path $package 'rubylight_vhid_dev.cer'

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run install-local.ps1 from an elevated PowerShell prompt.'
}

function Remove-RubylightVhidDevices {
    $devices = Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object {
        $_.InstanceId -like 'SWD\RubylightVhid\*'
    }
    foreach ($dev in $devices) {
        Write-Host "Removing device $($dev.InstanceId)..."
        & pnputil /remove-device $dev.InstanceId /subtree | Out-Null
    }
}

function Remove-RubylightVhidPackages {
    $out = & pnputil /enum-drivers
    $currentOem = $null
    $oems = @()
    foreach ($line in $out) {
        if ($line -match 'Published Name\s*:\s*(oem\d+\.inf)') {
            $currentOem = $Matches[1]
        } elseif ($currentOem -and $line -match 'Original Name\s*:\s*rubylight_vhid\.inf') {
            $oems += $currentOem
            $currentOem = $null
        }
    }
    foreach ($oem in ($oems | Select-Object -Unique)) {
        Write-Host "Deleting driver package $oem..."
        & pnputil /delete-driver $oem /uninstall /force | Out-Null
    }
}

if ($Uninstall) {
    Remove-RubylightVhidDevices
    Remove-RubylightVhidPackages
    Write-Host 'Uninstalled rubylight_vhid and cleaned SWD\RubylightVhid\* devnodes.'
    exit 0
}

if (-not (Test-Path $inf)) {
    throw "Packaged INF not found: $inf. Run build-package.ps1 first."
}

if ($TrustDevCert) {
    if (-not (Test-Path $cer)) { throw "Dev certificate not found: $cer" }
    Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
    Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null
    Write-Host "Trusted dev certificate from $cer in LocalMachine\Root and TrustedPublisher."
}

Remove-RubylightVhidDevices
Remove-RubylightVhidPackages

Write-Host "Staging $inf into Windows Driver Store..."
& pnputil /add-driver $inf
if ($LASTEXITCODE -ne 0) { throw "pnputil /add-driver failed ($LASTEXITCODE)" }
Write-Host 'rubylight_vhid staged cleanly (no persistent Root\ devnodes created).'
