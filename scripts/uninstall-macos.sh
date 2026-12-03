#!/bin/sh
# LocalPeer macOS Uninstaller
#
# Safety invariant:
# By default, removes ONLY LocalPeer.app, the Login LaunchAgent plist, and the
# `localpeerd` CLI symlink—preserving `~/Library/Application Support/LocalPeer`
# so your Ed25519 channel keypair and video vault are NEVER accidentally destroyed.
# Pass `--delete-vault` only if you explicitly want to erase local channel data too.
#
# Usage:
#   ./scripts/uninstall-macos.sh [--delete-vault]

set -eu

DELETE_VAULT=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --delete-vault)
      DELETE_VAULT=1
      shift
      ;;
    -h|--help)
      sed -n '2,11p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

if [ "$(uname -s)" != "Darwin" ]; then
  echo "Error: scripts/uninstall-macos.sh is for macOS (Darwin) only." >&2
  exit 1
fi

echo "Uninstalling LocalPeer..."

# Stop running LocalPeer app instance cleanly before removing the bundle.
pkill -x "LocalPeer" 2>/dev/null || true
sleep 0.3 || true

# Remove login autostart LaunchAgent if configured.
PLIST="${HOME}/Library/LaunchAgents/io.localpeer.agent.plist"
if [ -f "${PLIST}" ]; then
  launchctl bootout "gui/$(id -u)" "${PLIST}" 2>/dev/null || true
  rm -f "${PLIST}"
fi

# Remove installed LocalPeer.app bundle(s).
for app_path in "/Applications/LocalPeer.app" "${HOME}/Applications/LocalPeer.app"; do
  if [ -d "${app_path}" ]; then
    if [ ! -w "$(dirname "${app_path}")" ]; then
      echo "Warning: cannot remove ${app_path} without write permission (re-run with sudo or drag to Trash)." >&2
      continue
    fi
    echo "Removing ${app_path}..."
    rm -rf "${app_path}"
  fi
done

# Remove localpeerd CLI symlinks if they point into LocalPeer.app.
for link_path in "/usr/local/bin/localpeerd" "${HOME}/.local/bin/localpeerd"; do
  if [ -L "${link_path}" ]; then
    target="$(readlink "${link_path}" || true)"
    case "${target}" in
      *LocalPeer.app*)
        rm -f "${link_path}"
        ;;
    esac
  fi
done

VAULT_DIR="${HOME}/Library/Application Support/LocalPeer"
if [ "${DELETE_VAULT}" -eq 1 ]; then
  if [ -d "${VAULT_DIR}" ]; then
    echo "Removing local channel vault at ${VAULT_DIR}..."
    rm -rf "${VAULT_DIR}"
  fi
else
  echo "Note: Your channel identity & vault in ${VAULT_DIR} were preserved."
fi

echo "LocalPeer uninstalled cleanly."

