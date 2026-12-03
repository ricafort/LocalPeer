# Package LocalPeer Companion MV3 extension for Chrome Web Store (.zip) & Firefox AMO (.xpi)
#
# Why .NET ZipArchive instead of PowerShell 5.1 `Compress-Archive`:
# `Compress-Archive` encodes nested directory entries using Windows backslashes (`icons\icon16.png`),
# which violates the ZIP specification and causes Firefox AMO `.xpi` validation to reject the package.
# Writing entries explicitly with forward slashes (`/`) guarantees cross-platform store compliance.
$ErrorActionPreference = "Stop"

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function New-PosixZipFromDirectory {
    param(
        [Parameter(Mandatory = $true)][string]$SourceDir,
        [Parameter(Mandatory = $true)][string]$DestinationZip
    )
    if (Test-Path $DestinationZip) { Remove-Item -Force $DestinationZip }
    $resolvedSrc = (Resolve-Path $SourceDir).Path.TrimEnd("\")
    $archive = [System.IO.Compression.ZipFile]::Open($DestinationZip, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($file in (Get-ChildItem -Path $resolvedSrc -Recurse -File)) {
            $relPath = $file.FullName.Substring($resolvedSrc.Length + 1).Replace("\", "/")
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive,
                $file.FullName,
                $relPath,
                [System.IO.Compression.CompressionLevel]::Optimal
            ) | Out-Null
        }
    } finally {
        $archive.Dispose()
    }
}

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$Src = Join-Path $Root "extensions\browser-companion"
$Dist = Join-Path $Root "dist"
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

# 1. Chrome / Brave / Edge (.zip)
$ChromeStage = Join-Path $Dist "_stage-chrome"
Remove-Item -Recurse -Force $ChromeStage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path (Join-Path $ChromeStage "icons") | Out-Null
Copy-Item (Join-Path $Src "manifest.json"), (Join-Path $Src "background.js"), (Join-Path $Src "content.js"), (Join-Path $Src "popup.html"), (Join-Path $Src "popup.js") $ChromeStage
Copy-Item (Join-Path $Src "icons\*") (Join-Path $ChromeStage "icons")
$ChromeZip = Join-Path $Dist "localpeer-companion-chrome.zip"
New-PosixZipFromDirectory -SourceDir $ChromeStage -DestinationZip $ChromeZip
Remove-Item -Recurse -Force $ChromeStage

# 2. Firefox AMO (.xpi with Gecko manifest)
$FfStage = Join-Path $Dist "_stage-firefox"
Remove-Item -Recurse -Force $FfStage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path (Join-Path $FfStage "icons") | Out-Null
Copy-Item (Join-Path $Src "manifest.firefox.json") (Join-Path $FfStage "manifest.json")
Copy-Item (Join-Path $Src "background.js"), (Join-Path $Src "content.js"), (Join-Path $Src "popup.html"), (Join-Path $Src "popup.js") $FfStage
Copy-Item (Join-Path $Src "icons\*") (Join-Path $FfStage "icons")
$FfXpi = Join-Path $Dist "localpeer-companion-firefox.xpi"
New-PosixZipFromDirectory -SourceDir $FfStage -DestinationZip $FfXpi
Remove-Item -Recurse -Force $FfStage

Write-Host "Packaged:"
Write-Host "  Chrome/Brave/Edge -> $ChromeZip"
Write-Host "  Firefox AMO       -> $FfXpi"
