# Panduan Membuat Telegram Bot Token & Chat ID

Dokumen ini menjelaskan cara mendapatkan **`TELEGRAM_BOT_TOKEN`**, **`TELEGRAM_CHAT_ID`**, dan **`TELEGRAM_OWNER_ID`** untuk Trade-Bot, lalu cara memverifikasinya.

> Jangan pernah membagikan token ke orang lain atau mengunggahnya ke repo. Contoh di dokumen ini memakai placeholder.

---

## 1. Buat Bot di BotFather (dapat token)

1. Buka Telegram, cari **@BotFather** (centang biru).
2. Kirim perintah:
   ```text
   /newbot
   ```
3. Isi **nama** bot (bebas, contoh: `Trade Bot Saya`).
4. Isi **username** bot. Harus berakhiran `bot`, contoh: `tradebot_saya_bot`.
5. BotFather membalas dengan token, bentuknya seperti ini:
   ```text
   123456789:AAExampleTelegramBotTokenFromBotFather
   ```
6. Salin token tersebut. Ini adalah nilai untuk `TELEGRAM_BOT_TOKEN`.

Jika token bocor, kirim `/revoke` ke BotFather, pilih bot Anda, lalu simpan token baru.

---

## 2. Dapatkan Chat ID pribadi (DM)

Ada dua cara. Pilih salah satu.

### Cara A: @userinfobot (paling mudah)

1. Cari **@userinfobot** di Telegram.
2. Kirim pesan apa saja, atau `/start`.
3. Bot membalas dengan `Id: 123456789`. Angka itu adalah Chat ID pribadi Anda.

### Cara B: perintah `telegram-whoami` (dari bot Anda sendiri)

1. Buka bot yang baru dibuat di Telegram, lalu kirim `/start`.
2. Pastikan daemon **tidak** sedang berjalan (lihat bagian Troubleshooting, poin 409).
3. Jalankan di folder Trade-Bot:

   Windows (PowerShell / Command Prompt):
   ```powershell
   .\trade-bot.exe telegram-whoami
   ```

   macOS / Linux:
   ```bash
   ./target/release/trade-bot telegram-whoami
   ```

4. Perintah ini membaca pesan terbaru yang masuk ke bot, lalu menampilkan **Owner ID** dan **Group ID** (jika ada).

---

## 3. Dapatkan Chat ID grup (opsional)

Pakai bagian ini jika bot juga ingin mengirim notifikasi ke grup Telegram.

1. Tambahkan bot ke grup.
2. Kirim pesan apa saja di grup.
3. Jalankan `telegram-whoami` seperti di Cara B.
4. Catat Group ID. Angkanya **diawali tanda minus**, contoh: `-1001122334455`.

Bot harus sudah berada di grup dan grup harus sudah menerima pesan sebelum `telegram-whoami` bisa membacanya.

---

## 4. Isi file `.env`

Salin `.env.example` menjadi `.env`, lalu isi:

```env
TELEGRAM_BOT_TOKEN=123456789:AAExampleTelegramBotTokenFromBotFather
TELEGRAM_CHAT_ID=123456789
TELEGRAM_OWNER_ID=123456789
```

Aturan pengisian:

| Variabel | Isi | Keterangan |
|---|---|---|
| `TELEGRAM_BOT_TOKEN` | Token dari BotFather | Wajib jika `telegram.enabled = true` |
| `TELEGRAM_CHAT_ID` | Chat ID DM, dan/atau Group ID | Pisahkan dengan koma tanpa spasi, contoh: `123456789,-1001122334455` |
| `TELEGRAM_OWNER_ID` | Chat ID DM Anda | Opsional. Jika kosong, dipakai ID positif pertama di `TELEGRAM_CHAT_ID` |

Pesan pribadi (DM) dari selain Owner **diabaikan** bot.

Lalu aktifkan Telegram di `config.json`:

```json
"telegram": { "enabled": true }
```

Jika memakai Desktop GUI, Anda juga bisa mengubahnya dari form konfigurasi.

---

## 5. Verifikasi

```powershell
.\trade-bot.exe telegram-test
```

macOS / Linux:
```bash
./target/release/trade-bot telegram-test
```

Jika berhasil, Telegram menerima pesan:

```text
[Trade-Bot Test] Koneksi Bot Telegram berhasil! (Mode: paper, Symbol: BTCUSDT)
```

Pastikan juga `.\trade-bot.exe check-config` menampilkan baris `telegram.credentials` sebagai **LOLOS**.

---

## 6. Troubleshooting

| Gejala | Penyebab umum | Solusi |
|---|---|---|
| `Token Bot Telegram belum diatur` | `TELEGRAM_BOT_TOKEN` kosong atau `.env` tidak terbaca | Isi `.env` di folder yang sama dengan `trade-bot.exe` atau `config.json` |
| `Telegram getUpdates HTTP 401` | Token salah atau sudah di-revoke | Salin ulang token dari BotFather |
| `HTTP 409 Conflict` saat `telegram-whoami` | Daemon sedang polling `getUpdates` | Hentikan daemon (`stop`), lalu jalankan ulang `telegram-whoami` |
| `telegram-whoami` kosong / tidak ada ID | Belum ada pesan masuk ke bot | Kirim `/start` ke bot, atau kirim pesan di grup, lalu coba lagi |
| Bot tidak membalas perintah | Chat ID tidak ada di `TELEGRAM_CHAT_ID` | Tambahkan Chat ID atau Group ID ke `.env` |
| Pesan dari Anda diabaikan | Anda bukan Owner | Isi `TELEGRAM_OWNER_ID` dengan Chat ID DM Anda |
| Grup tidak bisa mengirim perintah | Group ID belum diberi tanda minus | Pastikan Group ID diawali `-` dan dimasukkan ke `TELEGRAM_CHAT_ID` |

---

## 7. Ringkasan langkah

1. BotFather `/newbot` → simpan token.
2. `/start` ke bot, atau pakai @userinfobot → simpan Chat ID.
3. (Opsional) tambahkan bot ke grup → simpan Group ID.
4. Isi `.env`: `TELEGRAM_BOT_TOKEN`, `TELEGRAM_CHAT_ID`, `TELEGRAM_OWNER_ID`.
5. Set `"telegram": { "enabled": true }` di `config.json`.
6. Jalankan `telegram-test` dan `check-config`.
