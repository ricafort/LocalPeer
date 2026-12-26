# Native Package Manager Manifests (`packaging/`)

Ready-to-publish distribution manifests for **Homebrew Cask** (macOS Apple Silicon) and **`winget`** (Windows `x64`), alongside our zero-admin 1-line installers:

- **macOS:** `curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-macos.sh | sh`
- **Linux (`x86_64`):** `curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-linux.sh | sh`
- **Windows:** `LocalPeer-windows-x86_64.zip` → `Install-LocalPeer.ps1` (or `winget install ricafort.LocalPeer` once merged)

> All versions are automatically validated against `Cargo.toml` by `scripts/check-version-sync.sh` in CI.

---

## 1. Publish Homebrew Tap (`ricafort/homebrew-localpeer`)

1. Download `SHA256SUMS.txt` from the `v0.8.0` GitHub Release and copy the digest for `LocalPeer-aarch64-apple-darwin.dmg`.
2. In your `ricafort/homebrew-localpeer` repository, copy `packaging/homebrew/Casks/localpeer.rb` to `Casks/localpeer.rb` and replace `sha256 :no_check` with:
   ```ruby
   sha256 "<EXACT_64_HEX_DMG_SHA256>"
   ```
3. Users can then install & upgrade with:
   ```bash
   brew tap ricafort/localpeer
   brew install --cask localpeer
   ```

---

## 2. Submit to `microsoft/winget-pkgs`

1. Copy the uppercase SHA-256 digest of `LocalPeer-windows-x86_64.zip` from `SHA256SUMS.txt`:
   ```powershell
   (Get-FileHash .\LocalPeer-windows-x86_64.zip -Algorithm SHA256).Hash
   ```
2. Replace the placeholder `InstallerSha256` inside:
   `packaging/winget/manifests/r/ricafort/LocalPeer/0.8.0/ricafort.LocalPeer.installer.yaml`
3. Validate locally with `winget validate --manifest packaging\winget\manifests\r\ricafort\LocalPeer\0.8.0`.
4. Copy the `manifests/r/ricafort/LocalPeer/0.8.0/` folder into a fork of `https://github.com/microsoft/winget-pkgs` and open a PR titled:
   `New package: ricafort.LocalPeer version 0.8.0`
