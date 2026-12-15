[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$BuildDirectory,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$StoreIdentityPath,
    [string]$MakeAppxPath
)
. (Join-Path $PSScriptRoot 'Common.ps1')
. (Join-Path $PSScriptRoot 'ReleaseCommon.ps1')

$build = Get-ProjectOutputPath $BuildDirectory
$output = Get-ProjectOutputPath $OutputDirectory
$release = Test-ReleaseDirectory $build
if ((Get-ReleaseExecutableName $release) -cne 'starrupture-overlay.exe') {
    throw 'The MSIX requires the current overlay executable name.'
}
if ($release.version -notmatch '^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?$') {
    throw 'The build version cannot be converted to an MSIX package version.'
}
$numbers = @($Matches[1..3] | ForEach-Object { [uint16]$_ })
if ($numbers[0] -eq 0) { throw 'The MSIX major version must be positive.' }
$version = ($numbers -join '.') + '.0'

if (!$MakeAppxPath) {
    $sdk = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Windows Kits/10/bin'
    $MakeAppxPath = Get-ChildItem -LiteralPath $sdk -Directory |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64/makeappx.exe' } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
        Select-Object -First 1
}
if (!$MakeAppxPath) { throw 'Install the Windows SDK or pass -MakeAppxPath.' }
$MakeAppxPath = (Resolve-Path -LiteralPath $MakeAppxPath).Path
$makePri = Join-Path (Split-Path -Parent $MakeAppxPath) 'makepri.exe'
if (!(Test-Path -LiteralPath $makePri -PathType Leaf)) {
    throw 'Use a Windows SDK directory that includes both MakeAppx and MakePri.'
}

$template = Join-Path $script:ProjectRoot 'packaging/msix/AppxManifest.xml'
$manifest = [xml](Get-Content -LiteralPath $template -Raw)
$manifest.Package.Identity.SetAttribute('Version', $version)
$visual = $manifest.Package.Applications.Application.VisualElements
$kind = 'local-test'
if ($StoreIdentityPath) {
    if ($release.uncommittedChanges -or $release.version -like '*-*') {
        throw 'Build the Store package from a clean checkout with a stable version.'
    }
    $identity = Get-Content -LiteralPath $StoreIdentityPath -Raw | ConvertFrom-Json -AsHashtable
    if ($identity -isnot [System.Collections.IDictionary] -or $identity.Name -isnot [string] -or
        $identity.Name -notmatch '^[A-Za-z0-9][A-Za-z0-9.-]{2,49}$' -or
        $identity.Name -eq $manifest.Package.Identity.Name -or
        $identity.Publisher -isnot [string] -or $identity.Publisher -notmatch '^CN=.+' -or
        $identity.Publisher -eq $manifest.Package.Identity.Publisher -or
        $identity.Publisher -like '*2.25.311729368913984317654407730594956997722*' -or
        $identity.PublisherDisplayName -isnot [string] -or
        [string]::IsNullOrWhiteSpace($identity.PublisherDisplayName)) {
        throw 'Supply the exact Name, Publisher and PublisherDisplayName from Partner Center.'
    }
    $manifest.Package.Identity.SetAttribute('Name', $identity.Name)
    $manifest.Package.Identity.SetAttribute('Publisher', $identity.Publisher)
    $manifest.Package.Properties.PublisherDisplayName = $identity.PublisherDisplayName
    $kind = 'store'
} else {
    $manifest.Package.Properties.DisplayName = 'StarRupture Overlay (MSIX test)'
    $visual.SetAttribute('DisplayName', $manifest.Package.Properties.DisplayName)
}

if (Test-Path -LiteralPath $output) { throw 'Use a new MSIX output directory.' }
$layout = Join-Path $output 'layout'
$assets = Join-Path $layout 'Assets'
New-Item -ItemType Directory -Path $assets -Force | Out-Null
foreach ($file in @($release.files.PSObject.Properties.Name) + 'manifest.json') {
    $target = Join-Path $layout $file
    New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $build $file) -Destination $target
}
$null = Test-ReleaseDirectory $layout

$logos = [ordered]@{ StoreLogo = 50; Square44x44Logo = 44; Square150x150Logo = 150 }
# The Windows shell selects unplated target-size icons for the taskbar and Start.
$targetSizes = @(16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256)
foreach ($size in $targetSizes) {
    $logos["Square44x44Logo.targetsize-$size"] = $size
}

Add-Type -AssemblyName System.Drawing
$art = [Drawing.Image]::FromFile((Join-Path $script:ProjectRoot 'crates/wave-overlay/assets/icon/source.png'))
try {
    foreach ($logo in $logos.GetEnumerator()) {
        $size = $logo.Value
        $bitmap = [Drawing.Bitmap]::new($size, $size, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try {
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $graphics.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
                $graphics.DrawImage($art, 0, 0, $size, $size)
            } finally { $graphics.Dispose() }
            $bitmap.Save((Join-Path $assets ($logo.Key + '.png')), [Drawing.Imaging.ImageFormat]::Png)
        } finally { $bitmap.Dispose() }
    }
} finally { $art.Dispose() }

foreach ($size in $targetSizes) {
    $icon = "Square44x44Logo.targetsize-$size"
    foreach ($altForm in @('unplated', 'lightunplated')) {
        Copy-Item -LiteralPath (Join-Path $assets "$icon.png") -Destination (
            Join-Path $assets "${icon}_altform-$altForm.png"
        )
    }
}

$manifest.Save((Join-Path $layout 'AppxManifest.xml'))
$priConfig = Join-Path $output 'resource-index.xml'
$pri = Join-Path $layout 'resources.pri'
$priLog = Join-Path $output 'makepri.log'
& $makePri createconfig /cf $priConfig /dq en-US *> $priLog
if ($LASTEXITCODE -ne 0) {
    Get-Content -LiteralPath $priLog -Tail 12 | Out-Host
    throw "MakePri configuration failed ($LASTEXITCODE)."
}
& $makePri new /pr $layout /cf $priConfig /of $pri *>> $priLog
if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $pri -PathType Leaf)) {
    Get-Content -LiteralPath $priLog -Tail 12 | Out-Host
    throw "MakePri resource indexing failed ($LASTEXITCODE)."
}

$name = "starrupture-overlay-$version-$kind-x64.msix"
$package = Join-Path $output $name
$packLog = Join-Path $output 'makeappx.log'
& $MakeAppxPath pack /d $layout /p $package /no *> $packLog
if ($LASTEXITCODE -ne 0) {
    Get-Content -LiteralPath $packLog -Tail 12 | Out-Host
    throw "MakeAppx packing failed ($LASTEXITCODE)."
}
$archive = [IO.Compression.ZipFile]::OpenRead($package)
try {
    $entry = $archive.GetEntry('AppxManifest.xml')
    if (!$entry) { throw 'The packed MSIX is missing AppxManifest.xml.' }
    if (!$archive.GetEntry('resources.pri')) { throw 'The packed MSIX is missing resources.pri.' }
    $reader = [IO.StreamReader]::new($entry.Open())
    try { $packed = [xml]$reader.ReadToEnd() } finally { $reader.Dispose() }
    $expected = $manifest.Package.Identity
    $actual = $packed.Package.Identity
    if ($actual.Name -cne $expected.Name -or $actual.Publisher -cne $expected.Publisher -or
        $actual.Version -cne $version -or $actual.ProcessorArchitecture -cne 'x64' -or
        $packed.Package.Properties.PublisherDisplayName -cne $manifest.Package.Properties.PublisherDisplayName) {
        throw 'Packed MSIX identity does not match the release package manifest.'
    }
} finally {
    $archive.Dispose()
}

$hash = (Get-FileHash -LiteralPath $package -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  $name" | Set-Content -LiteralPath ($package + '.sha256') -Encoding ascii
Write-Output $package
