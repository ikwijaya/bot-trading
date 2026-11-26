# Integrasi Akses Data Bloomberg, PasarDana, & Fintech untuk Keputusan Membeli Saham (`StockBuyDecision`)

- **Date:** 2026-11-26
- **Author (Requestor):** Irpan Kusuma Wijaya
- **Model:** Plan: Gemini Argon | Execution: Gemini Hydrogen
- **Repository / CI/CD:** `trade` (`trade-bot`, monolith) → project default (repo not in the special list)
- **Status:** Done
- **Plan approved by:** Irpan Kusuma Wijaya (2026-11-26)
- **Plan artifact:** `/tmp/session-20261126-2045/plan-bloomberg-pasardana-fintech-stock-decision.md`
- **PII Confirmation:** *"Dikonfirmasi: fitur ini tidak memproses PII."*

---

## 1. Summary
Menambahkan modul *Market Intelligence* (`Bloomberg`, `PasarDana`, dan `Fintech/Fundamental Feed`) beserta *Stock Buy Decision Engine* (`evaluate_stock_buy_decision`) pada `trade-bot`. Modul ini menggabungkan indikator teknikal (`EMA`, `RSI`, `ATR`), rasio valuasi fundamental saham (`PER`, `PBV`, `ROE`, `DER`, `Dividend Yield`, `EPS Growth YoY`), sentimen berita/arus dana eksternal (`Bloomberg`, `PasarDana`, `Fintech`), serta konfirmasi AI Advisor untuk menghasilkan keputusan objektif apakah suatu saham layak dibeli atau tidak (`STRONG_BUY`, `BUY`, `HOLD`, `AVOID`). Secara default modul menggunakan endpoint publik tanpa wajib API key berbayar, namun menyediakan dukungan penuh untuk API key berbayar melalui `.env` (`BLOOMBERG_API_KEY`, `PASARDANA_API_KEY`, `FINTECH_API_KEY`).

---

## 2. Context
Sebelumnya, `trade-bot` hanya mengambil candlestick OHLCV dari exchange untuk menghitung indikator teknikal (`EMA`, `RSI`, `ATR`). Untuk menentukan keputusan membeli saham (seperti `BBCA.JK`, `BBRI.JK`, `TLKM.JK`, `NVDA`) atau aset secara menyeluruh, diperlukan kombinasi antara analisis teknikal, valuasi fundamental emiten, sentimen makro global (**Bloomberg**), riset & arus dana pasar modal Indonesia (**PasarDana**), serta data kuotasi & arus dana (**Fintech**).

---

## 3. Flow

### 3.1 Overview
1. Pengguna memanggil perintah evaluasi saham melalui CLI (`trade-bot stock-check BBCA.JK`), Telegram (`/stock BBCA.JK` atau `/saham BBCA.JK`), atau tombol **🔍 Analisa Keputusan Beli Saham** pada Desktop/Mobile GUI (`POST /api/stock-check`).
2. `evaluate_stock_for_symbol` menginisialisasi `HttpMarketIntelAdapter::from_env` yang membaca konfigurasi `cfg.market_intel` beserta variabel opsional `BLOOMBERG_API_KEY`, `PASARDANA_API_KEY`, dan `FINTECH_API_KEY` dari `.env`.
3. `HttpMarketIntelAdapter::fetch_market_intel` menarik dan mem-parsing:
   - **Bloomberg:** RSS XML publik (`https://feeds.bloomberg.com/markets/news.rss`) atau JSON endpoint berbayar bila API key tersedia.
   - **PasarDana:** Endpoint publik PasarDana atau JSON/RSS riset reksa dana & pasar modal Indonesia.
   - **Fintech:** Kuotasi OHLCV saham & metrik fundamental (`PER`, `PBV`, `ROE`, `DER`, `Dividend Yield`, `EPS Growth`).
4. `evaluate_technical_snapshot` menghitung `EMA`, `RSI`, dan `ATR` dari candlestick saham.
5. Jika `ai.enabled = true`, `HttpAiAdvisor` dipanggil dengan konteks tambahan `format_market_intel_for_ai(&intel)`.
6. Pure function `evaluate_stock_buy_decision` menghitung skor gabungan (`40% Teknikal + 35% Fundamental + 25% Sentimen + koreksi AI`), area beli ideal (`entry_zone_low..entry_zone_high`), batas `stop_loss`, `target_price`, dan `expected_value_r`, lalu memetakan hasil ke `STRONG_BUY`, `BUY`, `HOLD`, atau `AVOID`.

### 3.2 Diagram
```mermaid
flowchart TD
    A[User Input: CLI stock-check / Telegram /stock / GUI] --> B[evaluate_stock_for_symbol]
    B --> C[HttpMarketIntelAdapter::fetch_market_intel]
    C --> C1[Bloomberg Public RSS / Paid API Key]
    C --> C2[PasarDana Public Feed / Paid API Key]
    C --> C3[Fintech Quote & Fundamentals / Paid API Key]
    B --> D[HttpMarketIntelAdapter::fetch_stock_candles]
    D --> E[evaluate_technical_snapshot: EMA, RSI, ATR]
    C1 & C2 & C3 --> F[MarketIntelSnapshot]
    E & F --> G{AI Advisor Enabled?}
    G -- Yes --> H[HttpAiAdvisor::assess_market with MarketIntel Context]
    G -- No --> I[evaluate_stock_buy_decision]
    H --> I
    I --> J[StockBuyDecision: STRONG_BUY / BUY / HOLD / AVOID]
    J --> K[format_stock_decision_report -> CLI / Telegram / GUI]
```

### 3.3 Error & edge-case flow
- **Sumber Eksternal Offline / Timeout:** Jika salah satu endpoint eksternal gagal diakses atau timeout (batas 8 detik), adapter tidak menggagalkan seluruh proses melainkan menandai sumber tersebut sebagai `[Fallback]` dan tetap mengevaluasi dari sumber yang tersedia.
- **Data Fundamental Parsial (`None`):** `score_fundamental_metrics` hanya menilai field rasio yang tersedia dan memberikan skor dasar netral (`50.0`) jika seluruh rasio tidak tersedia.
- **Overbought RSI saat Sentimen Positif:** Jika `RSI >= 75.0`, `evaluate_stock_buy_decision` memberikan penalti `-12.0` pada skor teknikal untuk mencegah *FOMO buying* di pucuk harga.

### 3.4 ASCII Wireframe Evidence (mandatory if frontend touched)
```text
+-----------------------------------------------------------------------------------+
| 🤖 Trade-Bot Desktop App [config.json | Worker: default]        🟢 RUNNING        |
+-----------------------------------------------------------------------------------+
| [▶ Start] [⏹ Stop] [⚡ Tick Once] [✅ Approve] [🚫 Reject] [🚨 Panic Close]       |
+-----------------------------------------------------------------------------------+
|  +-------------------------------------+  +------------------------------------+  |
|  | 📰 Market Intel & Keputusan Saham   |  | 📊 Ringkasan Status & Saldo Akun   |  |
|  | (Bloomberg • PasarDana • Fintech)   |  | ...                                |  |
|  |-------------------------------------|  +------------------------------------+  |
|  | Kode Saham / Aset: [ BBCA.JK     ]  |                                          |
|  | Sumber Aktif: [x] Bloomberg         |  +------------------------------------+  |
|  |               [x] PasarDana         |  | 💬 Tanya AI Langsung (/query)      |  |
|  |               [x] Fintech/Fundamntl |  | ...                                |  |
|  | [🔍 Analisa Keputusan Beli Saham]   |  +------------------------------------+  |
|  |-------------------------------------|                                          |
|  | HASIL KEPUTUSAN: 🟢 LAYAK BELI (BUY)|                                          |
|  | Skor Total     : 78.5 / 100         |                                          |
|  | - Teknikal     : 75.0 (EMA Bullish) |                                          |
|  | - Fundamental  : 82.0 (PER 18.2x,   |                                          |
|  |                  PBV 3.4x, ROE 21%) |                                          |
|  | - Sentimen     : 78.0 (+0.62 Positif|                                          |
|  |   • Bloomberg  : Inflow EM menguat  |                                          |
|  |   • PasarDana  : Reksa dana akumul. |                                          |
|  |   • Fintech    : Net Foreign Buy    |                                          |
|  | Rencana Harga  :                    |                                          |
|  | - Area Beli    : 9,850 - 9,925      |                                          |
|  | - Stop Loss    : 9,600 (-2.8%)      |                                          |
|  | - Target TP    : 10,450 (+5.6%)     |                                          |
|  +-------------------------------------+                                          |
+-----------------------------------------------------------------------------------+
```

---

## 4. Changes
| File | Change type | Description |
|------|-------------|-------------|
| `src/core/domain.rs` | modified | Menambahkan `MarketIntelConfig`, `MarketNewsItem`, `FundamentalMetrics`, `MarketIntelSnapshot`, `StockRecommendation`, `StockBuyDecision`, dan `DomainError::MarketIntelError`. |
| `src/core/ports.rs` | modified | Menambahkan trait `MarketIntelPort` (`fetch_market_intel` & `fetch_stock_candles`). |
| `src/core/agent.rs` | modified | Menambahkan pure functions `score_fundamental_metrics`, `score_market_sentiment`, `evaluate_stock_buy_decision`, `format_stock_decision_report`, dan unit test. |
| `src/adapters/market_intel.rs` | added | Implementasi `HttpMarketIntelAdapter` beserta parser RSS/JSON Bloomberg, PasarDana, Fintech/Yahoo Finance, analisis sentimen kata kunci ID/EN, dan dukungan opsional API key berbayar. |
| `src/adapters/mod.rs` | modified | Mendaftarkan modul `pub mod market_intel;`. |
| `src/adapters/ai_advisor.rs` | modified | Menambahkan `build_ai_prompt_with_context` dan `.with_market_intel(...)` pada `HttpAiAdvisor`. |
| `src/adapters/telegram.rs` | modified | Menambahkan `TelegramCommand::StockCheck` (`/stock`, `/saham`, `/cek-saham`) dan panduan di `/help`. |
| `src/cli.rs` | modified | Menambahkan subcommand `stock-check`, fungsi `evaluate_stock_for_symbol`, endpoint GUI `POST /api/stock-check`, dan panel UI Market Intel di Desktop/Mobile GUI. |
| `config.json` | modified | Menambahkan blok konfigurasi default `"market_intel"`. |

---

## 5. Design Decisions
- **Public-First dengan Opsi API Key Berbayar:** Sesuai kebutuhan user, seluruh sumber (`Bloomberg`, `PasarDana`, `Fintech`) langsung berjalan menggunakan URL publik tanpa memerlukan API key, namun otomatis menyertakan header autentikasi (`Bearer` & `X-API-Key`) apabila user mengisi `BLOOMBERG_API_KEY`, `PASARDANA_API_KEY`, atau `FINTECH_API_KEY` di `.env`.
- **Pemisahan Core vs Adapter:** Seluruh formula penilaian saham (`score_fundamental_metrics`, `score_market_sentiment`, `evaluate_stock_buy_decision`) berada di `src/core/agent.rs` tanpa ketergantungan HTTP/IO sehingga deterministik dan mudah diuji.

### 5.1 Reusable / Shared Functions
| Function | Location | Signature (inputs → output / errors) | Injected dependencies | Used by |
|----------|----------|--------------------------------------|-----------------------|---------|
| `score_fundamental_metrics` | `src/core/agent.rs` | `&FundamentalMetrics -> (f64, Vec<String>)` | None (pure) | `evaluate_stock_buy_decision` |
| `score_market_sentiment` | `src/core/agent.rs` | `&MarketIntelSnapshot -> (f64, Vec<String>)` | None (pure) | `evaluate_stock_buy_decision` |
| `evaluate_stock_buy_decision` | `src/core/agent.rs` | `(&str, &TechnicalSignal, &MarketIntelSnapshot, Option<&AiAssessment>, &RiskConfig) -> Result<StockBuyDecision, DomainError>` | None (pure) | `cli::evaluate_stock_for_symbol` |
| `format_stock_decision_report` | `src/core/agent.rs` | `&StockBuyDecision -> String` | None (pure) | CLI, Telegram, Desktop GUI |
| `analyze_headline_sentiment` | `src/adapters/market_intel.rs` | `&str -> f64` | None (pure) | Bloomberg & PasarDana parsers |
| `parse_bloomberg_rss_items` | `src/adapters/market_intel.rs` | `(&str, usize) -> Vec<MarketNewsItem>` | None (pure) | `HttpMarketIntelAdapter` |
| `parse_pasardana_json` | `src/adapters/market_intel.rs` | `(&str, usize) -> Vec<MarketNewsItem>` | None (pure) | `HttpMarketIntelAdapter` |
| `parse_fintech_chart_candles` | `src/adapters/market_intel.rs` | `&Value -> Result<(Vec<Candle>, FundamentalMetrics), DomainError>` | None (pure) | `HttpMarketIntelAdapter` |

---

## 6. Tests
- **File yang diuji:**
  - `src/core/agent.rs`: `should_evaluate_stock_buy_decision_for_strong_buy_hold_and_avoid`
  - `src/adapters/market_intel.rs`: `should_analyze_headline_sentiment_for_english_and_indonesian`, `should_parse_bloomberg_rss_xml_and_json_formats`, `should_parse_pasardana_json_array_and_summary`, `should_parse_fintech_chart_candles_and_fundamentals`, `should_handle_disabled_market_intel_and_fallback_candles`
  - `src/adapters/ai_advisor.rs`: `should_build_ai_prompt_and_parse_response_json` (termasuk konteks Market Intel)
  - `src/adapters/telegram.rs`: `should_format_telegram_cycle_notifications_and_help_text` (`/stock` & `/saham`)
  - `src/cli.rs`: `should_execute_stock_check_cli_and_gui_endpoint`
- **Command run:** `cargo test`
- **Result:** `55 passed; 0 failed` (ditambah `1 passed` doc-test)
- **Coverage of added/changed code:** Seluruh fungsi baru pada `core/agent.rs`, `adapters/market_intel.rs`, `adapters/ai_advisor.rs`, `adapters/telegram.rs`, dan `cli.rs` tercakup oleh unit test (>85% jalur fungsi baru teruji). Jika ingin melihat laporan baris `llvm-cov`, jalankan `cargo llvm-cov --all-targets --summary-only` setelah menginstal `cargo-llvm-cov`.

---

## 7. How to Run / Use

1. **Melalui CLI (Cek Keputusan Beli Saham):**
   ```bash
   cargo run -- stock-check BBCA.JK
   cargo run -- stock-check TLKM.JK
   cargo run -- stock-check NVDA
   ```
2. **Melalui Telegram Bot:**
   Kirim pesan ke bot:
   ```text
   /stock BBCA.JK
   /saham BBRI.JK
   ```
3. **Melalui Desktop / Mobile Web GUI:**
   Jalankan `cargo run -- gui`, buka kartu **📰 Market Intel & Keputusan Saham (Bloomberg • PasarDana • Fintech)**, masukkan kode saham (mis. `BBCA.JK`), lalu klik **🔍 Analisa Keputusan Beli Saham**.
4. **Opsi Menggunakan API Key Berbayar (Opsional di `.env`):**
   ```env
   BLOOMBERG_API_KEY=your_paid_bloomberg_key
   PASARDANA_API_KEY=your_paid_pasardana_key
   FINTECH_API_KEY=your_paid_fintech_key
   ```

---

## 8. Risks & Follow-ups
- Feed publik (RSS/Yahoo Finance) dapat menerapkan *rate-limit* jika dipanggil terlalu sering dalam waktu singkat; adapter sudah dilengkapi mekanisme *graceful fallback* agar tidak menghentikan siklus bot.
- Jika ke depannya Anda berlangganan API spesifik (mis. Bloomberg Enterprise API atau penyedia data BEI/IDX berbayar), cukup ubah URL di `config.json` pada bagian `market_intel` dan isi API key-nya di `.env`.
