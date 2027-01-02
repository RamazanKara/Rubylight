# Builds, verifies (InfVerif /v), and packages rubylight_vhid into target\vhid-package\ as:
#   rubylight_vhid.dll   UMDF 2 mshidumdf HID minidriver
#   rubylight_vhid.inf   stamped from rubylight_vhid.inx
#   rubylight_vhid.cat   catalog built by Inf2Cat
#
# With -TestSign, signs the DLL and catalog with a self-signed Rubylight Dev certificate
# (kept in CurrentUser\My; install-local.ps1 trusts it in a throw-away test VM only).
# Release builds pass -Version <x.y.z.w> and omit -TestSign; CI signs with the release cert.
param(
    [switch]$Debug,
    [switch]$TestSign,
    [switch]$SkipBuild,
    [string]$Version = '',
    [string]$CertThumbprint = '',
    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'
$vhidDir = $PSScriptRoot
$wsDir = Split-Path -Parent $vhidDir
$package = if ($OutDir) { $OutDir } else { Join-Path $wsDir 'target\vhid-package' }
$profile = if ($Debug) { 'debug' } else { 'release' }

Push-Location $wsDir
try {
    if (-not $SkipBuild) {
        . (Join-Path $wsDir 'driver-env.ps1')
        $cargoArgs = @('build', '--locked', '-p', 'rubylight-vhid')
        if (-not $Debug) { $cargoArgs += '--release' }
        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    }

    $dll = Join-Path $wsDir "target\x86_64-pc-windows-msvc\$profile\rubylight_vhid.dll"
    if (-not (Test-Path $dll)) { throw "Built DLL not found: $dll" }

    # Reject /INTEGRITYCHECK (IMAGE_DLLCHARACTERISTICS_FORCE_INTEGRITY = 0x80): WUDFHost
    # refuses locally-signed UMDF DLLs when that flag is set.
    $bytes = [IO.File]::ReadAllBytes($dll)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    $dllChars = [BitConverter]::ToUInt16($bytes, $pe + 24 + 70)
    if ($dllChars -band 0x80) {
        throw "rubylight_vhid.dll has /INTEGRITYCHECK set (DllCharacteristics=0x$($dllChars.ToString('X4')))"
    }

    New-Item -ItemType Directory -Force -Path $package | Out-Null
    Copy-Item -Force $dll (Join-Path $package 'rubylight_vhid.dll')
    $inf = Join-Path $package 'rubylight_vhid.inf'
    Copy-Item -Force (Join-Path $vhidDir 'rubylight_vhid.inx') $inf

    $kitsRoot = 'C:\Program Files (x86)\Windows Kits\10'
    $stampinf = Get-ChildItem "$kitsRoot\bin\*\x64\stampinf.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $stampinf) { throw "stampinf.exe not found under $kitsRoot\bin" }

    $infverif = Get-ChildItem "$kitsRoot\Tools\*\x64\infverif.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $infverif) {
        $infverif = Get-ChildItem "$kitsRoot\Tools\x64\infverif.exe" -ErrorAction SilentlyContinue |
            Select-Object -First 1
    }
    if (-not $infverif) { throw "infverif.exe not found under $kitsRoot\Tools" }

    $inf2cat = Get-ChildItem "$kitsRoot\bin\*\x86\Inf2Cat.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $inf2cat) {
        $inf2cat = Get-ChildItem "$kitsRoot\bin\x86\Inf2Cat.exe" -ErrorAction SilentlyContinue |
            Select-Object -First 1
    }
    if (-not $inf2cat) { throw "Inf2Cat.exe not found under $kitsRoot\bin" }

    if (-not $Version) {
        $crate = (Select-String -LiteralPath (Join-Path $wsDir 'Cargo.toml') -Pattern '^version = "(\d+)\.(\d+)\.(\d+)"').Matches[0].Groups
        $build = [int]((Get-Date).ToUniversalTime() - [datetime]'2026-01-01').TotalHours
        $Version = "$($crate[1].Value).$($crate[2].Value).$($crate[3].Value).$build"
    }
    & $stampinf.FullName -f $inf -a amd64 -d '*' -v $Version -u 2.15.0
    if ($LASTEXITCODE -ne 0) { throw "stampinf failed ($LASTEXITCODE)" }
    if (-not ((Get-Content -LiteralPath $inf) -match '^\s*UmdfLibraryVersion\s*=\s*2\.15\.0\s*$')) {
        throw 'rubylight_vhid.inf was not stamped with UmdfLibraryVersion = 2.15.0'
    }

    & $infverif.FullName /v $inf
    if ($LASTEXITCODE -ne 0) { throw "infverif /v failed ($LASTEXITCODE)" }

    $osList = '10_VB_X64,10_CO_X64,10_NI_X64,10_GE_X64'
    & $inf2cat.FullName "/driver:$package" "/os:$osList" /uselocaltime
    if ($LASTEXITCODE -ne 0) { throw "Inf2Cat failed ($LASTEXITCODE)" }

    $cat = Join-Path $package 'rubylight_vhid.cat'
    if (-not (Test-Path $cat)) { throw "Inf2Cat did not create $cat" }

    if ($TestSign -or $CertThumbprint) {
        $signtool = Get-ChildItem "$kitsRoot\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1
        if (-not $signtool) { throw "signtool.exe not found under $kitsRoot\bin" }

        $cert = if ($CertThumbprint) {
            Get-ChildItem Cert:\CurrentUser\My\$CertThumbprint -ErrorAction Stop
        } else {
            $existing = Get-ChildItem Cert:\CurrentUser\My | Where-Object {
                $_.Subject -eq 'CN=Rubylight Virtual Gamepad Dev' -and
                $_.HasPrivateKey -and
                $_.NotAfter -gt (Get-Date).AddDays(7)
            } | Sort-Object NotAfter -Descending | Select-Object -First 1
            if ($existing) {
                $existing
            } else {
                New-SelfSignedCertificate `
                    -Type CodeSigningCert `
                    -Subject 'CN=Rubylight Virtual Gamepad Dev' `
                    -FriendlyName 'Rubylight Virtual Gamepad Dev' `
                    -CertStoreLocation Cert:\CurrentUser\My `
                    -NotAfter (Get-Date).AddYears(5)
            }
        }
        $cerPath = Join-Path $package 'rubylight_vhid_dev.cer'
        Export-Certificate -Cert $cert -FilePath $cerPath -Force | Out-Null
        foreach ($target in @((Join-Path $package 'rubylight_vhid.dll'), $cat)) {
            & $signtool.FullName sign /fd SHA256 /sha1 $cert.Thumbprint /s My $target
            if ($LASTEXITCODE -ne 0) { throw "signtool failed on $target ($LASTEXITCODE)" }
        }
    }

    Write-Host "Packaged rubylight_vhid in $package"
    Get-ChildItem $package | Format-Table Name, Length, LastWriteTime -AutoSize
} finally {
    Pop-Location
}
