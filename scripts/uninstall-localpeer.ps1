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

$ErrorActionPreference = "Stop"

Write-Host "Uninstalling LocalPeer..." -ForegroundColor Cyan

# Stop any running LocalPeer tray/app instance first so binaries unlock cleanly.
$running = Get-Process -Name "LocalPeer" -ErrorAction SilentlyContinue
if ($running) {
    foreach ($proc in $running) {
        try { $null = $proc.CloseMainWindow() } catch {}
    }
    Start-Sleep -Milliseconds 600
    Get-Process -Name "LocalPeer" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
}

$installDir = Join-Path $env:LOCALAPPDATA "Programs\LocalPeer"
# Also stop any `localpeerd` spawned from this install folder so uninstall doesn't hit file locks.
Get-Process -Name "localpeerd" -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and $_.Path.StartsWith($installDir, [System.StringComparison]::OrdinalIgnoreCase)
} | Stop-Process -Force -ErrorAction SilentlyContinue
$startMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\LocalPeer"
$desktopDir = [Environment]::GetFolderPath("Desktop")

if (-not [string]::IsNullOrWhiteSpace($desktopDir)) {
    $desktopShortcut = Join-Path $desktopDir "LocalPeer.lnk"
    if (Test-Path $desktopShortcut) { Remove-Item $desktopShortcut -Force -ErrorAction SilentlyContinue }
}
if (Test-Path $startMenuDir) { Remove-Item $startMenuDir -Recurse -Force -ErrorAction SilentlyContinue }

if (Test-Path "HKCU:\Software\Classes\localpeer") {
    Remove-Item -Path "HKCU:\Software\Classes\localpeer" -Recurse -Force -ErrorAction SilentlyContinue
}
if (Test-Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\LocalPeer") {
    Remove-Item -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\LocalPeer" -Recurse -Force -ErrorAction SilentlyContinue
}
Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "LocalPeer" -ErrorAction SilentlyContinue

if ($DeleteVault) {
    $vaultDir = Join-Path $env:LOCALAPPDATA "LocalPeer"
    if (Test-Path $vaultDir) {
        Write-Host "Removing local channel vault at $vaultDir ..." -ForegroundColor Yellow
        Remove-Item $vaultDir -Recurse -Force
    }
}

if (Test-Path $installDir) {
    $resolvedInstall = (Resolve-Path $installDir).Path.TrimEnd("\")
    $resolvedScriptDir = (Resolve-Path $PSScriptRoot).Path.TrimEnd("\")
    if ($resolvedScriptDir -ieq $resolvedInstall) {
        # Invoked from Windows Settings -> Installed Apps (script lives inside `$installDir`):
        # remove all other files now and schedule a tiny deferred cleanup of `$installDir`.
        Get-ChildItem -Path $installDir -Force | Where-Object { $_.Name -ne "Uninstall-LocalPeer.ps1" } | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
        Start-Process -FilePath "cmd.exe" -ArgumentList @("/c", "ping -n 2 127.0.0.1 >nul & rmdir /s /q `"$resolvedInstall`"") -WindowStyle Hidden
    } else {
        Remove-Item -Path $installDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Host "LocalPeer uninstalled cleanly." -ForegroundColor Green
if (-not $DeleteVault) {
    Write-Host "Note: Your channel identity & vault in $env:LOCALAPPDATA\LocalPeer were preserved." -ForegroundColor Gray
}
