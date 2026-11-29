. (Join-Path $PSScriptRoot 'Release-Policy.ps1')

function Get-OverlayVersion {
    param(
        [ValidateSet('Minor', 'Patch', 'Major')][string]$VersionIncrement = 'Minor',
        [string]$ReleaseTag
    )

    $currentTags = @(git tag --points-at HEAD --sort=-version:refname)
    if ($LASTEXITCODE -ne 0) { throw 'Could not read the tags for the source commit.' }
    if ($ReleaseTag) {
        $branch = if ($ReleaseTag -clike '*-update3.*') { 'update3' } else { 'main' }
        $policy = Get-ReleasePolicy -Tag $ReleaseTag -Branch $branch
        if ($ReleaseTag -cnotin $currentTags) {
            throw 'The requested release tag must point to the commit being built.'
        }
        return $policy.Version
    }

    $number = '(?:0|[1-9][0-9]*)'
    $stablePattern = "^v$number\.$number\.$number$"
    $currentStable = $currentTags | Where-Object { $_ -cmatch $stablePattern } | Select-Object -First 1
    if ($currentStable) { return $currentStable.Substring(1) }

    $shallow = git rev-parse --is-shallow-repository
    if ($LASTEXITCODE -ne 0 -or $shallow -ne 'false') {
        throw 'Development versioning requires a Git checkout with full history and tags.'
    }

    $tags = git tag --merged HEAD --sort=-version:refname
    if ($LASTEXITCODE -ne 0) { throw 'Could not read the checkout release tags.' }
    $tag = $tags | Where-Object { $_ -cmatch $stablePattern } | Select-Object -First 1
    if (-not $tag) { throw 'No reachable stable release tag was found. Fetch the release tags and try again.' }

    $distance = git rev-list --count "${tag}..HEAD"
    if ($LASTEXITCODE -ne 0) { throw 'Could not count commits since the release tag.' }
    if ($distance -eq '0') { return $tag.Substring(1) }

    $major, $minor, $patch = $tag.Substring(1).Split('.') | ForEach-Object { [int][uint16]$_ }
    switch ($VersionIncrement) {
        'Major' { $version = @(($major + 1), 0, 0) }
        'Minor' { $version = @($major, ($minor + 1), 0) }
        'Patch' { $version = @($major, $minor, ($patch + 1)) }
    }
    if ($version -gt [uint16]::MaxValue) { throw 'Windows version components must fit in 16 bits.' }
    return "$($version -join '.')-dev.$distance"
}
