# Panduan Membuat Telegram Bot Token & Chat ID

- **Date:** 2026-12-10
- **Author (Requestor):** irpankusuma
- **Model:** Plan: (model sesi ini) | Execution: (model sesi ini)
- **Repository / CI/CD:** trade (monolith, proyek Rust) → project default (tidak ada perubahan pipeline)
- **Status:** Done
- **Plan approved by:** irpankusuma, 2026-12-10 (opsi: panduan file terpisah, tanpa perubahan kode)
- **Plan artifact:** /tmp/session-20261210-2236/plan-telegram-bot-setup-guide.md

## 1. Summary
Membuat panduan pengguna `TELEGRAM_GUIDE.md` untuk mendapatkan bot token dari BotFather, Chat ID pribadi dan grup, serta Owner ID, lalu memverifikasinya dengan `telegram-test`. Tidak ada perubahan kode.

## 2. Context
Pengguna perlu mengisi `TELEGRAM_BOT_TOKEN`, `TELEGRAM_CHAT_ID`, dan `TELEGRAM_OWNER_ID`. Repo sudah menyediakan perintah `telegram-test` dan `telegram-whoami` (`src/cli.rs`) dan adapter `discover_chats` (`src/adapters/telegram.rs`), tetapi belum ada panduan langkah demi langkah.

## 3. Flow
### 3.1 Overview
1. Pengguna membuat bot di BotFather (`/newbot`) dan menyimpan token.
2. Pengguna mengirim `/start` ke bot, atau memakai @userinfobot, untuk Chat ID pribadi.
3. Opsional: menambahkan bot ke grup, lalu menjalankan `telegram-whoami` untuk Group ID.
4. Pengguna mengisi `.env` dan mengaktifkan `telegram.enabled` di `config.json`.
5. Pengguna menjalankan `telegram-test` dan `check-config` untuk verifikasi.

### 3.2 Diagram
```mermaid
flowchart TD
    A[BotFather /newbot] --> B[Simpan TELEGRAM_BOT_TOKEN]
    B --> C[/start ke bot atau @userinfobot]
    C --> D[telegram-whoami: Owner ID / Group ID]
    D --> E[Isi .env dan telegram.enabled]
    E --> F{telegram-test}
    F -- sukses --> G[check-config LOLOS]
    F -- gagal --> H[Lihat Troubleshooting]
```

### 3.3 Error & edge-case flow
- `HTTP 409 Conflict` terjadi jika daemon sedang long-polling `getUpdates`. Solusi: hentikan daemon sebelum `telegram-whoami`.
- `telegram-whoami` kosong jika belum ada pesan masuk.
- Pesan DM dari selain owner diabaikan oleh bot.

### 3.4 ASCII Wireframe Evidence
N/A (dokumentasi, tidak menyentuh frontend).

## 4. Changes
| File | Change type | Description |
|------|-------------|-------------|
| `TELEGRAM_GUIDE.md` | added | Panduan langkah demi langkah Telegram Bot setup dan troubleshooting |
| `docs/tasks/2026-12-10-telegram-bot-setup-guide.md` | added | Dokumen tugas ini |

## 5. Design Decisions
- Panduan dibuat sebagai file terpisah (`TELEGRAM_GUIDE.md`), mengikuti pola `WINDOWS_GUIDE.md`, atas pilihan pengguna.
- Tidak ada perubahan kode. Unit test tidak berlaku karena hanya dokumentasi (dikonfirmasi pengguna lewat plan).

### 5.1 Reusable / Shared Functions
N/A (tidak ada fungsi baru).

## 6. Tests
- Verifikasi: `./target/release/trade-bot --help | grep -i telegram` menampilkan `telegram-test` dan `telegram-whoami` (cocok dengan panduan).
- Belum dijalankan end-to-end karena butuh token Telegram asli.
- Tidak ada unit test baru (dokumentasi saja, sesuai plan).

## 7. How to Run / Use
Baca `TELEGRAM_GUIDE.md` di root repo.

## 8. Risks & Follow-ups
- Jika perilaku `telegram-whoami` atau pesan error Telegram berubah, panduan perlu diperbarui.
- Pengguna tidak membagikan token saat setup. Jika kelak bocor, revoke lewat BotFather.
