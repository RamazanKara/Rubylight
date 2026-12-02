# Scoped administrator steps for isolated virtual-display driver and encoder throughput benchmarks
# (rust/release/vdd_bench.py). rust/release/elevation.ps1 installs this script as
# C:\ProgramData\ButterpolloRelease\vdd-bench-elevated.ps1, where only administrators and SYSTEM
# can edit it, and the ButterpolloReleaseElevated task dispatches to it from elevated-task.ps1.
#
# Strictly allowlisted actions under C:\src\butterpollo-release\vdd-bench only:
#   - install-driver : runs staged install-local.ps1 in native Windows PowerShell 5.1 on
#                      C:\src\butterpollo-release\vdd-bench\driver
#   - start-host     : starts C:\src\butterpollo-release\vdd-bench\host\butterpollo.exe as SYSTEM
#                      in Session 1 via C:\ProgramData\ButterpolloRelease\system_launch.exe
#   - stop-host      : ends/deletes the one-shot RubylightVddBenchHost task and stops any process
#                      running from C:\src\butterpollo-release\vdd-bench\host\
#
# -DryRun validates requests without executing anything.
param(
    [string] $Dir = 'C:\src\butterpollo-release\vdd-bench',
    [switch] $DryRun
)
$ErrorActionPreference = 'Continue'
$taskName = 'RubylightVddBenchHost'
$driverDir = Join-Path $Dir 'driver'
$hostDir = Join-Path $Dir 'host'
$launcher = 'C:\ProgramData\ButterpolloRelease\system_launch.exe'
$requestFile = Join-Path $Dir 'request.json'
$resultFile = Join-Path $Dir 'result.json'

function Assert-NoLink([string[]] $paths) {
    foreach ($path in $paths) {
        $item = Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
        if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "$path is a link or junction; refusing it"
        }
    }
}

Assert-NoLink $Dir, $requestFile, $resultFile, $driverDir, $hostDir
$request = Get-Content -LiteralPath $requestFile -Raw | ConvertFrom-Json
# Spend once read so a request can never replay.
Remove-Item -LiteralPath $requestFile -Force

$plain = '[^\s"''&|<>^%;$`()\x00-\x1f]'
$last = '[^\s"''&|<>^%;$`()\\\x00-\x1f]'
$hostExe = Join-Path $hostDir 'butterpollo.exe'
$hostCmdRe = '^' + [regex]::Escape("$launcher $hostExe") + "( $plain*$last)*\z"

$results = @()
foreach ($step in $request.steps) {
    $action = [string]$step.action
    switch ($action) {
        'install-driver' {
            $required = @(
                'rubylight_vdisplay.inf',
                'rubylight_vdisplay.dll',
                'rubylight_vdisplay.cat',
                'install-local.ps1'
            )
            $missing = @()
            foreach ($name in $required) {
                $p = Join-Path $driverDir $name
                Assert-NoLink @($p)
                if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { $missing += $name }
            }
            if ($missing.Count -gt 0) {
                $results += [pscustomobject]@{
                    exit   = 2
                    output = "missing driver files in ${driverDir}: $($missing -join ', ')"
                }
                continue
            }
            if ($DryRun) {
                $results += [pscustomobject]@{ exit = 0; output = "would install $driverDir" }
                continue
            }
            try {
                $out = & (Join-Path $driverDir 'install-local.ps1') -Package $driverDir 2>&1 | Out-String
                $code = $LASTEXITCODE
                $enum = & pnputil /enum-devices /deviceid 'Root\RubylightVDisplay' /drivers 2>&1 | Out-String
                $results += [pscustomobject]@{
                    exit   = $(if ($null -eq $code) { 0 } else { [int]$code })
                    output = ($out + "`n" + $enum).Trim()
                }
            } catch {
                $results += [pscustomobject]@{ exit = 1; output = "install-driver failed: $_" }
            }
        }
        'start-host' {
            Assert-NoLink @($hostExe)
            if (-not (Test-Path -LiteralPath $launcher -PathType Leaf)) {
                $results += [pscustomobject]@{ exit = 2; output = "missing launcher $launcher" }
                continue
            }
            if (-not (Test-Path -LiteralPath $hostExe -PathType Leaf)) {
                $results += [pscustomobject]@{ exit = 2; output = "missing staged host $hostExe" }
                continue
            }
            $hostArgs = @($step.args | ForEach-Object { [string]$_ })
            $tr = ("$launcher $hostExe " + ($hostArgs -join ' ')).Trim()
            if ($tr -cnotmatch $hostCmdRe) {
                $results += [pscustomobject]@{ exit = 99; output = "refused host command: $tr" }
                continue
            }
            if ($DryRun) {
                $results += [pscustomobject]@{ exit = 0; output = "would run SYSTEM task $taskName`: $tr" }
                continue
            }
            $o1 = & schtasks.exe /Create /TN $taskName /TR $tr /SC ONCE /ST 23:59 /RU SYSTEM /RL HIGHEST /F 2>&1 | Out-String
            $c1 = $LASTEXITCODE
            if ($c1 -ne 0) {
                $results += [pscustomobject]@{ exit = $c1; output = $o1.Trim() }
                continue
            }
            $o2 = & schtasks.exe /Run /TN $taskName 2>&1 | Out-String
            $c2 = $LASTEXITCODE
            $results += [pscustomobject]@{ exit = $c2; output = ($o1 + "`n" + $o2).Trim() }
        }
        'stop-host' {
            if ($DryRun) {
                $results += [pscustomobject]@{ exit = 0; output = "would stop $taskName and $hostDir processes" }
                continue
            }
            $notes = @()
            $null = & schtasks.exe /End /TN $taskName 2>&1
            $null = & schtasks.exe /Delete /TN $taskName /F 2>&1
            foreach ($p in Get-CimInstance Win32_Process) {
                if ($p.ExecutablePath -and $p.ExecutablePath.StartsWith($hostDir + '\', [StringComparison]::OrdinalIgnoreCase)) {
                    Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
                    $notes += "killed $($p.Name)($($p.ProcessId))"
                }
            }
            $results += [pscustomobject]@{ exit = 0; output = ($notes -join ', ') }
        }
        default {
            $results += [pscustomobject]@{ exit = 99; output = "refused action: $action" }
        }
    }
}

Assert-NoLink @($resultFile)
[pscustomobject]@{ id = $request.id; results = $results } |
    ConvertTo-Json -Depth 4 |
    Set-Content -LiteralPath $resultFile -Encoding utf8
