#!/usr/bin/env bash
# Bangun dist/windows-portable/ dan dist/trade-bot-windows-portable.zip dari macOS/Linux.
#
# Pakai:
#   ./scripts/build-windows-portable.sh
#   WINDOWS_TARGET=x86_64-pc-windows-msvc ./scripts/build-windows-portable.sh
#
# Hasil zip sudah berisi CARA-PAKAI.txt untuk dibaca setelah extract di Windows.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

TARGET="${WINDOWS_TARGET:-x86_64-pc-windows-gnu}"
OUT="${OUT_DIR:-dist}"
WIN="${OUT}/windows-portable"
EXE="target/${TARGET}/release/trade-bot.exe"
GUIDE="${ROOT}/packaging/windows/CARA-PAKAI.txt"

if ! command -v cargo >/dev/null 2>&1; then
  echo "cargo tidak ditemukan. Install Rust dari https://rustup.rs" >&2
  exit 1
fi

if ! command -v zip >/dev/null 2>&1; then
  echo "perintah zip tidak ditemukan." >&2
  exit 1
fi

if [[ ! -f "$GUIDE" ]]; then
  echo "panduan tidak ditemukan: $GUIDE" >&2
  exit 1
fi

if [[ "$TARGET" == *windows-gnu* ]]; then
  if ! command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
    echo "mingw-w64 belum terpasang. Di macOS: brew install mingw-w64" >&2
    exit 1
  fi
fi

if ! rustup target list --installed | grep -qx "$TARGET"; then
  rustup target add "$TARGET"
fi

echo "==> cargo build --release --target ${TARGET}"
cargo build --release --target "$TARGET"

if [[ ! -f "$EXE" ]]; then
  echo "binary Windows tidak terbentuk: $EXE" >&2
  exit 1
fi

echo "==> cargo build --release (host, untuk perintah package-app)"
cargo build --release

echo "==> package-app -> ${OUT}"
./target/release/trade-bot package-app --output-dir "$OUT"

# package-app memilih .exe MSVC bila file itu ada, meski lebih tua dari build GNU.
echo "==> salin ${EXE} -> ${WIN}/trade-bot.exe"
cp -f "$EXE" "${WIN}/trade-bot.exe"

# Notepad Windows membutuhkan CRLF.
awk 'BEGIN{ORS="\r\n"} {sub(/\r$/,""); print}' "$GUIDE" > "${WIN}/CARA-PAKAI.txt"

ZIP="${OUT}/trade-bot-windows-portable.zip"
rm -f "$ZIP"
(cd "$OUT" && zip -r "$(basename "$ZIP")" windows-portable)

echo ""
echo "Folder : ${WIN}"
echo "Zip    : ${ZIP}"
echo "Panduan: ${WIN}/CARA-PAKAI.txt"
