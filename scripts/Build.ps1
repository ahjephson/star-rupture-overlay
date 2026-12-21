param(
    [string]$ToolchainDirectory,
    [switch]$Offline,
    [string]$OutputDirectory,
    [ValidateSet('Minor', 'Patch', 'Major')][string]$VersionIncrement = 'Minor'
)
. (Join-Path $PSScriptRoot 'Common.ps1')
. (Join-Path $PSScriptRoot 'Version.ps1')
. (Join-Path $PSScriptRoot 'TestBuildRetention.ps1')
Initialize-Toolchain $ToolchainDirectory
$managed = !$OutputDirectory -and !$env:OVERLAY_RELEASE_TAG
$managedRoot = Join-Path $script:ProjectRoot 'local/test-builds'
$output = if ($managed) {
    Join-Path $managedRoot ('test-' + [guid]::NewGuid().ToString('N'))
} else {
    Get-ProjectOutputPath ($OutputDirectory ? $OutputDirectory : 'dist')
}
# Explicit build outputs are retained for packaging or other callers.
if ((Test-Path -LiteralPath $output) -and @(Get-ChildItem -LiteralPath $output -Force).Count) {
    throw 'Build output must be empty. Choose a new OutputDirectory; deploy separately.'
}
$previousVersion = $env:OVERLAY_APP_VERSION
$previousTarget = $env:CARGO_TARGET_DIR
$scratch = $null
$lock = $null
$created = $false
$built = $false
Push-Location $script:ProjectRoot
try {
    if ($managed) {
        $lockPath = Join-Path $managedRoot 'build.lock'
        Assert-LocalOutputPath $lockPath
        New-Item -ItemType Directory -Force -Path $managedRoot | Out-Null
        try {
            $lock = [IO.File]::Open($lockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        } catch [IO.IOException] {
            throw "Could not acquire the managed test build lock at $lockPath. $_"
        }
    }
    $scratch = New-LocalCargoTarget
    if ($scratch) { $env:CARGO_TARGET_DIR = $scratch }
    $revision = git rev-parse HEAD
    if ($LASTEXITCODE -ne 0) { throw 'A Git checkout is required for release provenance.' }
    $version = Get-OverlayVersion -VersionIncrement $VersionIncrement -ReleaseTag $env:OVERLAY_RELEASE_TAG
    $env:OVERLAY_APP_VERSION = $version
    Write-Output "Building overlay $version from $revision."
    & (Join-Path $PSScriptRoot 'Test.ps1') -Offline:$Offline
    $locked = @('--locked'); if ($Offline) { $locked += '--offline' }
    Invoke-Cargo (@('build', '--release', '--target', 'x86_64-pc-windows-msvc', '-p', 'starrupture-overlay') + $locked)
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $script:ProjectRoot 'target' }
    $exe = Join-Path $target 'x86_64-pc-windows-msvc/release/starrupture-overlay.exe'
    New-Item -ItemType Directory -Force -Path $output | Out-Null
    $created = $true
    Copy-Item -LiteralPath $exe -Destination $output
    foreach ($name in @('LICENSE', 'THIRD-PARTY-NOTICES.md')) {
        Copy-Item -LiteralPath (Join-Path $script:ProjectRoot $name) -Destination $output
    }
    Copy-Item -LiteralPath (Join-Path $script:ProjectRoot 'docs/PORTABLE-README.md') -Destination (Join-Path $output 'README.md')
    & (Join-Path $PSScriptRoot 'Export-Notices.ps1') -OutputDirectory $output -Offline:$Offline
    $builtRevision = git rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $builtRevision -ne $revision) { throw 'The source commit changed during the build.' }
    $dirty = [bool](& git status --porcelain)
    $manifest = [ordered]@{
        schemaVersion = 1; version = $version; executable = 'starrupture-overlay.exe'; revision = $revision; uncommittedChanges = $dirty
        target = 'x86_64-pc-windows-msvc'; toolchain = '1.99.1'; files = (Get-FileInventory $output)
    }
    Write-JsonFile $manifest (Join-Path $output 'manifest.json')
    $built = $true
    if ($managed) {
        $latest = Join-Path $managedRoot 'latest.txt'
        Assert-LocalOutputPath $latest
        [IO.File]::WriteAllText($latest, (Split-Path -Leaf $output))
        Remove-SupersededTestBuilds $managedRoot $output
    }
    Write-Output "Candidate built at $output. The running overlay was not replaced."
} finally {
    $env:OVERLAY_APP_VERSION = $previousVersion
    $env:CARGO_TARGET_DIR = $previousTarget
    if ($scratch) { Remove-LocalOutput $scratch }
    if ($managed -and $created -and !$built) { Remove-LocalOutput $output }
    if ($lock) { $lock.Dispose() }
    Pop-Location
}
