param(
    [string]$ToolchainDirectory,
    [switch]$Offline,
    [string]$OutputDirectory = 'dist',
    [ValidateSet('Minor', 'Patch', 'Major')][string]$VersionIncrement = 'Minor'
)
. (Join-Path $PSScriptRoot 'Common.ps1')
. (Join-Path $PSScriptRoot 'Version.ps1')
Initialize-Toolchain $ToolchainDirectory
$output = Get-ProjectOutputPath $OutputDirectory
# Do not overwrite the running installation or mingle releases with old/generated data.
if ((Test-Path -LiteralPath $output) -and @(Get-ChildItem -LiteralPath $output -Force).Count) {
    throw 'Build output must be empty. Choose a new OutputDirectory; deploy separately.'
}
Push-Location $script:ProjectRoot
$previousVersion = $env:OVERLAY_APP_VERSION
try {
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
    Write-Output "Candidate built at $output. The running overlay was not replaced."
} finally {
    $env:OVERLAY_APP_VERSION = $previousVersion
    Pop-Location
}
