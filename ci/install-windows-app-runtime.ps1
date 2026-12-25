#requires -Version 5.1
<#
.SYNOPSIS
    Installs the Windows App Runtime framework package for the current user.

.DESCRIPTION
    CI HARNESS ONLY. Product code never calls PowerShell (KICKOFF rule 11).

    windows-reactor is framework-dependent: it resolves the package family
    Microsoft.WindowsAppRuntime.2_8wekyb3d8bbwe at run time. This script does what
    Microsoft's build helper (windows-reactor-setup) does to obtain it: download the
    Microsoft.WindowsAppSDK.Runtime NuGet package (a zip archive) and take the x64
    framework MSIX out of it, then register that with Add-AppxPackage.

    Run it with Windows PowerShell 5.1; the Appx module is unreliable in PowerShell 7.
#>
[CmdletBinding()]
param(
    [string]$Version = '2.6.4',
    [string]$CacheDir = (Join-Path ([System.IO.Path]::GetTempPath()) 'windows-app-runtime')
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$family = 'Microsoft.WindowsAppRuntime.2_8wekyb3d8bbwe'
$msixName = 'Microsoft.WindowsAppRuntime.2.msix'
# Full paths: a PATH lookup could find Git's tar, which cannot read zip archives.
$curl = Join-Path $env:SystemRoot 'System32\curl.exe'
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'

function Get-FrameworkPackage {
    @(Get-AppxPackage -Name '*WindowsAppRuntime*' |
        Where-Object {
            $_.PackageFamilyName -eq $family -and "$($_.Architecture)" -eq 'X64' -and
            [version]$_.Version -ge [version]$Version
        })
}

New-Item -ItemType Directory -Force -Path $CacheDir | Out-Null
$nupkg = Join-Path $CacheDir "Microsoft.WindowsAppSDK.Runtime.$Version.nupkg"

if (Test-Path -LiteralPath $nupkg) {
    Write-Host "Using the cached package $nupkg"
}
else {
    $url = "https://www.nuget.org/api/v2/package/Microsoft.WindowsAppSDK.Runtime/$Version"
    # Download under another name so that an interrupted download is never cached as complete.
    $partial = "$nupkg.partial"
    Write-Host "Downloading $url"
    & $curl --fail --location --silent --show-error --retry 5 --retry-delay 5 --retry-all-errors --output $partial $url
    if ($LASTEXITCODE -ne 0) {
        throw "curl.exe failed with exit code $LASTEXITCODE while downloading $url"
    }
    Move-Item -LiteralPath $partial -Destination $nupkg -Force
}

$extractDir = Join-Path ([System.IO.Path]::GetTempPath()) ('war-' + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $extractDir | Out-Null
Write-Host "Extracting to $extractDir"
& $tar -xf $nupkg -C $extractDir
if ($LASTEXITCODE -ne 0) {
    throw "tar.exe failed with exit code $LASTEXITCODE while extracting $nupkg"
}

$found = @(Get-ChildItem -LiteralPath $extractDir -Recurse -File -Filter $msixName |
    Where-Object { $_.Directory.Name -eq 'win10-x64' })
if ($found.Count -eq 0) {
    Get-ChildItem -LiteralPath $extractDir -Recurse -File -Filter '*.msix' |
        ForEach-Object { Write-Host "  found: $($_.FullName)" }
    throw "$msixName was not found under a win10-x64 folder of $nupkg"
}
$msix = $found[0].FullName
Write-Host "Registering $msix"

# A failure is not fatal by itself: a newer framework that is already registered makes
# Add-AppxPackage refuse the older one. The registration check below decides.
$installError = $null
try {
    Add-AppxPackage -Path $msix
}
catch {
    $installError = $_
    Write-Host "Add-AppxPackage failed: $($_.Exception.Message)"
}

Get-AppxPackage -Name '*WindowsAppRuntime*' |
    Format-List Name, Version, Architecture, PackageFamilyName, PackageFullName |
    Out-String | Write-Host

$registered = @(Get-FrameworkPackage)
if ($registered.Count -eq 0) {
    # Print what the package asks for: a missing dependency is the likeliest cause.
    try {
        & $tar -xf $msix -C $extractDir AppxManifest.xml
        [xml]$manifest = Get-Content -LiteralPath (Join-Path $extractDir 'AppxManifest.xml') -Raw
        Write-Host 'Dependencies declared by the framework package:'
        Write-Host $manifest.Package.Dependencies.InnerXml
    }
    catch {
        Write-Host "Could not read the package manifest: $($_.Exception.Message)"
    }
    $detail = ''
    if ($null -ne $installError) {
        $detail = " Add-AppxPackage error: $($installError.Exception.Message)"
    }
    throw "No x64 package of family $family, version $Version or later, is registered after installation.$detail"
}

Write-Host "Windows App Runtime registered: $($registered[0].PackageFullName)"
exit 0
