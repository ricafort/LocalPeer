# Builds optimized Windows release binaries and packages a zero-terminal portable bundle
# including LocalPeer.exe, localpeerd.exe, the MV3 YouTube Lifeboat Browser Companion,
# and BOM-free SHA256SUMS.txt verification checksums.
# Usage: .\scripts\build-release.ps1
$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $repoRoot
try {
    Write-Host "Building optimized release binaries (localpeer-app + localpeerd)..." -ForegroundColor Cyan
    cargo build --release -p localpeer-app -p localpeerd
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $stage = Join-Path $repoRoot "dist\LocalPeer-windows-x86_64"
    $zipPath = Join-Path $repoRoot "dist\LocalPeer-windows-x86_64.zip"
    $checksumPath = Join-Path $repoRoot "dist\SHA256SUMS.txt"

    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Path $stage -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $stage "browser-companion") -Force | Out-Null

    Copy-Item (Join-Path $repoRoot "target\release\localpeer-app.exe") (Join-Path $stage "LocalPeer.exe")
    Copy-Item (Join-Path $repoRoot "target\release\localpeerd.exe") (Join-Path $stage "localpeerd.exe")
    Copy-Item (Join-Path $repoRoot "scripts\install-localpeer.ps1") (Join-Path $stage "Install-LocalPeer.ps1")
    Copy-Item (Join-Path $repoRoot "scripts\uninstall-localpeer.ps1") (Join-Path $stage "Uninstall-LocalPeer.ps1")
    Copy-Item (Join-Path $repoRoot "LICENSE-MIT") (Join-Path $stage "LICENSE-MIT")
    Copy-Item (Join-Path $repoRoot "LICENSE-APACHE") (Join-Path $stage "LICENSE-APACHE")
    Copy-Item (Join-Path $repoRoot "extensions\browser-companion\*") (Join-Path $stage "browser-companion") -Recurse

    $readme = @'
LocalPeer — Sovereign Peer-to-Peer Video & Studio (Windows Portable + 1-Click Installer)
========================================================================================

1. Quick Launch (Portable) OR 1-Click Start Menu Install:
   - PORTABLE: Double-click `LocalPeer.exe` directly from this folder!
   - INSTALLER: Right-click `Install-LocalPeer.ps1` -> "Run with PowerShell" to install
     into %LOCALAPPDATA%\Programs\LocalPeer with Start Menu + Desktop shortcuts (no Admin needed).
   - Your default web browser opens automatically to http://127.0.0.1:4780
   - Automatically registers `localpeer://` URI handling for 1-click #watch links
   - Your channel identity and video vault are stored safely in:
     %LOCALAPPDATA%\LocalPeer

2. Back up your channel in 60 seconds:
   - Click "Studio" -> "6. Customization" -> "Reveal Key" to back up your LP1-... Recovery Key.
   - Copy your YouTube Lifeboat Link (`localpeer:@yourhandle#tag`) into your YouTube About bio.
   - Click "2. Content" to batch-import your Google Takeout .zip or publish videos, devlogs & asset drops.

3. Install the included YouTube Lifeboat Browser Companion:
   - Open Chrome / Edge / Brave -> chrome://extensions -> enable Developer Mode
   - Click "Load unpacked" and select the `browser-companion` folder inside this archive.

4. Headless 24/7 Seedbox CLI:
   `localpeerd.exe --vault .\seedbox start --pin-budget-gb 50 --mirror <YOUR_CHANNEL_ID>`
'@
    # Why UTF8Encoding($false): Windows PowerShell 5.1's `Set-Content -Encoding UTF8` writes a
    # UTF-8 BOM (`EF BB BF`) which breaks Linux/macOS `sha256sum -c` / `shasum -a 256` parsers.
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText((Join-Path $stage "README-QUICKSTART.txt"), $readme, $utf8NoBom)

    if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
    Compress-Archive -Path "$stage\*" -DestinationPath $zipPath

    $hash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText($checksumPath, "$hash  LocalPeer-windows-x86_64.zip`n", $utf8NoBom)

    Write-Host "Packaged portable release: $zipPath" -ForegroundColor Green
    Write-Host "SHA256: $hash" -ForegroundColor Cyan
} finally {
    Pop-Location
}
