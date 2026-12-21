param(
    [Parameter(Mandatory)][string[]]$Tags,
    [string]$TemplatePath = (Join-Path $PSScriptRoot '../.github/ISSUE_TEMPLATE/bug.yml')
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'Release-Policy.ps1')

$versions = @(
    foreach ($tag in $Tags) {
        $branch = if ($tag -clike '*-update3.*') { 'update3' } else { 'main' }
        try {
            (Get-ReleasePolicy -Tag $tag -Branch $branch).Version
        } catch {
            Write-Warning "Skipping published release with an unsupported tag: $tag"
        }
    }
)
$versions = @($versions | Select-Object -Unique)
if ($versions.Count -eq 0) { throw 'No published overlay releases found.' }

$path = (Resolve-Path -LiteralPath $TemplatePath).ProviderPath
$before = [IO.File]::ReadAllText($path)
$eol = if ($before.Contains("`r`n")) { "`r`n" } else { "`n" }
$pattern = "(?m)(?<=^      # Updated by the Sync bug report versions workflow\.\r?\n      options:\r?\n)(?:        - '[^'\r\n]+'\r?\n)+(?=^    validations:)"
$matches = [regex]::Matches($before, $pattern)
if ($matches.Count -ne 1) { throw 'Could not locate the overlay version choices in the bug report form.' }
$options = (($versions | ForEach-Object { "        - '$_'" }) -join $eol) + $eol
$after = $before.Remove($matches[0].Index, $matches[0].Length).Insert($matches[0].Index, $options)
if ($after -cne $before) { [IO.File]::WriteAllText($path, $after) }
