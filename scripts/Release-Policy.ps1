# Branch/tag policy is shared by draft jobs and tested without GitHub credentials.
function Get-ReleasePolicy {
    param([Parameter(Mandatory)][string]$Tag,[Parameter(Mandatory)][string]$Branch,[string]$Version)
    $number='(?:0|[1-9][0-9]*)'
    $base="v$number\.$number\.$number"
    if ($Branch -cnotin @('main','update3')) { throw 'Release drafts must be dispatched from main or update3.' }
    $pattern = if ($Branch -ceq 'main') {
        "^$base(?:-beta\.$number)?`$"
    } else {
        "^$base-update3\.$number`$"
    }
    if ($Tag -cnotmatch $pattern) {
        throw 'Use vMAJOR.MINOR.PATCH or vMAJOR.MINOR.PATCH-beta.N on main. Use vMAJOR.MINOR.PATCH-update3.N on update3.'
    }
    $prerelease = $Tag.Contains('-')
    if($Version -and $Tag -cne "v$Version"){throw 'Tag and app version differ.'}
    [pscustomobject]@{Tag=$Tag;Branch=$Branch;Prerelease=$prerelease;TagRef="refs/tags/$Tag";Version=$Tag.Substring(1)}
}
function Confirm-ReleaseTag {
    param([Parameter(Mandatory)][string]$Tag,[Parameter(Mandatory)][string]$Branch,[string]$Version)
    $policy=Get-ReleasePolicy -Tag $Tag -Branch $Branch -Version $Version
    $commit=& git rev-parse --verify "$($policy.TagRef)^{commit}" 2>$null
    if($LASTEXITCODE -ne 0){throw 'Tag must already exist; draft preparation never creates tags.'}
    & git merge-base --is-ancestor $commit "refs/remotes/origin/$($policy.Branch)"
    if($LASTEXITCODE -ne 0){throw 'Release tag must be reachable from its selected release branch.'}
    $policy|Add-Member -NotePropertyName Commit -NotePropertyValue $commit
    $policy
}
