# Exercise only the two backup helpers. No PnP calls, device access or elevation.
$ErrorActionPreference = 'Stop'
foreach ($driver in 'vdisplay', 'vgamepad') {
    $path = Join-Path $PSScriptRoot "rubylight-$driver\install-local.ps1"
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile($path, [ref]$null, [ref]$errors)
    if ($errors) { throw $errors }
    foreach ($name in 'Save-Packages', 'Restore-Packages') {
        $helper = $ast.Find({ param($node)
            $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name
        }, $true)
        . ([scriptblock]::Create($helper.Extent.Text))
    }
    function Invoke-Checked($exe, $arguments) {
        if ($arguments[0] -ne '/export-driver') { throw 'Unexpected operation' }
        if ($arguments[1] -eq $fail) { throw 'Export failed' }
        Set-Content -LiteralPath (Join-Path $arguments[2] 'driver.inf') -Value $arguments[1]
    }
    function Get-FileHash($LiteralPath) {
        if ($LiteralPath -like '*\INF\oem*.inf') { return @{ Hash = (Split-Path -Leaf $LiteralPath) } }
        @{ Hash = (Get-Content -LiteralPath $LiteralPath) }
    }
    function Add-Package($inf) { $restored.Add((Get-Content -LiteralPath $inf)) }
    $restored = [Collections.Generic.List[string]]::new()
    $backup = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
    try {
        $packages = 'oem1.inf', 'oem2.inf'
        $fail = 'oem2.inf'
        try {
            $saved = @(Save-Packages $packages $backup)
            throw 'Reached removal after a failed export'
        } catch { if ($_.Exception.Message -ne 'Export failed') { throw } }
        $fail = $null
        $saved = @(Save-Packages $packages $backup)
        Restore-Packages $saved
        if (($restored -join ',') -ne ($packages -join ',')) { throw 'Incomplete recovery' }
    } finally { Remove-Item -LiteralPath $backup -Force -Recurse }
}
