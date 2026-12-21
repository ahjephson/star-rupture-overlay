. (Join-Path $PSScriptRoot 'ReleaseCommon.ps1')

function Remove-SupersededTestBuilds([string]$Root, [string]$Latest) {
    # Only completed bundles in the managed directory are eligible for rotation.
    $running = @(Get-Process -Name 'starrupture-overlay','starrupture-wave-overlay' -ErrorAction SilentlyContinue)
    foreach ($build in Get-ChildItem -LiteralPath $Root -Directory -Force) {
        if ($build.FullName -ieq $Latest -or $build.Name -cnotmatch '^test-[0-9a-f]{32}$') { continue }
        try {
            Assert-LocalOutputPath $build.FullName
            $inUse = $running | Where-Object {
                !$_.Path -or $_.Path.StartsWith($build.FullName + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)
            }
            if ($inUse) {
                Write-Warning "Keeping test build while it may be running: $($build.FullName)"
                continue
            }
            $manifest = Test-ReleaseDirectory $build.FullName
            if ($manifest.files.PSObject.Properties.Name -match '\.(zip|msix|msixbundle|appx|appxbundle|sha256)$') {
                Write-Warning "Keeping test build containing packaged files: $($build.FullName)"
                continue
            }
            Remove-LocalOutput $build.FullName
        } catch {
            Write-Warning "Keeping test build with unexpected contents at $($build.FullName). $_"
        }
    }
}
