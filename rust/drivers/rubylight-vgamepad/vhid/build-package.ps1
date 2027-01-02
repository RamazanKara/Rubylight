# Builds, verifies (InfVerif /v), and packages rubylight_vhid into target\vhid-package\ as:
#   rubylight_vhid.dll   UMDF 2 mshidumdf HID minidriver
#   rubylight_vhid.inf   stamped from rubylight_vhid.inx
#   rubylight_vhid.cat   catalog built by Inf2Cat
#
# With -TestSign, generates an in-memory self-signed code-signing certificate written only to
# target\vhid-signing\ (never imported into any store, never placed inside the package folder),
# signs rubylight_vhid.dll BEFORE Inf2Cat so the catalog hashes the signed binary, and then
# signs rubylight_vhid.cat. Release builds pass -Version <x.y.z.w> and omit -TestSign.
param(
    [switch]$Debug,
    [switch]$TestSign,
    [switch]$NewTestCertificate,
    [switch]$SkipBuild,
    [string]$Version = '',
    [string]$CertThumbprint = '',
    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'
$vhidDir = $PSScriptRoot
$wsDir = Split-Path -Parent $vhidDir
$package = if ($OutDir) { if ([IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { [IO.Path]::GetFullPath((Join-Path (Get-Location).ProviderPath $OutDir)) } } else { Join-Path $wsDir 'target\vhid-package' }
$signing = Join-Path $wsDir 'target\vhid-signing'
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

    $dllSrc = Join-Path $wsDir "target\x86_64-pc-windows-msvc\$profile\rubylight_vhid.dll"
    if (-not (Test-Path $dllSrc)) { throw "Built DLL not found: $dllSrc" }

    # Reject /INTEGRITYCHECK (IMAGE_DLLCHARACTERISTICS_FORCE_INTEGRITY = 0x80): WUDFHost
    # refuses locally-signed UMDF DLLs when that flag is set.
    $bytes = [IO.File]::ReadAllBytes($dllSrc)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    $dllChars = [BitConverter]::ToUInt16($bytes, $pe + 24 + 70)
    if ($dllChars -band 0x80) {
        throw "rubylight_vhid.dll has /INTEGRITYCHECK set (DllCharacteristics=0x$($dllChars.ToString('X4')))"
    }

    # Always build into a clean package directory containing ONLY .dll, .inf, .cat.
    if (Test-Path $package) { Remove-Item -Recurse -Force $package }
    New-Item -ItemType Directory -Force -Path $package | Out-Null
    $dllPkg = Join-Path $package 'rubylight_vhid.dll'
    $inf = Join-Path $package 'rubylight_vhid.inf'
    Copy-Item -Force $dllSrc $dllPkg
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

    $signtool = $null
    $pfx = Join-Path $signing 'rubylight-vhid-test.pfx'
    $cer = Join-Path $signing 'rubylight-vhid-test.cer'
    $secret = Join-Path $signing 'rubylight-vhid-test.password'
    $password = $null
    $expectedThumbprint = $null

    if ($TestSign -or $CertThumbprint) {
        $signtool = Get-ChildItem "$kitsRoot\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1
        if (-not $signtool) { throw "signtool.exe not found under $kitsRoot\bin" }

        if ($CertThumbprint) {
            $expectedThumbprint = $CertThumbprint
            # Sign DLL BEFORE Inf2Cat so the catalog hashes the signed binary.
            & $signtool.FullName sign /q /fd SHA256 /sha1 $CertThumbprint /s My $dllPkg
            if ($LASTEXITCODE -ne 0) { throw "signtool failed on $dllPkg ($LASTEXITCODE)" }
        } else {
            if ($NewTestCertificate -and (Test-Path $pfx)) {
                $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
                foreach ($old in $pfx, $cer, $secret) {
                    if (Test-Path $old) { Rename-Item -LiteralPath $old -NewName "$(Split-Path -Leaf $old).$stamp" }
                }
            }
            if (-not (Test-Path $pfx)) {
                New-Item -ItemType Directory -Force $signing | Out-Null
                $rsa = [System.Security.Cryptography.RSA]::Create(2048)
                $request = [System.Security.Cryptography.X509Certificates.CertificateRequest]::new(
                    'CN=Rubylight Virtual HID Test Signing (not trusted)', $rsa,
                    [System.Security.Cryptography.HashAlgorithmName]::SHA256,
                    [System.Security.Cryptography.RSASignaturePadding]::Pkcs1)
                $request.CertificateExtensions.Add(
                    [System.Security.Cryptography.X509Certificates.X509KeyUsageExtension]::new(
                        [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]::DigitalSignature, $true))
                $codeSigning = [System.Security.Cryptography.OidCollection]::new()
                $codeSigning.Add([System.Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.3')) | Out-Null
                $request.CertificateExtensions.Add(
                    [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]::new($codeSigning, $false))
                $request.CertificateExtensions.Add(
                    [System.Security.Cryptography.X509Certificates.X509SubjectKeyIdentifierExtension]::new($request.PublicKey, $false))
                $now = [DateTimeOffset]::UtcNow
                $cert = $request.CreateSelfSigned($now.AddDays(-1), $now.AddDays(90))
                $pwBytes = New-Object byte[] 24
                $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
                try { $rng.GetBytes($pwBytes) } finally { $rng.Dispose() }
                $password = [Convert]::ToBase64String($pwBytes)
                [IO.File]::WriteAllBytes($pfx, $cert.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Pfx, $password))
                [IO.File]::WriteAllBytes($cer, $cert.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Cert))
                Set-Content -LiteralPath $secret -Value $password -NoNewline
                Write-Host "Created test certificate $($cert.Thumbprint) in $signing (not imported anywhere)"
            }
            $password = Get-Content -LiteralPath $secret -Raw
            $expectedThumbprint = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new($cer).Thumbprint
            # Sign DLL BEFORE Inf2Cat so the catalog hashes the signed binary.
            & $signtool.FullName sign /q /fd SHA256 /f $pfx /p $password $dllPkg
            if ($LASTEXITCODE -ne 0) { throw "signtool failed on $dllPkg ($LASTEXITCODE)" }
        }
    }

    $osList = '10_VB_X64,10_CO_X64,10_NI_X64,10_GE_X64'
    & $inf2cat.FullName "/driver:$package" "/os:$osList" /uselocaltime
    if ($LASTEXITCODE -ne 0) { throw "Inf2Cat failed ($LASTEXITCODE)" }

    $cat = Join-Path $package 'rubylight_vhid.cat'
    if (-not (Test-Path $cat)) { throw "Inf2Cat did not create $cat" }

    if ($TestSign -or $CertThumbprint) {
        if ($CertThumbprint) {
            & $signtool.FullName sign /q /fd SHA256 /sha1 $CertThumbprint /s My $cat
        } else {
            & $signtool.FullName sign /q /fd SHA256 /f $pfx /p $password $cat
        }
        if ($LASTEXITCODE -ne 0) { throw "signtool failed on $cat ($LASTEXITCODE)" }
        foreach ($file in 'rubylight_vhid.dll', 'rubylight_vhid.cat') {
            $full = Join-Path $package $file
            $sig = $null
            try {
                $sig = Get-AuthenticodeSignature -LiteralPath $full -ErrorAction Stop
            } catch {
                $sig = $null
            }
            if ($sig) {
                if (-not $sig.SignerCertificate -or $sig.SignerCertificate.Thumbprint -ne $expectedThumbprint) {
                    throw "$file is not signed by $expectedThumbprint"
                }
                if ($sig.Status -eq 'HashMismatch' -or $sig.Status -eq 'NotSigned') {
                    throw "$file signature is invalid: $($sig.StatusMessage)"
                }
            } else {
                $prevEap = $ErrorActionPreference
                $ErrorActionPreference = 'Continue'
                try {
                    $vout = (& $signtool.FullName verify /pa /v $full 2>&1 | Out-String)
                } finally {
                    $ErrorActionPreference = $prevEap
                }
                if ($vout -notmatch [regex]::Escape($expectedThumbprint)) {
                    throw "$file is not signed by $expectedThumbprint (signtool verify output:`n$vout)"
                }
                if ($vout -match '0x80096010|0x800B0100|No signature found') {
                    throw "$file signature hash invalid (signtool verify output:`n$vout)"
                }
            }
        }
    }

    Write-Host "Packaged rubylight_vhid in $package"
    Get-ChildItem $package | Format-Table Name, Length, LastWriteTime -AutoSize
} finally {
    Pop-Location
}
