# Windows Installer (NSIS TradeBot-Setup.exe)

- **Date:** 2026-12-10
- **Author (Requestor):** irpankusuma
- **Model:** Plan: Auto | Execution: Auto
- **Repository / CI/CD:** trade (monolith, Rust) → project default
- **Status:** Done (`dist/TradeBot-Setup.exe` terbentuk setelah shim Homebrew dipulihkan)
- **Plan approved by:** irpankusuma, 2026-12-10
- **Plan artifact:** /tmp/session-20261210-2236/plan-windows-nsis-installer.md

## 1. Summary
Menambahkan konfigurasi Windows Installer berbasis NSIS (`packaging/windows/trade-bot.nsi`), skrip otomasi `scripts/build-windows-installer.sh`, target `make windows-installer`, dan panduan di `WINDOWS_GUIDE.md` untuk menghasilkan `dist/TradeBot-Setup.exe` langsung dari macOS/Linux.

## 2. Context
Selain paket portable `.zip`, pengguna membutuhkan installer Windows (`.exe`) dengan wizard instalasi, shortcut Desktop & Start Menu, serta Uninstaller resmi di *Add or Remove Programs* tanpa memerlukan hak Administrator.

## 3. Flow
### 3.1 Overview
1. Jalankan `make windows-installer` (memanggil `scripts/build-windows-installer.sh`).
2. Skrip memverifikasi `makensis` tersedia.
3. Skrip menjalankan `./scripts/build-windows-portable.sh` (kecuali `SKIP_PORTABLE_BUILD=1`) agar `dist/windows-portable/` berisi binary terbaru.
4. Skrip membaca versi dari `Cargo.toml` lalu menjalankan `makensis` terhadap `packaging/windows/trade-bot.nsi`.
5. Hasil akhir `dist/TradeBot-Setup.exe` siap dijalankan di Windows; saat di-install, file disalin ke `%LOCALAPPDATA%\TradeBot`, shortcut Desktop & Start Menu dibuat, dan Uninstaller didaftarkan di `HKCU`.

### 3.2 Diagram
```mermaid
flowchart TD
    A[make windows-installer] --> B{makensis ada?}
    B -- tidak --> E[Tampilkan pesan install NSIS & exit 1]
    B -- ya --> C[build-windows-portable.sh]
    C --> D[makensis packaging/windows/trade-bot.nsi]
    D --> F[dist/TradeBot-Setup.exe]
```

### 3.3 Error & edge-case flow
- Jika `makensis` belum terpasang, skrip berhenti cepat dengan pesan `brew install nsis`.
- Saat uninstall di Windows, `RMDir "$INSTDIR"` hanya menghapus folder jika kosong agar file `.env` dan `.trade-bot/` milik user tidak terhapus paksa.

### 3.4 ASCII Wireframe Evidence
N/A (packaging/build script, tidak menyentuh frontend).

## 4. Changes
| File | Change type | Description |
|------|-------------|-------------|
| `packaging/windows/trade-bot.nsi` | added | Script NSIS per-user installer (`%LOCALAPPDATA%\TradeBot`), Desktop/Start Menu shortcuts, dan Uninstaller |
| `scripts/build-windows-installer.sh` | added | Skrip build otomatis `dist/TradeBot-Setup.exe` |
| `Makefile` | modified | Tambah target `windows-installer` |
| `WINDOWS_GUIDE.md` | modified | Tambah bagian cara build `TradeBot-Setup.exe` |
| `docs/tasks/2026-12-10-windows-nsis-installer.md` | added | Dokumentasi task ini |

## 5. Design Decisions
- Memilih **NSIS (`makensis`)** dengan `RequestExecutionLevel user` dan `$LOCALAPPDATA\TradeBot` agar bisa di-build dari macOS dan tidak membutuhkan hak Administrator di Windows (sehingga `config.json`, `.env`, dan `.trade-bot/` dapat ditulis normal).
- Memanggil ulang `scripts/build-windows-portable.sh` agar daftar file di installer selalu sinkron dengan paket portable.

### 5.1 Reusable / Shared Functions
N/A (skrip packaging).

## 6. Tests
- `bash -n scripts/build-windows-installer.sh` → **passed** (syntax valid).
- `./scripts/build-windows-installer.sh` (tanpa `makensis`) → **passed** (keluar bersih dengan pesan `makensis (NSIS) belum terpasang. Di macOS: brew install nsis`).
- Shim Homebrew yang terhapus (`shims/shared/curl`, `shims/shared/git`, dan 4 file lain) dikembalikan dari git Homebrew. `brew --version` kembali menampilkan Homebrew 7.0.13.
- `brew install nsis` → **berhasil** (`makensis` 3.13).
- `make windows-installer` → **berhasil**. `file dist/TradeBot-Setup.exe` = `PE32 executable (GUI) Intel 80386, Nullsoft Installer`, ukuran 4.2 MB.

## 7. How to Run / Use
Setelah memperbaiki Homebrew atau memasang NSIS (`makensis`):
```bash
brew install nsis
make windows-installer
# Output: dist/TradeBot-Setup.exe
```

## 8. Risks & Follow-ups
- Binary installer belum di-code-sign, sehingga Windows SmartScreen dapat menampilkan peringatan (*More info → Run anyway*).
- `brew` sempat mencoba reinstall `pkgconf` dan menolak karena Xcode 26.2 dianggap terlalu lama. Itu tidak menghalangi bottle `makensis`.
