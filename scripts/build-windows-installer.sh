#!/usr/bin/env bash
# Bangun Windows Installer NSIS (dist/TradeBot-Setup.exe) dari macOS/Linux.
#
# Pakai:
#   ./scripts/build-windows-installer.sh
#   SKIP_PORTABLE_BUILD=1 ./scripts/build-windows-installer.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

OUT="${OUT_DIR:-dist}"
WIN="${OUT}/windows-portable"
NSI="${ROOT}/packaging/windows/trade-bot.nsi"
INSTALLER="${OUT}/TradeBot-Setup.exe"

if ! command -v makensis >/dev/null 2>&1; then
  echo "makensis (NSIS) belum terpasang. Di macOS: brew install nsis" >&2
  exit 1
fi

if [[ "${SKIP_PORTABLE_BUILD:-0}" != "1" ]]; then
  ./scripts/build-windows-portable.sh
fi

if [[ ! -f "${WIN}/trade-bot.exe" ]]; then
  echo "File ${WIN}/trade-bot.exe tidak ditemukan. Jalankan ./scripts/build-windows-portable.sh terlebih dahulu." >&2
  exit 1
fi

VERSION="$(awk -F'"' '/^version =/{print $2; exit}' Cargo.toml)"
VERSION="${VERSION:-0.1.0}"

echo "==> makensis -> ${INSTALLER} (v${VERSION})"
makensis \
  -DAPP_VERSION="${VERSION}" \
  -DSOURCE_DIR="${ROOT}/${WIN}" \
  -DOUT_FILE="${ROOT}/${INSTALLER}" \
  "$NSI"

echo ""
echo "Installer: ${INSTALLER}"
