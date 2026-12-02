# Package LocalPeer Companion MV3 extension for Chrome Web Store (.zip) & Firefox AMO (.xpi)
$ErrorActionPreference = "Stop"

$Root = Resolve-Path (Join-Path $PSScriptRoot "..")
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
Remove-Item -Force $ChromeZip -ErrorAction SilentlyContinue
Compress-Archive -Path "$ChromeStage\*" -DestinationPath $ChromeZip -Force
Remove-Item -Recurse -Force $ChromeStage

# 2. Firefox AMO (.xpi with Gecko manifest)
$FfStage = Join-Path $Dist "_stage-firefox"
Remove-Item -Recurse -Force $FfStage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path (Join-Path $FfStage "icons") | Out-Null
Copy-Item (Join-Path $Src "manifest.firefox.json") (Join-Path $FfStage "manifest.json")
Copy-Item (Join-Path $Src "background.js"), (Join-Path $Src "content.js"), (Join-Path $Src "popup.html"), (Join-Path $Src "popup.js") $FfStage
Copy-Item (Join-Path $Src "icons\*") (Join-Path $FfStage "icons")
$FfZip = Join-Path $Dist "localpeer-companion-firefox.zip"
$FfXpi = Join-Path $Dist "localpeer-companion-firefox.xpi"
Remove-Item -Force $FfZip, $FfXpi -ErrorAction SilentlyContinue
Compress-Archive -Path "$FfStage\*" -DestinationPath $FfZip -Force
Move-Item -Force $FfZip $FfXpi
Remove-Item -Recurse -Force $FfStage

Write-Host "Packaged:"
Write-Host "  Chrome/Brave/Edge -> $ChromeZip"
Write-Host "  Firefox AMO       -> $FfXpi"
