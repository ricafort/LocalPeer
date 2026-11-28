# LocalPeer 1-Click Per-User Windows Installer (Zero UAC / Admin Required)
#
# Why per-user `%LOCALAPPDATA%\Programs\LocalPeer`:
# Allows non-technical Windows creators to install Start Menu + Desktop shortcuts,
# register `localpeer://` deep links, and appear in Windows Apps & Features cleanly
# without needing Administrator privileges or an expensive EV code-signing certificate.
#
# Usage: Right-click -> "Run with PowerShell" or run `.\Install-LocalPeer.ps1`
param(
    [switch]$NoDesktopShortcut,
    [switch]$LaunchAfterInstall
)

$ErrorActionPreference = "Stop"

$sourceDir = $PSScriptRoot
$exeSource = Join-Path $sourceDir "LocalPeer.exe"
if (-not (Test-Path $exeSource)) {
    # Allow running directly from repo `scripts/` after `cargo build --release`.
    $altExe = Join-Path $sourceDir "..\target\release\localpeer-app.exe"
    if (Test-Path $altExe) {
        $exeSource = (Resolve-Path $altExe).Path
    } else {
        throw "Could not find LocalPeer.exe next to this script (run build-release.ps1 first)."
    }
}

$installDir = Join-Path $env:LOCALAPPDATA "Programs\LocalPeer"
New-Item -ItemType Directory -Path $installDir -Force | Out-Null

Write-Host "Installing LocalPeer into $installDir ..." -ForegroundColor Cyan
Copy-Item $exeSource (Join-Path $installDir "LocalPeer.exe") -Force

$daemonSource = Join-Path $sourceDir "localpeerd.exe"
if (-not (Test-Path $daemonSource)) {
    $altDaemon = Join-Path $sourceDir "..\target\release\localpeerd.exe"
    if (Test-Path $altDaemon) { $daemonSource = (Resolve-Path $altDaemon).Path }
}
if (Test-Path $daemonSource) {
    Copy-Item $daemonSource (Join-Path $installDir "localpeerd.exe") -Force
}

$companionSource = Join-Path $sourceDir "browser-companion"
if (-not (Test-Path $companionSource)) {
    $altCompanion = Join-Path $sourceDir "..\extensions\browser-companion"
    if (Test-Path $altCompanion) { $companionSource = (Resolve-Path $altCompanion).Path }
}
if (Test-Path $companionSource) {
    $companionDest = Join-Path $installDir "browser-companion"
    New-Item -ItemType Directory -Path $companionDest -Force | Out-Null
    Copy-Item (Join-Path $companionSource "*") $companionDest -Recurse -Force
}

foreach ($lic in @("LICENSE-MIT", "LICENSE-APACHE", "README-QUICKSTART.txt")) {
    $p = Join-Path $sourceDir $lic
    if (Test-Path $p) { Copy-Item $p (Join-Path $installDir $lic) -Force }
}

$uninstallSrc = Join-Path $sourceDir "Uninstall-LocalPeer.ps1"
if (-not (Test-Path $uninstallSrc)) {
    $altUninstall = Join-Path $sourceDir "uninstall-localpeer.ps1"
    if (Test-Path $altUninstall) { $uninstallSrc = $altUninstall }
}
if (Test-Path $uninstallSrc) {
    Copy-Item $uninstallSrc (Join-Path $installDir "Uninstall-LocalPeer.ps1") -Force
}

$installedExe = Join-Path $installDir "LocalPeer.exe"

# Create Start Menu & optional Desktop shortcuts via Windows Scripting Host.
$wsh = New-Object -ComObject WScript.Shell
$startMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\LocalPeer"
New-Item -ItemType Directory -Path $startMenuDir -Force | Out-Null

$startShortcut = $wsh.CreateShortcut((Join-Path $startMenuDir "LocalPeer.lnk"))
$startShortcut.TargetPath = $installedExe
$startShortcut.WorkingDirectory = $installDir
$startShortcut.Description = "LocalPeer — Sovereign P2P Media App & Studio"
$startShortcut.Save()

if (-not $NoDesktopShortcut) {
    $desktopPath = [Environment]::GetFolderPath("Desktop")
    if ($desktopPath) {
        $deskShortcut = $wsh.CreateShortcut((Join-Path $desktopPath "LocalPeer.lnk"))
        $deskShortcut.TargetPath = $installedExe
        $deskShortcut.WorkingDirectory = $installDir
        $deskShortcut.Description = "LocalPeer — Sovereign P2P Media App & Studio"
        $deskShortcut.Save()
    }
}

# Register per-user `localpeer://` URI protocol handler in HKCU (no UAC needed).
$protoKey = "HKCU:\Software\Classes\localpeer"
New-Item -Path "$protoKey\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path $protoKey -Name "(default)" -Value "URL:LocalPeer P2P Protocol"
Set-ItemProperty -Path $protoKey -Name "URL Protocol" -Value ""
Set-ItemProperty -Path "$protoKey\shell\open\command" -Name "(default)" -Value "`"$installedExe`" `"%1`""

# Register clean per-user entry in Windows Settings -> Installed Apps.
$uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\LocalPeer"
New-Item -Path $uninstallKey -Force | Out-Null
$uninstallScript = Join-Path $installDir "Uninstall-LocalPeer.ps1"
Set-ItemProperty -Path $uninstallKey -Name "DisplayName" -Value "LocalPeer"
Set-ItemProperty -Path $uninstallKey -Name "DisplayVersion" -Value "0.4.0"
Set-ItemProperty -Path $uninstallKey -Name "Publisher" -Value "LocalPeer Open-Source Project"
Set-ItemProperty -Path $uninstallKey -Name "InstallLocation" -Value $installDir
Set-ItemProperty -Path $uninstallKey -Name "URLInfoAbout" -Value "https://ricafort.github.io/LocalPeer"
Set-ItemProperty -Path $uninstallKey -Name "NoModify" -Value 1 -Type DWord
Set-ItemProperty -Path $uninstallKey -Name "NoRepair" -Value 1 -Type DWord
Set-ItemProperty -Path $uninstallKey -Name "UninstallString" -Value "powershell.exe -ExecutionPolicy Bypass -File `"$uninstallScript`""

Write-Host "LocalPeer installed cleanly!" -ForegroundColor Green
Write-Host "  App Folder : $installDir" -ForegroundColor Gray
Write-Host "  Start Menu : $startMenuDir\LocalPeer.lnk" -ForegroundColor Gray
Write-Host "  Your Vault : $env:LOCALAPPDATA\LocalPeer (never deleted on upgrade)" -ForegroundColor Gray

if ($LaunchAfterInstall) {
    Start-Process -FilePath $installedExe -WorkingDirectory $installDir
}
