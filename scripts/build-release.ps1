# Builds optimized Windows release binaries and packages a zero-terminal portable bundle.
# Usage: .\scripts\build-release.ps1
$ErrorActionPreference = "Stop"

Write-Host "Building optimized release binaries (localpeer-app + localpeerd)..." -ForegroundColor Cyan
cargo build --release -p localpeer-app -p localpeerd
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$stage = Join-Path $PSScriptRoot "..\dist\LocalPeer-windows-x86_64"
$zipPath = Join-Path $PSScriptRoot "..\dist\LocalPeer-windows-x86_64.zip"

if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Path $stage -Force | Out-Null

Copy-Item "target\release\localpeer-app.exe" (Join-Path $stage "LocalPeer.exe")
Copy-Item "target\release\localpeerd.exe" (Join-Path $stage "localpeerd.exe")
Copy-Item "LICENSE-MIT" (Join-Path $stage "LICENSE-MIT")
Copy-Item "LICENSE-APACHE" (Join-Path $stage "LICENSE-APACHE")

$readme = @'
LocalPeer — Sovereign Peer-to-Peer Video & Studio (Windows Portable)
====================================================================

1. Double-click `LocalPeer.exe` to launch LocalPeer!
   - Your default web browser opens automatically to http://127.0.0.1:4780
   - Your channel identity and video vault are stored safely in:
     %LOCALAPPDATA%\LocalPeer

2. Back up your channel in 60 seconds:
   - Click "Studio" -> "6. Customization" -> "Reveal Key" to back up your LP1-... Recovery Key.
   - Copy your YouTube Lifeboat Link (`localpeer:@yourhandle#tag`) into your YouTube About bio.
   - Click "2. Content" to batch-import your Google Takeout .zip or master video folder.

3. Headless 24/7 Seedbox CLI:
   `localpeerd.exe --vault .\seedbox start --pin-budget-gb 50 --mirror <YOUR_CHANNEL_ID>`
'@
Set-Content -Path (Join-Path $stage "README-QUICKSTART.txt") -Value $readme -Encoding UTF8

if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
Compress-Archive -Path "$stage\*" -DestinationPath $zipPath
Write-Host "Packaged portable release: $zipPath" -ForegroundColor Green
