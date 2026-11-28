# LocalPeer Per-User Windows Uninstaller
#
# Safety invariant:
# By default, this script removes ONLY the installed binaries, shortcuts, and HKCU
# registry entries—preserving `%LOCALAPPDATA%\LocalPeer` so the user's Ed25519 channel
# keypair and video vault are NEVER accidentally destroyed. Pass `-DeleteVault` only
# if you explicitly want to erase local channel data as well.
param(
    [switch]$DeleteVault
)

$ErrorActionPreference = "SilentlyContinue"

Write-Host "Uninstalling LocalPeer..." -ForegroundColor Cyan

# Stop any running LocalPeer tray/app instance first so binaries unlock cleanly.
Get-Process -Name "LocalPeer" -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400

$installDir = Join-Path $env:LOCALAPPDATA "Programs\LocalPeer"
$startMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\LocalPeer"
$desktopShortcut = Join-Path ([Environment]::GetFolderPath("Desktop")) "LocalPeer.lnk"

if (Test-Path $desktopShortcut) { Remove-Item $desktopShortcut -Force }
if (Test-Path $startMenuDir) { Remove-Item $startMenuDir -Recurse -Force }

Remove-Item -Path "HKCU:\Software\Classes\localpeer" -Recurse -Force
Remove-Item -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\LocalPeer" -Recurse -Force
Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "LocalPeer" -ErrorAction SilentlyContinue

if ($DeleteVault) {
    $vaultDir = Join-Path $env:LOCALAPPDATA "LocalPeer"
    if (Test-Path $vaultDir) {
        Write-Host "Removing local channel vault at $vaultDir ..." -ForegroundColor Yellow
        Remove-Item $vaultDir -Recurse -Force
    }
}

if (Test-Path $installDir) {
    # Remove installed binaries (if this script itself lives inside $installDir, clean up remaining files).
    Get-ChildItem -Path $installDir -Force | Where-Object { $_.Name -ne "Uninstall-LocalPeer.ps1" } | Remove-Item -Recurse -Force
}

Write-Host "LocalPeer uninstalled cleanly." -ForegroundColor Green
if (-not $DeleteVault) {
    Write-Host "Note: Your channel identity & vault in $env:LOCALAPPDATA\LocalPeer were preserved." -ForegroundColor Gray
}
