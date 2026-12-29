# LocalPeer 1-Command Windows Installer (No Admin Required · Fail-Closed SHA-256 Verification)
#
# Why this installer exists:
# Gives Windows x86_64 users parity with macOS (`install-macos.sh`) and Linux (`install-linux.sh`):
# downloads the official GitHub Release zip over TLS 1.2+, verifies SHA-256 against `SHA256SUMS.txt`
# before extracting anything, and delegates per-user installation (Start Menu, Desktop shortcut,
# `localpeer://` URI handler, Apps & Features entry) to the bundled `Install-LocalPeer.ps1`.
#
# Usage (PowerShell 5.1+):
#   irm https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-windows.ps1 | iex
#   .\scripts\install-windows.ps1 [-Version v0.9.0] [-NoLaunch]
param(
    [string]$Version = "",
    [switch]$NoLaunch,
    [switch]$NoDesktopShortcut
)

$ErrorActionPreference = "Stop"

# Enforce TLS 1.2+ on Windows PowerShell 5.1 where older defaults can fail GitHub HTTPS handshakes.
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {}

# Validate `-Version` strictly against semver tag format so crafted input cannot inject
# path traversal (`../`) or query parameters into the GitHub Releases download URL.
if (-not [string]::IsNullOrWhiteSpace($Version)) {
    if ($Version -notmatch '^v[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$') {
        throw "Invalid -Version '$Version' (expected tag like v0.9.0)."
    }
}

$repo = "ricafort/LocalPeer"
$asset = "LocalPeer-windows-x86_64.zip"
if ([string]::IsNullOrWhiteSpace($Version)) {
    $baseUrl = "https://github.com/$repo/releases/latest/download"
} else {
    $baseUrl = "https://github.com/$repo/releases/download/$Version"
}

$workDir = Join-Path ([System.IO.Path]::GetTempPath()) ("localpeer-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $workDir -Force | Out-Null

try {
    $zipPath = Join-Path $workDir $asset
    $sumsPath = Join-Path $workDir "SHA256SUMS.txt"

    Write-Host "Downloading $asset from $baseUrl ..." -ForegroundColor Cyan
    Invoke-WebRequest -Uri "$baseUrl/$asset" -OutFile $zipPath -UseBasicParsing

    Write-Host "Verifying SHA-256 checksum against $baseUrl/SHA256SUMS.txt ..." -ForegroundColor Cyan
    Invoke-WebRequest -Uri "$baseUrl/SHA256SUMS.txt" -OutFile $sumsPath -UseBasicParsing

    $expectedSha = $null
    foreach ($line in (Get-Content -Path $sumsPath)) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^([0-9a-fA-F]{64})\s+\*?(.+)$') {
            $hash = $Matches[1].ToLowerInvariant()
            $file = $Matches[2].Trim()
            if ($file -eq $asset) {
                $expectedSha = $hash
                break
            }
        }
    }

    # Fail-closed: never extract or execute an archive whose checksum is missing or mismatched.
    if ([string]::IsNullOrWhiteSpace($expectedSha)) {
        throw "SHA256SUMS.txt did not contain a valid 64-hex SHA-256 entry for $asset. Refusing unverified install."
    }

    $actualSha = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualSha -ne $expectedSha) {
        throw "SHA-256 mismatch for $asset! Expected: $expectedSha  Actual: $actualSha"
    }
    Write-Host "Verified SHA-256: $actualSha" -ForegroundColor Green

    $extractDir = Join-Path $workDir "extracted"
    Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force

    $installer = Get-ChildItem -Path $extractDir -Recurse -Filter "Install-LocalPeer.ps1" | Select-Object -First 1
    if (-not $installer) {
        throw "Extracted archive did not contain Install-LocalPeer.ps1."
    }

    $installArgs = @{}
    if (-not $NoLaunch) {
        $installArgs["LaunchAfterInstall"] = $true
    }
    if ($NoDesktopShortcut) {
        $installArgs["NoDesktopShortcut"] = $true
    }

    Write-Host "Running per-user installer (no Administrator required)..." -ForegroundColor Cyan
    & $installer.FullName @installArgs
} finally {
    if (Test-Path $workDir) {
        Remove-Item -Path $workDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
