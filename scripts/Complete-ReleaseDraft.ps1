param(
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$Branch,
    [Parameter(Mandatory)][string]$AssetDirectory
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
. (Join-Path $PSScriptRoot 'Release-Policy.ps1')
$policy = Confirm-ReleaseTag -Tag $Tag -Branch $Branch
$zipName = "starrupture-overlay-$Tag-windows-x64.zip"
$files = @($zipName, "$zipName.sha256") | ForEach-Object {
    Get-Item -LiteralPath (Join-Path $AssetDirectory $_)
}
$zipDigest = (Get-FileHash -LiteralPath $files[0].FullName -Algorithm SHA256).Hash.ToLowerInvariant()
$checksum = (Get-Content -LiteralPath $files[1].FullName -Raw).Trim()
if ($checksum -cne "$zipDigest  $zipName") { throw 'The checked archive and checksum do not match.' }

function Get-ReviewedDraft {
    $result = & gh release view $Tag --json tagName,isDraft,isPrerelease,targetCommitish,assets,url 2>&1
    if ($LASTEXITCODE -ne 0) {
        if (($result -join "`n").Trim() -ceq 'release not found') { return }
        throw "Could not inspect the release. $result"
    }
    $release = $result | ConvertFrom-Json
    if ($release.tagName -cne $Tag -or -not $release.isDraft -or
        $release.isPrerelease -ne $policy.Prerelease -or $release.targetCommitish -cne $policy.Commit) {
        throw 'The existing release is not an unpublished draft for the reviewed commit and channel.'
    }
    return $release
}

function Test-AssetUploaded($Draft, $File, [string]$Digest) {
    $matches = @($Draft.assets | Where-Object name -CEQ $File.Name)
    if ($matches.Count -eq 0) { return $false }
    if ($matches.Count -ne 1 -or $matches[0].state -cne 'uploaded' -or $matches[0].digest -cne $Digest) {
        throw "Existing draft asset differs from the verified file. $($File.Name)"
    }
    return $true
}

$draft = Get-ReviewedDraft
if (-not $draft) {
    $arguments = @('release', 'create', $Tag, '--verify-tag', '--draft', '--target', $policy.Commit,
        '--title', "StarRupture Overlay $Tag", '--notes', 'Portable Windows x64 candidate. Add the release notes and review the assets before publishing.')
    if ($policy.Prerelease) { $arguments += @('--prerelease', '--latest=false') }
    gh @arguments
    # Creation can succeed even when GitHub returns an error to the CLI.
    $draft = Get-ReviewedDraft
    if (-not $draft) { throw 'Draft creation did not complete. Retry the draft job.' }
}
$digests = @{}
foreach ($file in $files) {
    $digests[$file.Name] = "sha256:$((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant())"
    $null = Test-AssetUploaded $draft $file $digests[$file.Name]
}
foreach ($file in $files) {
    if (-not (Test-AssetUploaded $draft $file $digests[$file.Name])) {
        gh release upload $Tag $file.FullName
        # Check the remote state even when the CLI reports an upload error.
        $draft = Get-ReviewedDraft
        if (-not $draft -or -not (Test-AssetUploaded $draft $file $digests[$file.Name])) {
            throw "Upload did not complete. Retry the draft job to resume. $($file.Name)"
        }
    }
}
Write-Output $draft.url
