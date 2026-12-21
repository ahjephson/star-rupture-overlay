param([string]$ToolchainDirectory, [switch]$Offline)
. (Join-Path $PSScriptRoot 'Common.ps1')
Initialize-Toolchain $ToolchainDirectory
$previousTarget = $env:CARGO_TARGET_DIR
$scratch = New-LocalCargoTarget
Push-Location $script:ProjectRoot
try {
    if ($scratch) { $env:CARGO_TARGET_DIR = $scratch }
    & (Join-Path $PSScriptRoot 'Format.ps1') -Check
    & (Join-Path $PSScriptRoot 'Verify-Vendor.ps1')
    & (Join-Path $PSScriptRoot 'Test-ReleasePolicy.ps1')
    $locked = @('--locked'); if ($Offline) { $locked += '--offline' }
    Invoke-Cargo (@('clippy', '--workspace', '--all-targets') + $locked + @('--', '-D', 'warnings'))
    Invoke-Cargo (@('test', '--workspace', '--all-targets') + $locked)
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    if ($scratch) { Remove-LocalOutput $scratch }
    Pop-Location
}
