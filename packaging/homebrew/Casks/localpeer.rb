cask "localpeer" do
  version "0.8.0"
  # Replace `:no_check` with the exact SHA-256 of `LocalPeer-aarch64-apple-darwin.dmg` from
  # the GitHub Release `SHA256SUMS.txt` when publishing to `ricafort/homebrew-localpeer`.
  sha256 :no_check

  arch arm: "aarch64-apple-darwin"

  url "https://github.com/ricafort/LocalPeer/releases/download/v#{version}/LocalPeer-#{arch}.dmg",
      verified: "github.com/ricafort/LocalPeer/"
  name "LocalPeer"
  desc "Local-first, global P2P creator media app, Studio, and 24/7 seedbox"
  homepage "https://ricafort.github.io/LocalPeer/"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64

  app "LocalPeer.app"
  binary "#{appdir}/LocalPeer.app/Contents/MacOS/localpeerd"

  # Clear browser-inherited quarantine flag only if user prefers unsigned OSS builds without
  # Developer ID notarization; vault data is preserved on standard upgrades.
  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-cr", "#{appdir}/LocalPeer.app"],
                   sudo: false
  end

  zap trash: [
    "~/Library/Application Support/LocalPeer",
    "~/Library/LaunchAgents/io.github.ricafort.LocalPeer.plist",
  ]
end
