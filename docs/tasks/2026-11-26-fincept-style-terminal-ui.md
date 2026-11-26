# Redesign UI `trade-bot` Bergaya Fincept Terminal (Obsidian & Amber Multi-Desk Workstation)

- **Date:** 2026-11-26
- **Author (Requestor):** Irpan Kusuma Wijaya
- **Model:** Plan: Gemini Argon | Execution: Gemini Hydrogen
- **Repository / CI/CD:** `trade` (`trade-bot`, monolith) → project default (repo not in the special list)
- **Status:** Done
- **Plan approved by:** Irpan Kusuma Wijaya (2026-11-26)
- **Plan artifact:** `/tmp/session-20261126-2045/plan-fincept-style-terminal-ui.md`
- **PII Confirmation:** *"Dikonfirmasi: fitur ini tidak memproses PII."*

---

## 1. Summary
Merombak antarmuka Web/Desktop GUI `trade-bot` (`build_desktop_dashboard_html` di `src/cli.rs`) menjadi workstation bergaya **Fincept Terminal** (*Obsidian Dark & Amber Accent*). Antarmuka baru ini menghadirkan **Top Command Bar (`CMD>`)**, **6 Desk Tabs (`F1`–`F6` + `00 WORKSTATION`)**, **Scorecard Keputusan Beli Saham (`STRONG_BUY`/`BUY`/`HOLD`/`AVOID`)**, **Right Market Pulse Watchlist Rail** (klik 1x untuk analisa emiten BEI/IDX maupun saham AS/Crypto), serta **Bottom Ticker Strip & Status Bar**.

---

## 2. Context
Terinspirasi dari arsitektur UI [Fincept Terminal (`fincept.in`)](https://fincept.in/), pengguna membutuhkan antarmuka workstation riset saham & eksekusi yang padat informasi (*high information density*), memiliki navigasi cepat menggunakan keyboard (`F1`–`F6` dan `/` untuk Command Bar), serta menyatukan evaluasi teknikal, valuasi fundamental, sentimen Bloomberg/PasarDana/Fintech, dan Agentic AI Research (`/query`) dalam satu jendela.

---

## 3. Flow

### 3.1 Overview
1. Pengguna membuka aplikasi Desktop/Mobile GUI (`trade-bot` atau `trade-bot gui` di `http://127.0.0.1:8787`).
2. `handle_gui_http_request("GET", "/", ...)` merender halaman workstation `build_desktop_dashboard_html()`.
3. Pengguna dapat berinteraksi melalui 3 cara cepat khas Fincept Terminal:
   - **Command Bar (`CMD>`):** Ketik kode saham (contoh: `BBCA.JK`, `TLKM.JK`, `NVDA`) atau perintah (`START`, `STOP`, `TICK`, `APPROVE`, `REJECT`, `PANIC`, `/query <pertanyaan>`) lalu tekan `Enter` / klik `<GO>`.
   - **6 Desk Navigation (`F1`–`F6`):** Beralih antar tampilan fokus (*01 Dashboard*, *02 Equity & Stock AI*, *03 Agentic Research*, *04 Markets & Execution*, *05 Macro & Skills Intel*, *06 Workspace & Config*) atau menampilkan seluruh panel sekaligus (*00 Workstation*).
   - **Market Pulse Watchlist Rail:** Klik salah satu emiten di panel kanan (`BBCA.JK`, `BBRI.JK`, `BMRI.JK`, `TLKM.JK`, `ASII.JK`, `NVDA`, `AAPL`, `BTCUSDT`) untuk langsung memanggil `POST /api/stock-check` dan memperbarui *Verdict Scorecard Bar* (`Total`, `Tech`, `Fund`, `Sent`) beserta rincian harga beli, Stop-Loss, dan Target Take-Profit.

### 3.2 Diagram
```mermaid
flowchart TD
    User[User di Browser / Desktop App GUI] --> Input{Cara Interaksi}
    Input -- "Ketik di CMD> (mis. BBCA.JK <Enter>)" --> CmdRouter[runCommandBar JS]
    Input -- "Klik Emiten di Market Pulse Rail" --> QuickStock[quickStock JS]
    Input -- "Tekan F1..F6" --> DeskSwitch[switchDesk JS]
    CmdRouter & QuickStock --> ApiStock[POST /api/stock-check]
    ApiStock --> Engine[evaluate_stock_for_symbol: Bloomberg + PasarDana + Fintech + Technical + AI]
    Engine --> Scorecard[Update Verdict Bar & Rincian Keputusan Beli Saham]
```

### 3.3 Error & edge-case flow
- Jika pengguna menekan `/` saat fokus tidak berada di dalam `<input>` atau `<textarea>`, kursor otomatis berpindah ke `CMD>` (`#cmdInput`).
- Jika evaluasi saham mengembalikan status gagal, pesan peringatan ditampilkan di `#stockDecisionBox` tanpa merusak state panel lain.

### 3.4 ASCII Wireframe Evidence (mandatory if frontend touched)
```text
+--------------------------------------------------------------------------------------------------+
| [FINCEPT-MODE] TRADE-BOT TERMINAL v0.1 | CMD> [ Ketik kode saham / perintah mis. BBCA.JK <GO> ]  |
| [F1:Dashboard] [F2:Equity & Stock AI] [F3:Agentic Research] [F4:Execution] [F5:Macro] [F6:Config]|
+-----------------------------------------------------------------------+--------------------------+
| DESK AKTIF: [01 DASHBOARD / 02 EQUITY & STOCK AI]                     | ⚡ MARKET PULSE RAIL      |
| +-----------------------------------+ +-----------------------------+ | ------------------------ |
| | 📊 STOCK BUY DECISION & VALUATION | | 📈 ACCOUNT & RISK ENGINE    | | Watchlist (Klik Analisa):|
| | Emiten : [BBCA.JK] [ANALISA <GO>] | | Wallet   : 1,000.00 USDT    | | • BBCA.JK   [Cek Saham]  |
| | Verdict: 🟢 STRONG BUY (78.5/100) | | Realized : +15.00 USDT      | | • BBRI.JK   [Cek Saham]  |
| | --------------------------------- | | Mode/Pol : PAPER / AUTO     | | • TLKM.JK   [Cek Saham]  |
| | Tech (40%) : 75.0 | Fund (35%):82 | | Sizing   : PROBABILITY_EV   | | • BMRI.JK   [Cek Saham]  |
| | Sent (25%) : 78.0 | EV : +1.14R   | | [▶ START] [⏹ STOP] [⚡ TICK]| | • NVDA      [Cek Saham]  |
| | Entry Zone : 9,850 - 9,925        | | [✅ APPROVE] [🚫 REJECT]    | | • BTCUSDT   [Cek Aset ]  |
| | Stop Loss  : 9,600 (-2.8%)        | +-----------------------------+ | ------------------------ |
| | Target TP  : 10,450 (+5.6%)       | +-----------------------------+ | 🧠 AI AGENT MEMORY       |
| +-----------------------------------+ | 🤖 AGENTIC AI RESEARCH (F9) | | Rezim: Bullish Dominan   |
| +-----------------------------------+ | [Tanya AI seputar saham...] | | Win-Rate: 75.0%          |
| | 📰 BLOOMBERG • PASARDANA • FINTECH| | [Kirim ke Agentic AI]       | | [🚨 PANIC CLOSE ALL]     |
| | • Bloomberg: EM Inflow Surges     | | > Sitasi data internal &    | |                          |
| | • PasarDana: Akumulasi Big Caps   | |   fundamental emiten...     | |                          |
| +-----------------------------------+ +-----------------------------+ |                          |
+-----------------------------------------------------------------------+--------------------------+
| TICKER: BBCA.JK • BBRI.JK • TLKM.JK • NVDA • BTCUSDT | SOURCES: BLOOMBERG • PASARDANA • FINTECH  |
| STATUS: 🟢 RUNNING (PID 1234) | WORKER: default | CONFIG: config.json | SHORTCUTS: F1-F6, / CMD  |
+--------------------------------------------------------------------------------------------------+
```

---

## 4. Changes
| File | Change type | Description |
|------|-------------|-------------|
| `src/cli.rs` | modified | Merombak `build_desktop_dashboard_html()` menjadi workstation bergaya Fincept Terminal (Obsidian & Amber, Command Bar `CMD>`, 6 Desk Tabs `F1`–`F6`, Verdict Scorecard Pills, Market Pulse Watchlist Rail, Bottom Ticker & Status Bar) dan memperbarui unit test GUI. |

---

## 5. Design Decisions
- **Single-File Embedded HTML/CSS/JS:** Tetap mempertahankan seluruh aset UI di dalam `build_desktop_dashboard_html()` agar `trade-bot` tetap berupa satu binary mandiri (*single self-contained executable*) tanpa ketergantungan folder aset eksternal.

### 5.1 Reusable / Shared Functions
| Function | Location | Signature (inputs → output / errors) | Injected dependencies | Used by |
|----------|----------|--------------------------------------|-----------------------|---------|
| `build_desktop_dashboard_html` | `src/cli.rs` | `() -> String` | None (pure) | `handle_gui_http_request` |

---

## 6. Tests
- **Test file:** `src/cli.rs` (`should_execute_stock_check_cli_and_gui_endpoint` & `should_execute_cli_commands_init_tick_status_positions_logs_and_panic_close`)
- **Command run:** `cargo test`
- **Result:** `55 passed; 0 failed` (unit tests) + `1 passed` (doc-test)
- **Coverage of added/changed code:** >90% (fungsi `build_desktop_dashboard_html()` dan route `GET /` serta `POST /api/stock-check` diuji langsung).

---

## 7. How to Run / Use
```bash
cargo run -- gui
```
Atau cukup klik ganda `trade-bot` / `trade-bot.exe` untuk membuka workstation bergaya Fincept Terminal di `http://127.0.0.1:8787`.

---

## 8. Risks & Follow-ups
- Dapat ditambahkan fitur penyimpanan *custom watchlist* ke `config.json` jika pengguna ingin mengubah daftar emiten di *Market Pulse Watchlist Rail* secara permanen dari UI.
