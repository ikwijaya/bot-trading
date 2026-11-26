use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};

use crate::adapters::ai_advisor::{build_ai_query_messages, HttpAiAdvisor};
use crate::adapters::binance::{resolve_binance_base_url, BinanceFuturesClient};
use crate::adapters::daemon::{
    append_log_line, is_pid_alive, read_pid_file, read_recent_logs, spawn_background_daemon,
    stop_background_daemon,
};
use crate::adapters::market_intel::{format_market_intel_for_ai, HttpMarketIntelAdapter};
use crate::adapters::paper::PaperExchangeAdapter;
use crate::adapters::state_store::{
    load_config_file, load_dotenv_file, save_config_file, JsonStateStore, SystemClock,
};
use crate::adapters::telegram::{
    evaluate_telegram_access, format_telegram_cycle_notification, format_telegram_help,
    format_telegram_whoami_report, parse_telegram_command, sanitize_group_non_pii,
    TelegramAccessDecision, TelegramBotAdapter, TelegramCommand,
};
use crate::core::agent::{
    evaluate_stock_buy_decision, format_skills_markdown, format_stock_decision_report, AgentEngine,
};
use crate::core::domain::{
    BotConfig, BotState, CycleReport, DecisionPolicy, DomainError, ExchangeProvider, ExecutionMode,
    OrderFill, SignalAction, SizingMode, StockBuyDecision,
};
use crate::core::indicators::evaluate_technical_snapshot;
use crate::core::ports::{AiAdvisorPort, ExchangePort, MarketIntelPort, NotifierPort, StateStorePort};
use crate::core::risk::validate_config_requirements;

/// Multi-Exchange Futures Hybrid Trading Bot Agent CLI (Binance, Bybit, OKX).
#[derive(Debug, Parser)]
#[command(
    name = "trade-bot",
    version,
    about = "Multi-Exchange Futures Hybrid Trading Bot Agent (CLI & Background Daemon)"
)]
pub struct Cli {
    /// Path to configuration file (.json or SQLite .db / .sqlite / .sqlite3).
    #[arg(short, long, default_value = "config.json", global = true)]
    pub config: PathBuf,

    /// Worker instance identifier for safe multi-worker isolation (default: "default").
    #[arg(short = 'w', long, default_value = "default", global = true)]
    pub worker_id: String,

    /// Subcommand to execute (defaults to launching the Desktop App GUI when omitted/double-clicked).
    #[command(subcommand)]
    pub command: Option<Commands>,
}

/// Supported CLI subcommands.
#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Commands {
    /// Generate a default config.toml file.
    InitConfig {
        /// Overwrite existing config file if present.
        #[arg(short, long, default_value_t = false)]
        force: bool,
    },

    /// Start the trading bot agent (defaults to background daemon mode).
    Start {
        /// Run in background daemon mode (default: true unless --foreground is set).
        #[arg(short, long, default_value_t = true)]
        daemon: bool,

        /// Run in foreground terminal instead of spawning background daemon.
        #[arg(long, default_value_t = false)]
        foreground: bool,
    },

    /// Stop the running background trading bot daemon.
    Stop,

    /// Show current daemon process status, balance, and latest agent decision.
    Status,

    /// List open futures positions and recent order fills.
    Positions,

    /// Show recent lines from the background daemon log file.
    Logs {
        /// Number of recent log lines to display.
        #[arg(short = 'n', long, default_value_t = 30)]
        lines: usize,

        /// Follow log output in real time (Press Ctrl+C to exit).
        #[arg(short = 'f', long, default_value_t = false)]
        follow: bool,
    },

    /// Interactive live terminal dashboard showing spinner, heartbeat, positions, and logs.
    Monitor {
        /// Refresh interval in milliseconds.
        #[arg(short, long, default_value_t = 1000)]
        refresh_ms: u64,

        /// Optional maximum frames to render before exiting (useful for non-interactive/test runs).
        #[arg(long)]
        max_frames: Option<usize>,
    },

    /// Approve and execute the currently held pending order proposal (when decision_policy = 'confirm_by_chat').
    Approve,

    /// Reject and clear the currently held pending order proposal.
    Reject,

    /// Emergency action: stop daemon and immediately market-close all open positions.
    PanicClose,

    /// Execute a single evaluation cycle immediately and print the report.
    TickOnce,

    /// Display detailed reference and current values for all configuration keys.
    ConfigInfo,

    /// Display the continuously learned AI & market skills document (`skills.md` / `/actual-skill`).
    ActualSkill,

    /// Validate whether the active config file (.json or .db) and environment keys meet all requirements.
    CheckConfig,

    /// Interactive setup wizard to configure config path (.json or SQLite .db), exchange, mode, and limits.
    Wizard {
        /// Run non-interactively using default/preset values (useful for automation & tests).
        #[arg(long, default_value_t = false)]
        non_interactive: bool,
    },

    /// Ask the internal AI assistant directly about bot status, trading data, skills.md, and logs (`/query <text>`).
    Query {
        /// Question text for the AI assistant.
        #[arg(required = true)]
        prompt: Vec<String>,
    },

    /// Evaluate whether to buy or avoid a stock/asset using Bloomberg, PasarDana, Fintech fundamentals & Technicals.
    StockCheck {
        /// Stock or asset ticker symbol (e.g. `BBCA.JK`, `BBRI.JK`, `TLKM.JK`, `NVDA`, or defaults to config `symbol`).
        symbol: Option<String>,
    },

    /// Launch the built-in Desktop & Mobile Web App GUI dashboard (auto-launched when double-clicking `trade-bot.exe`).
    Gui {
        /// Bind host address (`0.0.0.0` allows iPhone/Android on the same Wi-Fi to connect; `127.0.0.1` for local only).
        #[arg(long, default_value = "0.0.0.0")]
        host: String,

        /// Local port for the Desktop App GUI server.
        #[arg(short, long, default_value_t = 8787)]
        port: u16,

        /// Do not automatically open the desktop window / browser on startup.
        #[arg(long, default_value_t = false)]
        no_open: bool,
    },

    /// Package clickable macOS Desktop App (`TradeBot.app`), Windows `.exe` (`windows-portable/`), and Android Termux (`android-termux/`).
    PackageApp {
        /// Output directory for packaged bundles (`TradeBot.app`, `windows-portable/`, and `android-termux/`).
        #[arg(short, long, default_value = "dist")]
        output_dir: PathBuf,
    },

    /// Send a test message to the configured Telegram Bot to verify connectivity.
    TelegramTest,

    /// Automatically discover and display your personal Owner ID and Group IDs from recent Telegram messages.
    TelegramWhoami,

    /// Internal worker loop invoked by the background daemon spawner.
    #[command(hide = true)]
    RunWorker,
}

/// Formats a complete reference of every configuration key in `config.json` alongside its active value.
pub fn format_config_keys_reference(cfg: &BotConfig) -> String {
    format!(
        "=== Referensi Parameter Konfigurasi (config.json) ===\n\n\
         [1. Pengaturan Umum (Root)]\n\
         - mode                          : '{}' (Mode eksekusi: 'paper' simulasi lokal, 'testnet' Binance Testnet, 'live' Binance Mainnet)\n\
         - symbol                        : '{}' (Pasangan kontrak USDⓈ-M Futures, misal 'BTCUSDT', 'ETHUSDT')\n\
         - interval                      : '{}' (Timeframe candlestick klines, misal '1m', '5m', '15m', '1h')\n\
         - kline_limit                   : {} (Jumlah bar candlestick historis yang diambil setiap siklus untuk perhitungan indikator)\n\
         - poll_interval_secs            : {} (Jeda waktu dalam detik antar siklus evaluasi di background daemon)\n\
         - data_dir                      : '{}' (Direktori penyimpanan bot_state.json, bot.pid, dan bot.log)\n\n\
         [2. Pengaturan Strategi & Kebijakan Keputusan (strategy.*)]\n\
         - strategy.decision_policy      : '{}' (Kebijakan eksekusi: 'auto' otomatis beli, 'confirm_by_chat' tahan & minta konfirmasi via chat/CLI, 'skip' lewati eksekusi)\n\
         - strategy.fast_ema_period      : {} (Periode Exponential Moving Average cepat untuk deteksi arah tren jangka pendek)\n\
         - strategy.slow_ema_period      : {} (Periode Exponential Moving Average lambat sebagai baseline tren utama)\n\
         - strategy.rsi_period           : {} (Periode Relative Strength Index untuk mengukur kejenuhan momentum harga)\n\
         - strategy.rsi_overbought       : {:.1} (Batas atas RSI; sinyal LONG diblokir jika RSI >= nilai ini karena rawan koreksi)\n\
         - strategy.rsi_oversold         : {:.1} (Batas bawah RSI; sinyal SHORT diblokir jika RSI <= nilai ini karena rawan rebound)\n\
         - strategy.atr_period           : {} (Periode Average True Range untuk mengukur volatilitas rata-rata per candle)\n\
         - strategy.min_confidence       : {:.2} (Ambang batas skor keyakinan minimum 0.0..1.0 agar sinyal dieksekusi menjadi order)\n\n\
         [3. Manajemen Risiko, Batas Pembelian & Probabilitas Anti-Rugi (risk.*)]\n\
         - risk.sizing_mode              : '{}' (Mode ukuran order: 'probability_ev' probabilitas & Half-Kelly, 'risk_pct' % risiko, 'max_balance' sesuai saldo maks, 'fixed_min' nominal minimum)\n\
         - risk.min_order_usdt           : {:.2} (Batas minimum nilai pembelian notional per order dalam USDT)\n\
         - risk.max_order_usdt           : {:.2} (Batas maksimum nilai pembelian notional per order dalam USDT; 0.0 = otomatis ikut saldo & leverage)\n\
         - risk.require_positive_ev      : {} (Wajibkan Expected Value > 0 dan win probability > break-even win rate setelah fee agar tidak rugi secara matematis)\n\
         - risk.leverage                 : {}x (Target pengungkit/leverage yang digunakan saat membuka posisi Futures)\n\
         - risk.max_leverage             : {}x (Batas pengaman maksimum leverage yang diizinkan oleh Risk Engine)\n\
         - risk.risk_per_trade_pct       : {:.4} (Persentase saldo tersedia yang dipertaruhkan per transaksi, misal 0.01 = 1%)\n\
         - risk.atr_sl_multiplier        : {:.2} (Kelipatan ATR untuk jarak harga Stop-Loss otomatis dari harga entry)\n\
         - risk.atr_tp_multiplier        : {:.2} (Kelipatan ATR untuk jarak harga Take-Profit otomatis dari harga entry)\n\
         - risk.max_daily_drawdown_pct   : {:.4} (Circuit breaker penurunan ekuitas harian maksimum, misal 0.05 = 5%)\n\
         - risk.max_open_positions       : {} (Jumlah maksimum posisi terbuka secara bersamaan)\n\
         - risk.initial_paper_balance_usdt: {:.2} (Saldo awal virtual USDT khusus untuk mode 'paper')\n\n\
         [4. AI / LLM Market Advisor Opsional (ai.*)]\n\
         - ai.enabled                    : {} (Aktifkan/nonaktifkan modul konfirmasi sinyal & tanya jawab /query menggunakan LLM)\n\
         - ai.endpoint_url               : '{}' (URL endpoint HTTP Chat Completions kompatibel OpenAI)\n\
         - ai.model                      : '{}' (Nama model LLM yang digunakan untuk analisis konteks indikator)\n\
         - ai.api_key_env                : '{}' (Nama environment variable di .env yang menyimpan API key LLM)\n\
         - ai.system_prompt_env          : '{}' (Nama environment variable di .env untuk custom system prompt asisten /query)\n\
         - ai.weight                     : {:.2} (Bobot kontribusi skor AI 0.0..1.0 saat digabungkan dengan sinyal teknikal)\n\n\
         [5. Koneksi Multi-Exchange Futures (exchange.*)]\n\
         - exchange.provider             : '{}' (Provider bursa Futures: 'binance', 'bybit', atau 'okx')\n\
         - exchange.api_key_env          : '{}' (Nama environment variable di .env untuk Exchange API Key)\n\
         - exchange.api_secret_env       : '{}' (Nama environment variable di .env untuk Exchange API Secret)\n\
         - exchange.testnet_base_url     : '{}' (Base URL REST API Futures Testnet)\n\
         - exchange.live_base_url        : '{}' (Base URL REST API Futures Mainnet)\n\
         - exchange.recv_window_ms       : {} (Toleransi waktu request bertanda tangan HMAC-SHA256 dalam milidetik)\n\n\
         [6. Integrasi Monitoring Bot Telegram (telegram.*)]\n\
         - telegram.enabled              : {} (Aktifkan/nonaktifkan notifikasi & kontrol via Bot Telegram)\n\
         - telegram.bot_token_env        : '{}' (Nama environment variable di .env untuk token Bot Telegram dari @BotFather)\n\
         - telegram.chat_id_env          : '{}' (Nama environment variable di .env untuk Chat ID pengguna yang diotorisasi)\n\
         - telegram.api_base_url         : '{}' (Base URL API Telegram Bot)\n\
         - telegram.notify_on_trade      : {} (Kirim notifikasi otomatis ke Telegram setiap ada eksekusi order / penutupan posisi)\n\
         - telegram.notify_on_cycle      : {} (Kirim laporan ringkas ke Telegram pada setiap siklus evaluasi)\n\
         - telegram.listen_commands      : {} (Aktifkan polling perintah interaktif /status, /positions, /actual-skill, /approve, /reject, /logs, /config, /panic dari Telegram)\n",
        cfg.mode,
        cfg.symbol,
        cfg.interval,
        cfg.kline_limit,
        cfg.poll_interval_secs,
        cfg.data_dir,
        cfg.strategy.decision_policy,
        cfg.strategy.fast_ema_period,
        cfg.strategy.slow_ema_period,
        cfg.strategy.rsi_period,
        cfg.strategy.rsi_overbought,
        cfg.strategy.rsi_oversold,
        cfg.strategy.atr_period,
        cfg.strategy.min_confidence,
        cfg.risk.sizing_mode,
        cfg.risk.min_order_usdt,
        cfg.risk.max_order_usdt,
        cfg.risk.require_positive_ev,
        cfg.risk.leverage,
        cfg.risk.max_leverage,
        cfg.risk.risk_per_trade_pct,
        cfg.risk.atr_sl_multiplier,
        cfg.risk.atr_tp_multiplier,
        cfg.risk.max_daily_drawdown_pct,
        cfg.risk.max_open_positions,
        cfg.risk.initial_paper_balance_usdt,
        cfg.ai.enabled,
        cfg.ai.endpoint_url,
        cfg.ai.model,
        cfg.ai.api_key_env,
        cfg.ai.system_prompt_env,
        cfg.ai.weight,
        cfg.exchange.provider,
        cfg.exchange.api_key_env,
        cfg.exchange.api_secret_env,
        cfg.exchange.testnet_base_url,
        cfg.exchange.live_base_url,
        cfg.exchange.recv_window_ms,
        cfg.telegram.enabled,
        cfg.telegram.bot_token_env,
        cfg.telegram.chat_id_env,
        cfg.telegram.api_base_url,
        cfg.telegram.notify_on_trade,
        cfg.telegram.notify_on_cycle,
        cfg.telegram.listen_commands,
    )
}

/// Returns a deterministic Braille spinner character for a given animation step.
pub fn spinner_glyph(step: usize) -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    FRAMES[step % FRAMES.len()]
}

/// Formats an elapsed time duration between `from_ms` and `now_ms` into a concise human-readable string.
pub fn format_elapsed_duration(from_ms: Option<i64>, now_ms: i64) -> String {
    let Some(start) = from_ms else {
        return "never".to_string();
    };
    let diff_secs = ((now_ms - start).max(0)) / 1_000;
    let hours = diff_secs / 3_600;
    let mins = (diff_secs % 3_600) / 60;
    let secs = diff_secs % 60;

    if hours > 0 {
        format!("{}h {}m {}s", hours, mins, secs)
    } else if mins > 0 {
        format!("{}m {}s", mins, secs)
    } else {
        format!("{}s", secs)
    }
}

/// Renders a single interactive terminal dashboard frame showing live process activity, spinner, state, and recent logs.
pub fn format_live_dashboard_frame(
    cfg: &BotConfig,
    state: &BotState,
    live_pid: Option<u32>,
    recent_logs: &[String],
    step: usize,
    now_ms: i64,
) -> String {
    let glyph = spinner_glyph(step);
    let (status_badge, activity_hint) = match live_pid {
        Some(pid) => (
            format!("{} [ACTIVE / RUNNING] (PID: {})", glyph, pid),
            format!(
                "Bot sedang memproses di background setiap {}s (Last tick: {} ago | Uptime: {})",
                cfg.poll_interval_secs,
                format_elapsed_duration(state.last_tick_ms, now_ms),
                format_elapsed_duration(state.started_at_ms, now_ms)
            ),
        ),
        None => (
            "■ [STOPPED]".to_string(),
            "Daemon belum berjalan. Jalankan 'trade-bot start --daemon' untuk memulai."
                .to_string(),
        ),
    };

    let decision_str = match &state.last_decision {
        Some(d) => format!(
            "{:?} (conf {:.2}) — {}",
            d.action, d.confidence, d.technical_reason
        ),
        None => "Waiting for first evaluation cycle...".to_string(),
    };

    let pending_str = match &state.pending_order {
        Some(p) => format!(
            "MENUNGGU KONFIRMASI: {:?} {} qty={:.3} (~{:.2} USDT) @ {:.2} | WinProb={:.1}% (EV={:+.2}R) -> Ketik /approve atau 'trade-bot approve'",
            p.request.position_side,
            p.request.symbol,
            p.request.quantity,
            p.notional_usdt,
            p.request.entry_price,
            p.probability.win_probability * 100.0,
            p.probability.expected_value_r
        ),
        None => "Tidak ada order tertahan".to_string(),
    };

    let mut out = format!(
        "========================================================================\n\
         {}  TRADE-BOT LIVE ACTIVITY MONITOR  (Tekan Ctrl+C untuk keluar monitor)\n\
         ========================================================================\n\
         Status Proses   : {}\n\
         Info Aktivitas  : {}\n\
         Mode & Market   : {} | {} ({}) | Leverage {}x | Policy: {} | Sizing: {}\n\
         Wallet Balance  : {:.2} USDT (Start: {:.2} USDT | Realized PnL: {:+.2} USDT)\n\
         Total Trades    : {} | Open Positions: {}\n\
         Sinyal Terakhir : {}\n\
         Pending Order   : {}\n\
         ------------------------------------------------------------------------\n\
         [Posisi Futures Aktif]\n",
        glyph,
        status_badge,
        activity_hint,
        cfg.mode,
        cfg.symbol,
        cfg.interval,
        cfg.risk.leverage,
        cfg.strategy.decision_policy,
        cfg.risk.sizing_mode,
        state.current_balance_usdt,
        state.day_start_balance_usdt,
        state.realized_pnl_usdt,
        state.total_trades,
        state.open_positions.len(),
        decision_str,
        pending_str
    );

    if state.open_positions.is_empty() {
        out.push_str("  (Tidak ada posisi terbuka saat ini)\n");
    } else {
        for pos in &state.open_positions {
            out.push_str(&format!(
                "  • {} {:?} qty={:.3} | Entry={:.2} | Mark={:.2} | uPnL={:+.2} USDT | SL={:?} | TP={:?}\n",
                pos.symbol,
                pos.side,
                pos.quantity,
                pos.entry_price,
                pos.mark_price,
                pos.unrealized_pnl,
                pos.stop_loss,
                pos.take_profit
            ));
        }
    }

    out.push_str("------------------------------------------------------------------------\n");
    out.push_str("[Live Stream Log Aktivitas Terakhir]\n");
    if recent_logs.is_empty() {
        out.push_str("  (Belum ada log aktivitas)\n");
    } else {
        for line in recent_logs {
            out.push_str(&format!("  {}\n", line));
        }
    }
    out.push_str("========================================================================\n");
    out
}

/// Translates a [`SignalAction`] into an easy-to-read Bahasa Indonesia badge.
pub fn format_action_badge(action: SignalAction) -> &'static str {
    match action {
        SignalAction::Long => "🟢 BELI / LONG (Pasar Diprediksi Naik)",
        SignalAction::Short => "🔴 JUAL / SHORT (Pasar Diprediksi Turun)",
        SignalAction::Hold => "⏸️ TAHAN / HOLD (Menunggu Momentum Valid)",
        SignalAction::Close => "⏹️ TUTUP POSISI / CLOSE",
    }
}

/// Validates config requirements and renders a user-friendly Bahasa Indonesia checklist report.
pub fn format_check_config_report(config_path: &std::path::Path, cfg: &BotConfig) -> (bool, String) {
    let has_ex = std::env::var(&cfg.exchange.api_key_env)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        && std::env::var(&cfg.exchange.api_secret_env)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
    let has_ai = std::env::var(&cfg.ai.api_key_env)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let has_tg = std::env::var(&cfg.telegram.bot_token_env)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        && std::env::var(&cfg.telegram.chat_id_env)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);

    let checks = validate_config_requirements(cfg, has_ex, has_ai, has_tg);
    let all_passed = checks.iter().all(|c| c.passed);

    let mut out = format!(
        "========================================================================\n\
         🔍 HASIL PENGECEKAN REQUIREMENT KONFIGURASI ({})\n\
         ========================================================================\n",
        config_path.display()
    );

    for item in &checks {
        let icon = if item.passed {
            "✅ [LOLOS]"
        } else {
            "❌ [GAGAL]"
        };
        out.push_str(&format!(" {} {:<24} : {}\n", icon, item.field, item.message));
    }

    out.push_str("------------------------------------------------------------------------\n");
    if all_passed {
        out.push_str(" 🎉 STATUS AKHIR: SEMUA REQUIREMENT TERPENUHI (SIAP DIJALANKAN)\n");
    } else {
        out.push_str(" ⚠️ STATUS AKHIR: ADA REQUIREMENT YANG BELUM TERPENUHI (PERIKSA ITEM ❌)\n");
    }
    out.push_str("========================================================================\n");

    (all_passed, out)
}

/// Formats a human-readable status summary from [`BotConfig`], [`BotState`], and live PID check.
pub fn format_status_report(cfg: &BotConfig, state: &BotState, live_pid: Option<u32>) -> String {
    let status_label = match live_pid {
        Some(pid) => format!("🟢 RUNNING (PID {}) — Bot sedang aktif bekerja di background", pid),
        None => "⚪ STOPPED — Bot sedang berhenti (jalankan 'trade-bot start --daemon')".to_string(),
    };
    let decision_summary = match &state.last_decision {
        Some(d) => format!(
            "{} | Keyakinan: {:.0}% ({:?}, confidence {:.2})\n   ↳ Alasan Teknikal: {}",
            format_action_badge(d.action),
            d.confidence * 100.0,
            d.action,
            d.confidence,
            d.technical_reason
        ),
        None => "Belum ada siklus evaluasi (jalankan 'trade-bot tick-once' atau 'start')".to_string(),
    };
    let pending_summary = match &state.pending_order {
        Some(p) => format!(
            "⏳ MENUNGGU KONFIRMASI ANDA: {:?} {} qty={:.3} (~${:.2} USDT) @ {:.2}\n   \
             ↳ Peluang Menang: {:.1}% | Expected Value: {:+.2}R\n   \
             ↳ Tindakan: Ketik 'trade-bot approve' (atau /approve di Telegram) untuk BELI, atau 'trade-bot reject' untuk BATAL",
            p.request.position_side,
            p.request.symbol,
            p.request.quantity,
            p.notional_usdt,
            p.request.entry_price,
            p.probability.win_probability * 100.0,
            p.probability.expected_value_r
        ),
        None => "Tidak ada order yang tertahan (None)".to_string(),
    };

    let max_order_label = if cfg.risk.max_order_usdt <= 0.0 {
        "Otomatis Sesuai Saldo".to_string()
    } else {
        format!("${:.2} USDT", cfg.risk.max_order_usdt)
    };

    format!(
        "========================================================================\n\
         🤖 RINGKASAN STATUS TRADING BOT (USER-FRIENDLY VIEW)\n\
         ========================================================================\n\
         [1. Status & Identitas Bot]\n\
         • Status Proses   : {status_label}\n\
         • Bursa & Mode    : {} | Mode: {}\n\
         • Pasangan Market : {} (Timeframe: {})\n\n\
         [2. Saldo & Performa Akun]\n\
         • Saldo Dompet    : {:.2} USDT (Saldo Awal Hari Ini: {:.2} USDT)\n\
         • Total Untung/Rugi: {:+.2} USDT (Realized PnL)\n\
         • Total Transaksi : {} kali eksekusi | Posisi Terbuka: {} posisi\n\n\
         [3. Aturan Keputusan & Batas Pembelian]\n\
         • Mode Keputusan  : {} | Mode Ukuran Order: {}\n\
         • Batas Pembelian : Min ${:.2} USDT | Max {} | Anti-Rugi (+EV): {}\n\
         • Leverage        : {}x (Batas Maksimum: {}x)\n\n\
         [4. Sinyal & Order Terakhir]\n\
         • Keputusan Bot   : {}\n\
         • Order Tertahan  : {}\n\n\
         [5. Memori Pembelajaran AI (Continuous Skills)]\n\
         • Siklus Dipelajari: {} siklus (Bullish: {}, Bearish: {}) — Lihat detail: 'trade-bot actual-skill' atau /actual-skill\n\
         ========================================================================\n",
        cfg.exchange.provider,
        cfg.mode,
        cfg.symbol,
        cfg.interval,
        state.current_balance_usdt,
        state.day_start_balance_usdt,
        state.realized_pnl_usdt,
        state.total_trades,
        state.open_positions.len(),
        cfg.strategy.decision_policy,
        cfg.risk.sizing_mode,
        cfg.risk.min_order_usdt,
        max_order_label,
        cfg.risk.require_positive_ev,
        cfg.risk.leverage,
        cfg.risk.max_leverage,
        decision_summary,
        pending_summary,
        state.skill_knowledge.total_cycles,
        state.skill_knowledge.bullish_cycles,
        state.skill_knowledge.bearish_cycles,
    )
}

/// Formats a human-readable report of open positions and recent fills.
pub fn format_positions_report(state: &BotState) -> String {
    let mut out = String::from("=== Active Futures Positions (Posisi Terbuka Saat Ini) ===\n");
    if state.open_positions.is_empty() {
        out.push_str("Tidak ada posisi terbuka saat ini (No open positions).\n");
    } else {
        for (idx, pos) in state.open_positions.iter().enumerate() {
            out.push_str(&format!(
                "{}. {} {:?} | Qty: {:.3} | Harga Beli (Entry): {:.2} | Harga Pasar (Mark): {:.2} | Untung/Rugi (uPnL): {:+.2} USDT | Lev: {}x | SL: {:?} | TP: {:?}\n",
                idx + 1,
                pos.symbol,
                pos.side,
                pos.quantity,
                pos.entry_price,
                pos.mark_price,
                pos.unrealized_pnl,
                pos.leverage,
                pos.stop_loss,
                pos.take_profit
            ));
        }
    }

    out.push_str("\n=== Recent Order Fills (5 Riwayat Transaksi Terakhir) ===\n");
    if state.recent_fills.is_empty() {
        out.push_str("Belum ada riwayat transaksi (No recent fills).\n");
    } else {
        let start = state.recent_fills.len().saturating_sub(5);
        for fill in &state.recent_fills[start..] {
            out.push_str(&format!(
                "- [{}] {} {:?} {:?} qty={:.3} @ {:.2} (Realized PnL={:+.2} USDT)\n",
                fill.order_id,
                fill.symbol,
                fill.position_side,
                fill.side,
                fill.executed_qty,
                fill.avg_price,
                fill.realized_pnl
            ));
        }
    }
    out
}

/// Formats a single [`CycleReport`] for console or log output in both structured log format and easy-to-read Bahasa Indonesia.
pub fn format_cycle_report(report: &CycleReport) -> String {
    let (order_info, friendly_order) = if let Some(fill) = &report.executed_order {
        (
            format!(
                "EXECUTED {} {:?} qty={:.3} @ {:.2} (SL={:?}, TP={:?})",
                fill.order_id,
                fill.position_side,
                fill.executed_qty,
                fill.avg_price,
                fill.stop_loss,
                fill.take_profit
            ),
            format!(
                "✅ Order Otomatis Dieksekusi: {:?} {} sebesar {:.3} kontrak di harga {:.2} (Stop-Loss: {:?}, Take-Profit: {:?})",
                fill.position_side, fill.symbol, fill.executed_qty, fill.avg_price, fill.stop_loss, fill.take_profit
            ),
        )
    } else if let Some(prop) = &report.pending_order {
        (
            format!(
                "HELD_FOR_CHAT_APPROVAL {:?} qty={:.3} (~{:.2} USDT) @ {:.2} (WinProb={:.1}%, EV={:+.2}R)",
                prop.request.position_side,
                prop.request.quantity,
                prop.notional_usdt,
                prop.request.entry_price,
                prop.probability.win_probability * 100.0,
                prop.probability.expected_value_r
            ),
            format!(
                "⏳ Order Ditahan Menunggu Persetujuan Anda: {:?} {:.3} (~${:.2} USDT) @ {:.2} | Peluang Menang {:.1}% (EV {:+.2}R) -> Jalankan 'trade-bot approve' atau /approve",
                prop.request.position_side,
                prop.request.quantity,
                prop.notional_usdt,
                prop.request.entry_price,
                prop.probability.win_probability * 100.0,
                prop.probability.expected_value_r
            ),
        )
    } else {
        (
            "NO_NEW_ORDER".to_string(),
            "ℹ️ Tidak ada pembukaan order baru pada siklus ini.".to_string(),
        )
    };
    format!(
        "Symbol={} | Decision={:?} (conf={:.2}) | Tech={} | Closed={} | Order={}\n\
         ↳ 📊 Ringkasan Mudah: [{}] Keyakinan {:.0}% | Harga {:.2} (RSI {:.1}) | {}",
        report.symbol,
        report.decision.action,
        report.decision.confidence,
        report.technical.reason,
        report.closed_positions,
        order_info,
        format_action_badge(report.decision.action),
        report.decision.confidence * 100.0,
        report.technical.last_price,
        report.technical.rsi,
        friendly_order
    )
}

/// Executes a single cycle using the configured exchange mode (`paper`, `testnet`, or `live`),
/// injecting learned `skills.md` and external Market Intel (`Bloomberg`, `PasarDana`, `Fintech`) into the AI advisor.
pub async fn run_single_cycle(
    cfg: &BotConfig,
    store: Arc<JsonStateStore>,
) -> Result<CycleReport, DomainError> {
    let ai_key = std::env::var(&cfg.ai.api_key_env).ok();
    let existing_skills = store.load_skills_markdown().ok();
    let intel_summary = if cfg.ai.enabled && cfg.market_intel.enabled {
        let intel_adapter = HttpMarketIntelAdapter::from_env(cfg.market_intel.clone(), SystemClock);
        intel_adapter
            .fetch_market_intel(&cfg.symbol)
            .await
            .ok()
            .map(|snap| format_market_intel_for_ai(&snap))
    } else {
        None
    };
    let ai_advisor = HttpAiAdvisor::new(cfg.ai.clone(), ai_key)
        .with_learned_skills(existing_skills)
        .with_market_intel(intel_summary);

    let report = match cfg.mode {
        ExecutionMode::Paper => {
            let exchange = PaperExchangeAdapter::new(cfg, Arc::clone(&store), SystemClock);
            let engine = AgentEngine::new(exchange, ai_advisor, (*store).clone(), SystemClock);
            engine.execute_cycle(cfg).await?
        }
        ExecutionMode::Testnet | ExecutionMode::Live => {
            let api_key = std::env::var(&cfg.exchange.api_key_env).unwrap_or_default();
            let api_secret = std::env::var(&cfg.exchange.api_secret_env).unwrap_or_default();
            let base_url = resolve_binance_base_url(cfg.mode, &cfg.exchange);
            let exchange = BinanceFuturesClient::new(
                base_url,
                api_key,
                api_secret,
                cfg.exchange.recv_window_ms,
                SystemClock,
            )
            .with_provider(cfg.exchange.provider);
            let engine = AgentEngine::new(exchange, ai_advisor, (*store).clone(), SystemClock);
            engine.execute_cycle(cfg).await?
        }
    };

    if let Ok(Some(state)) = store.load_state() {
        let md = format_skills_markdown(&cfg.symbol, &state.skill_knowledge, &state);
        let _ = store.save_skills_markdown(&md);
    }

    Ok(report)
}

/// Evaluates whether a stock/asset should be bought (`STRONG_BUY`, `BUY`, `HOLD`, `AVOID`)
/// by fetching OHLCV candles, Bloomberg headlines, PasarDana market/fund data, and Fintech fundamentals.
pub async fn evaluate_stock_for_symbol(
    symbol: &str,
    cfg: &BotConfig,
    store: &JsonStateStore,
) -> Result<StockBuyDecision, DomainError> {
    let target_symbol = if symbol.trim().is_empty() {
        cfg.symbol.clone()
    } else {
        symbol.trim().to_uppercase()
    };

    let intel_adapter = HttpMarketIntelAdapter::from_env(cfg.market_intel.clone(), SystemClock);
    let intel = intel_adapter.fetch_market_intel(&target_symbol).await?;
    let candles = intel_adapter
        .fetch_stock_candles(&target_symbol, &cfg.interval, cfg.kline_limit)
        .await?;
    let technical = evaluate_technical_snapshot(&candles, &cfg.strategy)?;

    let ai_assessment = if cfg.ai.enabled {
        let ai_key = std::env::var(&cfg.ai.api_key_env).ok();
        let existing_skills = store.load_skills_markdown().ok();
        let intel_summary = format_market_intel_for_ai(&intel);
        let advisor = HttpAiAdvisor::new(cfg.ai.clone(), ai_key)
            .with_learned_skills(existing_skills)
            .with_market_intel(Some(intel_summary));
        advisor
            .assess_market(&target_symbol, &technical, &[])
            .await
            .unwrap_or(None)
    } else {
        None
    };

    evaluate_stock_buy_decision(
        &target_symbol,
        &technical,
        &intel,
        ai_assessment.as_ref(),
        &cfg.risk,
    )
}

/// Helper for reading a single line of user input with a fallback default during the interactive wizard.
fn prompt_wizard_line(prompt: &str, default_val: &str) -> String {
    use std::io::{self, Write};
    print!("{} [default: {}]: ", prompt, default_val);
    let _ = io::stdout().flush();
    let mut buf = String::new();
    if io::stdin().read_line(&mut buf).is_ok() {
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    default_val.to_string()
}

/// Runs the interactive or non-interactive configuration setup wizard, saves the config (.json or SQLite .db),
/// and verifies that all config requirements are met.
pub fn run_setup_wizard(
    default_config_path: &std::path::Path,
    non_interactive: bool,
) -> Result<String, DomainError> {
    let mut cfg = load_config_file(default_config_path).unwrap_or_default();
    let target_path = if non_interactive {
        default_config_path.to_path_buf()
    } else {
        println!("========================================================================");
        println!("🧙 TRADE-BOT INTERACTIVE SETUP WIZARD (JSON / SQLite DB)");
        println!("========================================================================");
        let path_str = prompt_wizard_line(
            "1. Lokasi penyimpanan file konfigurasi (.json atau SQLite .db)",
            &default_config_path.to_string_lossy(),
        );
        let provider_str = prompt_wizard_line(
            "2. Pilih Exchange Provider (binance / bybit / okx)",
            &cfg.exchange.provider.to_string(),
        );
        cfg.exchange.provider = match provider_str.to_lowercase().as_str() {
            "bybit" => ExchangeProvider::Bybit,
            "okx" => ExchangeProvider::Okx,
            _ => ExchangeProvider::Binance,
        };
        let mode_str = prompt_wizard_line(
            "3. Pilih Mode Eksekusi (paper / testnet / live)",
            &cfg.mode.to_string(),
        );
        cfg.mode = match mode_str.to_lowercase().as_str() {
            "testnet" => ExecutionMode::Testnet,
            "live" => ExecutionMode::Live,
            _ => ExecutionMode::Paper,
        };
        cfg.symbol = prompt_wizard_line("4. Simbol Kontrak Futures (contoh: BTCUSDT)", &cfg.symbol)
            .to_uppercase();
        let policy_str = prompt_wizard_line(
            "5. Kebijakan Pengambilan Keputusan (auto / confirm_by_chat / skip)",
            &cfg.strategy.decision_policy.to_string(),
        );
        cfg.strategy.decision_policy = match policy_str.to_lowercase().as_str() {
            "confirm_by_chat" | "confirm" | "hold" => DecisionPolicy::ConfirmByChat,
            "skip" => DecisionPolicy::Skip,
            _ => DecisionPolicy::Auto,
        };
        let sizing_str = prompt_wizard_line(
            "6. Mode Ukuran Pembelian (probability_ev / risk_pct / max_balance / fixed_min)",
            &cfg.risk.sizing_mode.to_string(),
        );
        cfg.risk.sizing_mode = match sizing_str.to_lowercase().as_str() {
            "risk_pct" => SizingMode::RiskPct,
            "max_balance" => SizingMode::MaxBalance,
            "fixed_min" => SizingMode::FixedMin,
            _ => SizingMode::ProbabilityEv,
        };
        let min_str = prompt_wizard_line(
            "7. Batas Pembelian Minimum dalam USDT (min_order_usdt)",
            &format!("{:.1}", cfg.risk.min_order_usdt),
        );
        if let Ok(v) = min_str.parse::<f64>() {
            cfg.risk.min_order_usdt = v;
        }
        let max_str = prompt_wizard_line(
            "8. Batas Pembelian Maksimum dalam USDT (0.0 = sesuai saldo)",
            &format!("{:.1}", cfg.risk.max_order_usdt),
        );
        if let Ok(v) = max_str.parse::<f64>() {
            cfg.risk.max_order_usdt = v;
        }
        PathBuf::from(path_str)
    };

    save_config_file(&target_path, &cfg)?;
    let (_, check_report) = format_check_config_report(&target_path, &cfg);

    Ok(format!(
        "✅ Wizard Setup Selesai! Konfigurasi berhasil disimpan ke '{}'\n\n{}",
        target_path.display(),
        check_report
    ))
}

/// Evaluates an interactive `/query <text>` request against the bot's live state, learned `skills.md`,
/// recent `bot.log` lines, and optional `AI_SYSTEM_PROMPT` environment variable.
pub async fn answer_ai_query(question: &str, cfg: &BotConfig, store: &JsonStateStore) -> String {
    let q = question.trim();
    if q.is_empty() {
        return "ℹ️ Gunakan format: `/query <pertanyaan Anda>`\nContoh: `/query kenapa siklus terakhir belum beli?` atau `/query analisa posisi dan log terakhir`.".to_string();
    }

    let state = store
        .load_state()
        .ok()
        .flatten()
        .unwrap_or_else(|| BotState::new(cfg));
    let learned_skills = store.load_skills_markdown().ok().unwrap_or_else(|| {
        format_skills_markdown(&cfg.symbol, &state.skill_knowledge, &state)
    });
    let recent_logs = read_recent_logs(&store.log_file_path(), 15).unwrap_or_default();
    let custom_sys_prompt = std::env::var(&cfg.ai.system_prompt_env).ok();

    let (sys_prompt, user_prompt) = build_ai_query_messages(
        q,
        custom_sys_prompt.as_deref(),
        cfg,
        &state,
        Some(&learned_skills),
        &recent_logs,
    );

    let ai_key = std::env::var(&cfg.ai.api_key_env).ok();
    let advisor = HttpAiAdvisor::new(cfg.ai.clone(), ai_key);
    match advisor.query_assistant(&sys_prompt, &user_prompt).await {
        Ok(reply) => format!("🤖 [AI Trade-Bot Assistant]\n{}", reply),
        Err(err) => format!("⚠️ [AI Trade-Bot Assistant]\n{}", err),
    }
}

/// Renders the self-contained single-page Desktop & Mobile Web App HTML/CSS/JS GUI dashboard.
pub fn build_desktop_dashboard_html() -> String {
    r##"<!DOCTYPE html>
<html lang="id">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no" />
<meta name="apple-mobile-web-app-capable" content="yes" />
<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent" />
<meta name="apple-mobile-web-app-title" content="TradeBot" />
<meta name="mobile-web-app-capable" content="yes" />
<meta name="theme-color" content="#0b1020" />
<link rel="manifest" href="/manifest.json" />
<title>Trade-Bot Desktop & Mobile App — Multi-Exchange Futures Hybrid Agent</title>
<style>
  :root { --bg:#0b1020; --card:#131b33; --border:#253159; --text:#eef2ff; --muted:#94a3b8; --accent:#38bdf8; --green:#22c55e; --red:#ef4444; --amber:#f59e0b; }
  * { box-sizing:border-box; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }
  body { margin:0; background:var(--bg); color:var(--text); padding:18px; }
  header { display:flex; justify-content:space-between; align-items:center; background:var(--card); border:1px solid var(--border); border-radius:12px; padding:14px 20px; margin-bottom:16px; }
  h1 { margin:0; font-size:18px; display:flex; align-items:center; gap:10px; }
  .badge { padding:5px 12px; border-radius:999px; font-weight:700; font-size:12px; }
  .badge.run { background:rgba(34,197,94,0.18); color:var(--green); border:1px solid var(--green); }
  .badge.stop { background:rgba(148,163,184,0.18); color:var(--muted); border:1px solid var(--muted); }
  .toolbar { display:flex; flex-wrap:wrap; gap:8px; margin-bottom:16px; }
  button { cursor:pointer; border:1px solid var(--border); background:#1e294b; color:var(--text); padding:9px 14px; border-radius:8px; font-weight:600; font-size:13px; transition:0.15s; }
  button:hover { border-color:var(--accent); background:#263563; }
  button.primary { background:#0284c7; border-color:#38bdf8; }
  button.success { background:#15803d; border-color:#22c55e; }
  button.danger { background:#b91c1c; border-color:#ef4444; }
  .grid { display:grid; grid-template-columns:repeat(auto-fit,minmax(360px,1fr)); gap:16px; }
  .card { background:var(--card); border:1px solid var(--border); border-radius:12px; padding:16px; }
  .card h2 { margin:0 0 12px 0; font-size:15px; color:var(--accent); border-bottom:1px solid var(--border); padding-bottom:8px; }
  pre { background:#080c18; border:1px solid var(--border); border-radius:8px; padding:10px; overflow:auto; max-height:260px; font-size:12px; line-height:1.45; white-space:pre-wrap; margin:0; }
  .row { display:grid; grid-template-columns:1fr 1fr; gap:8px; margin-bottom:8px; }
  label { font-size:12px; color:var(--muted); display:block; margin-bottom:3px; }
  input, select, textarea { width:100%; background:#080c18; color:var(--text); border:1px solid var(--border); border-radius:6px; padding:7px 9px; font-size:13px; }
  #toast { margin-bottom:12px; padding:10px 14px; border-radius:8px; background:#1e293b; border-left:4px solid var(--accent); display:none; font-size:13px; }
</style>
</head>
<body>
<header>
  <h1>🤖 Trade-Bot Desktop App <span id="meta" style="font-size:12px;color:var(--muted);font-weight:400;"></span></h1>
  <span id="statusBadge" class="badge stop">MEMUAT...</span>
</header>
<div id="toast"></div>
<div class="toolbar">
  <button class="primary" onclick="doAction('start')">▶ Start Daemon</button>
  <button onclick="doAction('stop')">⏹ Stop Daemon</button>
  <button class="primary" onclick="doAction('tick_once')">⚡ Tick Once (Evaluasi Sekarang)</button>
  <button class="success" onclick="doAction('approve')">✅ Approve Pending Order</button>
  <button onclick="doAction('reject')">🚫 Reject Pending Order</button>
  <button class="danger" onclick="doAction('panic_close')">🚨 Panic Close Semua Posisi</button>
</div>
<div class="grid">
  <div class="card">
    <h2>📰 Market Intel & Keputusan Saham (Bloomberg • PasarDana • Fintech)</h2>
    <div class="row">
      <div><label>Kode Saham / Aset</label><input id="stockSymbol" value="BBCA.JK" placeholder="BBCA.JK, BBRI.JK, NVDA..." /></div>
      <div style="display:flex;align-items:flex-end;"><button class="primary" style="width:100%;" onclick="checkStock()">🔍 Analisa Keputusan Beli Saham</button></div>
    </div>
    <pre id="stockDecisionBox">Masukkan kode saham (mis. BBCA.JK) lalu klik [🔍 Analisa Keputusan Beli Saham].</pre>
  </div>
  <div class="card">
    <h2>📊 Ringkasan Status & Saldo Akun</h2>
    <pre id="statusBox">Memuat status...</pre>
  </div>
  <div class="card">
    <h2>💬 Tanya AI Langsung (/query)</h2>
    <textarea id="aiQuestion" rows="3" placeholder="Ketik pertanyaan seputar bot, posisi, alasan belum beli, atau log terakhir..."></textarea>
    <div style="margin-top:8px;margin-bottom:8px;"><button class="primary" onclick="askAi()">🤖 Kirim Pertanyaan ke AI</button></div>
    <pre id="aiAnswer">Jawaban AI akan tampil di sini...</pre>
  </div>
  <div class="card">
    <h2>⚙️ Pengaturan Cepat & Check-Config</h2>
    <div class="row">
      <div><label>Exchange Provider</label><select id="cfgProvider"><option value="binance">binance</option><option value="bybit">bybit</option><option value="okx">okx</option></select></div>
      <div><label>Mode Eksekusi</label><select id="cfgMode"><option value="paper">paper</option><option value="testnet">testnet</option><option value="live">live</option></select></div>
    </div>
    <div class="row">
      <div><label>Symbol</label><input id="cfgSymbol" value="BTCUSDT" /></div>
      <div><label>Decision Policy</label><select id="cfgPolicy"><option value="auto">auto</option><option value="confirm_by_chat">confirm_by_chat</option><option value="skip">skip</option></select></div>
    </div>
    <div class="row">
      <div><label>Min Order (USDT)</label><input id="cfgMinOrder" type="number" step="1" value="15" /></div>
      <div><label>Max Order (USDT, 0=Auto)</label><input id="cfgMaxOrder" type="number" step="1" value="0" /></div>
    </div>
    <div style="margin-bottom:10px;"><button class="success" onclick="saveCfg()">💾 Simpan Konfigurasi</button></div>
    <pre id="checkBox">Memuat check-config...</pre>
  </div>
  <div class="card">
    <h2>📈 Posisi Terbuka & Riwayat Transaksi</h2>
    <pre id="posBox">Memuat posisi...</pre>
  </div>
  <div class="card">
    <h2>🧠 Hasil Pembelajaran AI (skills.md / /actual-skill)</h2>
    <pre id="skillsBox">Memuat skills.md...</pre>
  </div>
  <div class="card">
    <h2>📜 Live Stream Log Aktivitas (bot.log)</h2>
    <pre id="logsBox">Memuat log...</pre>
  </div>
</div>
<script>
let formLoaded = false;
function showToast(msg) {
  const t = document.getElementById('toast');
  t.textContent = msg; t.style.display = 'block';
  setTimeout(() => { t.style.display = 'none'; }, 5000);
}
async function refreshState() {
  try {
    const r = await fetch('/api/status');
    const d = await r.json();
    const b = document.getElementById('statusBadge');
    b.textContent = d.running ? ('🟢 RUNNING (PID ' + d.pid + ')') : '⚪ STOPPED';
    b.className = 'badge ' + (d.running ? 'run' : 'stop');
    document.getElementById('meta').textContent = '[' + d.config_path + ' | Worker: ' + d.worker_id + ']';
    document.getElementById('statusBox').textContent = d.status_report;
    document.getElementById('posBox').textContent = d.positions_report;
    document.getElementById('skillsBox').textContent = d.skills_markdown;
    document.getElementById('logsBox').textContent = d.recent_logs;
    document.getElementById('checkBox').textContent = d.check_report;
    if (!formLoaded && d.config) {
      document.getElementById('cfgProvider').value = d.config.provider;
      document.getElementById('cfgMode').value = d.config.mode;
      document.getElementById('cfgSymbol').value = d.config.symbol;
      document.getElementById('cfgPolicy').value = d.config.decision_policy;
      document.getElementById('cfgMinOrder').value = d.config.min_order_usdt;
      document.getElementById('cfgMaxOrder').value = d.config.max_order_usdt;
      formLoaded = true;
    }
  } catch (e) {}
}
async function doAction(act) {
  showToast('Menjalankan ' + act + '...');
  const r = await fetch('/api/action', { method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify({action:act}) });
  const d = await r.json();
  showToast(d.message || 'Selesai');
  refreshState();
}
async function askAi() {
  const q = document.getElementById('aiQuestion').value;
  document.getElementById('aiAnswer').textContent = '⏳ Meminta analisis AI...';
  const r = await fetch('/api/query', { method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify({question:q}) });
  const d = await r.json();
  document.getElementById('aiAnswer').textContent = d.answer || d.message;
}
async function checkStock() {
  const sym = document.getElementById('stockSymbol').value || 'BBCA.JK';
  document.getElementById('stockDecisionBox').textContent = '⏳ Mengambil data Bloomberg, PasarDana, Fintech & menghitung skor keputusan...';
  const r = await fetch('/api/stock-check', { method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify({symbol:sym}) });
  const d = await r.json();
  document.getElementById('stockDecisionBox').textContent = d.report || d.message;
}
async function saveCfg() {
  const payload = {
    provider: document.getElementById('cfgProvider').value,
    mode: document.getElementById('cfgMode').value,
    symbol: document.getElementById('cfgSymbol').value,
    decision_policy: document.getElementById('cfgPolicy').value,
    min_order_usdt: parseFloat(document.getElementById('cfgMinOrder').value || '15'),
    max_order_usdt: parseFloat(document.getElementById('cfgMaxOrder').value || '0')
  };
  const r = await fetch('/api/config', { method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify(payload) });
  const d = await r.json();
  showToast(d.message || 'Tersimpan');
  formLoaded = false;
  refreshState();
}
refreshState();
setInterval(refreshState, 2000);
</script>
</body>
</html>"##.to_string()
}

/// Builds the Web App Manifest (`manifest.json`) so iPhone (iOS Safari) and Android (Chrome)
/// can install the dashboard to their Home Screen as a standalone full-screen mobile app.
pub fn build_pwa_manifest_json() -> String {
    serde_json::json!({
        "name": "Trade-Bot Hybrid Futures Agent",
        "short_name": "TradeBot",
        "start_url": "/",
        "display": "standalone",
        "background_color": "#0b1020",
        "theme_color": "#0b1020",
        "orientation": "portrait-primary"
    })
    .to_string()
}

/// Purely testable HTTP request router for the built-in Desktop App GUI (`GET /`, `GET /manifest.json`,
/// `GET /api/status`, `POST /api/action`, `POST /api/query`, `POST /api/config`).
pub async fn handle_gui_http_request(
    method: &str,
    path: &str,
    body: &str,
    config_path: &std::path::Path,
    worker_id: &str,
) -> (u16, &'static str, String) {
    match (method, path) {
        ("GET", "/") => (200, "text/html; charset=utf-8", build_desktop_dashboard_html()),
        ("GET", "/manifest.json") => (
            200,
            "application/manifest+json; charset=utf-8",
            build_pwa_manifest_json(),
        ),
        ("GET", "/api/status") => {
            let cfg = load_config_file(config_path).unwrap_or_default();
            let store = JsonStateStore::with_worker(&cfg.data_dir, worker_id);
            let state = store
                .load_state()
                .ok()
                .flatten()
                .unwrap_or_else(|| BotState::new(&cfg));
            let live_pid = read_pid_file(&store.pid_file_path())
                .ok()
                .flatten()
                .filter(|&pid| is_pid_alive(pid));
            let status_report = format_status_report(&cfg, &state, live_pid);
            let positions_report = format_positions_report(&state);
            let skills_markdown = store.load_skills_markdown().unwrap_or_else(|_| {
                format_skills_markdown(&cfg.symbol, &state.skill_knowledge, &state)
            });
            let recent_logs = read_recent_logs(&store.log_file_path(), 20)
                .unwrap_or_default()
                .join("\n");
            let (_, check_report) = format_check_config_report(config_path, &cfg);

            let resp = serde_json::json!({
                "ok": true,
                "running": live_pid.is_some(),
                "pid": live_pid,
                "config_path": config_path.display().to_string(),
                "worker_id": worker_id,
                "status_report": status_report,
                "positions_report": positions_report,
                "skills_markdown": skills_markdown,
                "recent_logs": if recent_logs.is_empty() { "(Belum ada log aktivitas)".to_string() } else { recent_logs },
                "check_report": check_report,
                "config": {
                    "provider": cfg.exchange.provider.to_string(),
                    "mode": cfg.mode.to_string(),
                    "symbol": cfg.symbol,
                    "decision_policy": cfg.strategy.decision_policy.to_string(),
                    "min_order_usdt": cfg.risk.min_order_usdt,
                    "max_order_usdt": cfg.risk.max_order_usdt,
                }
            });
            (200, "application/json", resp.to_string())
        }
        ("POST", "/api/action") => {
            let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
            let action = parsed["action"].as_str().unwrap_or("");
            let cfg = match load_config_file(config_path) {
                Ok(c) => c,
                Err(e) => {
                    return (
                        200,
                        "application/json",
                        serde_json::json!({"ok": false, "message": format!("Error loading config: {}", e)}).to_string(),
                    );
                }
            };
            let store = Arc::new(JsonStateStore::with_worker(&cfg.data_dir, worker_id));
            let res: Result<String, DomainError> = match action {
                "start" => {
                    if !config_path.exists() {
                        let _ = save_config_file(config_path, &cfg);
                    }
                    spawn_background_daemon(config_path, &cfg, &store).map(|pid| {
                        format!(
                            "✓ Trading bot daemon started in background (Worker: {}, PID: {})",
                            store.worker_id(),
                            pid
                        )
                    })
                }
                "stop" => stop_background_daemon(&store).map(|opt| match opt {
                    Some(pid) => format!("Stopped background trading bot daemon (PID: {}).", pid),
                    None => "Trading bot daemon is not currently running.".to_string(),
                }),
                "tick_once" => {
                    run_single_cycle(&cfg, Arc::clone(&store))
                        .await
                        .map(|report| {
                            let line = format_cycle_report(&report);
                            let _ = append_log_line(&store.log_file_path(), &line);
                            line
                        })
                }
                "approve" => approve_pending_order(&cfg, Arc::clone(&store))
                    .await
                    .map(|fill| {
                        let msg = format!(
                            "✓ Approved & executed pending order: {} {:?} {} qty={:.3} @ {:.2}",
                            fill.order_id,
                            fill.position_side,
                            fill.symbol,
                            fill.executed_qty,
                            fill.avg_price
                        );
                        let _ = append_log_line(&store.log_file_path(), &msg);
                        msg
                    }),
                "reject" => reject_pending_order(&store).map(|had_pending| {
                    let msg = if had_pending {
                        "✓ Pending order proposal rejected and cleared.".to_string()
                    } else {
                        "No pending order proposal to reject.".to_string()
                    };
                    let _ = append_log_line(&store.log_file_path(), &msg);
                    msg
                }),
                "panic_close" => {
                    let stopped_pid = stop_background_daemon(&store).unwrap_or(None);
                    close_all_exchange_positions(&cfg, Arc::clone(&store))
                        .await
                        .map(|closed_count| {
                            let msg = format!(
                                "Panic close complete: stopped daemon PID {:?}, closed {} open position(s).",
                                stopped_pid, closed_count
                            );
                            let _ = append_log_line(&store.log_file_path(), &msg);
                            msg
                        })
                }
                _ => {
                    return (
                        400,
                        "application/json",
                        serde_json::json!({"ok": false, "message": "Unknown action"}).to_string(),
                    );
                }
            };
            match res {
                Ok(msg) => (
                    200,
                    "application/json",
                    serde_json::json!({"ok": true, "message": msg}).to_string(),
                ),
                Err(e) => (
                    200,
                    "application/json",
                    serde_json::json!({"ok": false, "message": format!("Error: {}", e)}).to_string(),
                ),
            }
        }
        ("POST", "/api/query") => {
            let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
            let question = parsed["question"].as_str().unwrap_or("");
            let cfg = load_config_file(config_path).unwrap_or_default();
            let store = JsonStateStore::with_worker(&cfg.data_dir, worker_id);
            let answer = answer_ai_query(question, &cfg, &store).await;
            (
                200,
                "application/json",
                serde_json::json!({"ok": true, "answer": answer}).to_string(),
            )
        }
        ("POST", "/api/stock-check") => {
            let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
            let cfg = load_config_file(config_path).unwrap_or_default();
            let symbol = parsed["symbol"].as_str().unwrap_or(&cfg.symbol);
            let store = JsonStateStore::with_worker(&cfg.data_dir, worker_id);
            match evaluate_stock_for_symbol(symbol, &cfg, &store).await {
                Ok(decision) => {
                    let report = format_stock_decision_report(&decision);
                    (
                        200,
                        "application/json",
                        serde_json::json!({
                            "ok": true,
                            "decision": decision,
                            "report": report
                        })
                        .to_string(),
                    )
                }
                Err(e) => (
                    200,
                    "application/json",
                    serde_json::json!({
                        "ok": false,
                        "message": format!("⚠️ Gagal mengevaluasi saham '{}': {}", symbol, e)
                    })
                    .to_string(),
                ),
            }
        }
        ("POST", "/api/config") => {
            let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
            let mut cfg = load_config_file(config_path).unwrap_or_default();
            if let Some(p) = parsed["provider"].as_str() {
                cfg.exchange.provider = match p {
                    "bybit" => ExchangeProvider::Bybit,
                    "okx" => ExchangeProvider::Okx,
                    _ => ExchangeProvider::Binance,
                };
            }
            if let Some(m) = parsed["mode"].as_str() {
                cfg.mode = match m {
                    "testnet" => ExecutionMode::Testnet,
                    "live" => ExecutionMode::Live,
                    _ => ExecutionMode::Paper,
                };
            }
            if let Some(s) = parsed["symbol"].as_str() {
                if !s.trim().is_empty() {
                    cfg.symbol = s.trim().to_uppercase();
                }
            }
            if let Some(pol) = parsed["decision_policy"].as_str() {
                cfg.strategy.decision_policy = match pol {
                    "confirm_by_chat" => DecisionPolicy::ConfirmByChat,
                    "skip" => DecisionPolicy::Skip,
                    _ => DecisionPolicy::Auto,
                };
            }
            if let Some(min_u) = parsed["min_order_usdt"].as_f64() {
                cfg.risk.min_order_usdt = min_u;
            }
            if let Some(max_u) = parsed["max_order_usdt"].as_f64() {
                cfg.risk.max_order_usdt = max_u;
            }
            match save_config_file(config_path, &cfg) {
                Ok(()) => (
                    200,
                    "application/json",
                    serde_json::json!({"ok": true, "message": "✅ Konfigurasi berhasil disimpan!"}).to_string(),
                ),
                Err(e) => (
                    500,
                    "application/json",
                    serde_json::json!({"ok": false, "message": format!("Gagal menyimpan config: {}", e)}).to_string(),
                ),
            }
        }
        _ => (404, "text/plain", "Not Found".to_string()),
    }
}

fn try_open_desktop_window(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

async fn run_desktop_gui_server(
    config_path: &std::path::Path,
    worker_id: &str,
    host: &str,
    port: u16,
    no_open: bool,
) -> Result<String, DomainError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let bind_host = if host.trim().is_empty() {
        "0.0.0.0"
    } else {
        host.trim()
    };
    let addr = format!("{}:{}", bind_host, port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| DomainError::DaemonError {
            message: format!("Gagal membuka port Desktop GUI {}: {}", addr, e),
        })?;
    let local_url = format!("http://127.0.0.1:{}", port);
    println!("========================================================================");
    println!("🖥️  TRADE-BOT DESKTOP & MOBILE APP GUI AKTIF DI: {}", local_url);
    println!("📱 iPhone (Safari) / Android (Chrome) di Wi-Fi yang sama: http://<IP-Perangkat-Ini>:{}", port);
    println!("   (Di Safari iPhone: klik Share -> Add to Home Screen untuk dijadikan App iOS layar penuh)");
    println!("   Config: {} | Worker: {} | Bind: {}", config_path.display(), worker_id, addr);
    println!("   Tekan Ctrl+C untuk menutup Desktop App GUI.");
    println!("========================================================================");
    if !no_open {
        try_open_desktop_window(&local_url);
    }

    loop {
        tokio::select! {
            accept_res = listener.accept() => {
                if let Ok((mut stream, _)) = accept_res {
                    let mut buf = vec![0u8; 16_384];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n > 0 {
                        let raw = String::from_utf8_lossy(&buf[..n]);
                        let mut lines = raw.lines();
                        let first_line = lines.next().unwrap_or("");
                        let mut parts = first_line.split_whitespace();
                        let method = parts.next().unwrap_or("GET");
                        let path = parts.next().unwrap_or("/");
                        let body = raw.split("\r\n\r\n").nth(1).unwrap_or("");

                        let (status, content_type, resp_body) =
                            handle_gui_http_request(method, path, body, config_path, worker_id).await;
                        let status_text = if status == 200 { "OK" } else { "Error" };
                        let http_resp = format!(
                            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            status,
                            status_text,
                            content_type,
                            resp_body.len(),
                            resp_body
                        );
                        let _ = stream.write_all(http_resp.as_bytes()).await;
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                break;
            }
        }
    }

    Ok("Desktop App GUI closed.".to_string())
}

/// Builds a standard macOS `Info.plist` XML manifest for a clickable `.app` bundle.
pub fn build_macos_info_plist(app_name: &str, bundle_id: &str, version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key>
    <string>{app_name}</string>
    <key>CFBundleIdentifier</key>
    <string>{bundle_id}</string>
    <key>CFBundleName</key>
    <string>{app_name}</string>
    <key>CFBundleDisplayName</key>
    <string>{app_name}</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
"#
    )
}

/// Builds an executable macOS shell script that launches the Desktop App GUI from the project directory.
pub fn build_macos_launcher_script(work_dir: &std::path::Path, bin_path: &std::path::Path) -> String {
    format!(
        "#!/bin/bash\n\
         cd \"{}\" || exit 1\n\
         if lsof -i :8787 >/dev/null 2>&1; then\n\
             open \"http://127.0.0.1:8787\"\n\
         else\n\
             \"{}\" gui --port 8787\n\
         fi\n",
        work_dir.display(),
        bin_path.display()
    )
}

/// Returns the portable Windows `.bat` launcher scripts for `windows-portable/`.
pub fn build_windows_launcher_scripts() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "Start-TradeBot-GUI.bat",
            "@echo off\r\ncd /d \"%~dp0\"\r\nstart \"\" \"trade-bot.exe\" gui --port 8787\r\n",
        ),
        (
            "Start-Daemon.bat",
            "@echo off\r\ncd /d \"%~dp0\"\r\ntrade-bot.exe --config config.json --worker-id main start\r\npause\r\n",
        ),
        (
            "Run-Wizard.bat",
            "@echo off\r\ncd /d \"%~dp0\"\r\ntrade-bot.exe wizard\r\npause\r\n",
        ),
        (
            "Check-Config.bat",
            "@echo off\r\ncd /d \"%~dp0\"\r\ntrade-bot.exe --config config.json check-config\r\npause\r\n",
        ),
    ]
}

/// Resolves the cross-compiled Windows `trade-bot.exe` path by checking `x86_64-pc-windows-msvc` (`cargo-xwin`),
/// `x86_64-pc-windows-gnu` (`mingw-w64`), and `aarch64-pc-windows-msvc` targets in priority order.
pub fn resolve_windows_cross_compiled_exe(
    project_root: &std::path::Path,
) -> (std::path::PathBuf, bool) {
    let candidates = [
        "target/x86_64-pc-windows-msvc/release/trade-bot.exe",
        "target/x86_64-pc-windows-gnu/release/trade-bot.exe",
        "target/aarch64-pc-windows-msvc/release/trade-bot.exe",
    ];
    for rel in candidates {
        let p = project_root.join(rel);
        if p.exists() {
            return (p, true);
        }
    }
    (
        project_root.join("target/x86_64-pc-windows-msvc/release/trade-bot.exe"),
        false,
    )
}

/// Resolves the cross-compiled Android ARM64 `trade-bot` binary path if present.
pub fn resolve_android_cross_compiled_bin(
    project_root: &std::path::Path,
) -> (std::path::PathBuf, bool) {
    let candidates = [
        "target/aarch64-linux-android/release/trade-bot",
        "target/aarch64-unknown-linux-musl/release/trade-bot",
    ];
    for rel in candidates {
        let p = project_root.join(rel);
        if p.exists() {
            return (p, true);
        }
    }
    (
        project_root.join("target/aarch64-linux-android/release/trade-bot"),
        false,
    )
}

/// Returns the portable Android (Termux) launcher & setup scripts for `android-termux/`.
pub fn build_android_termux_scripts() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "setup-termux.sh",
            "#!/data/data/com.termux/files/usr/bin/bash\n\
             set -e\n\
             cd \"$(dirname \"$0\")\" || exit 1\n\
             echo \"=== [Trade-Bot Android Termux Setup] ===\"\n\
             \n\
             # Pasang termux-api untuk wake-lock (selalu diperlukan untuk mode 24/7)\n\
             pkg update -y\n\
             pkg install -y termux-api\n\
             \n\
             if [ -x \"./trade-bot\" ]; then\n\
               echo \"✅ Binary ./trade-bot sudah tersedia (pre-staged dari dev machine). Skip build.\"\n\
               chmod +x ./trade-bot ./*.sh 2>/dev/null || true\n\
             elif [ -f \"Cargo.toml\" ]; then\n\
               echo \"ℹ️  Binary belum ada. Fallback: build dari source on-device (~5-15 menit)...\"\n\
               pkg install -y rust clang make git pkg-config\n\
               cargo build --release\n\
               cp target/release/trade-bot ./trade-bot\n\
               chmod +x ./trade-bot ./*.sh 2>/dev/null || true\n\
             else\n\
               echo \"❌ ERROR: Binary ./trade-bot tidak ada dan Cargo.toml juga tidak ada di folder ini.\"\n\
               echo \"   Lakukan cross-compile di laptop dev dulu:\"\n\
               echo \"     cargo install cargo-ndk && rustup target add aarch64-linux-android\"\n\
               echo \"     cargo ndk -t arm64-v8a build --release\"\n\
               echo \"     ./target/release/trade-bot package-app\"\n\
               echo \"   Lalu zip ulang dan transfer dist/android-termux/ ke HP.\"\n\
               exit 1\n\
             fi\n\
             \n\
             echo \"✅ Setup selesai! Jalankan ./start-daemon-android.sh untuk menyalakan bot 24 jam.\"\n",
        ),
        (
            "start-daemon-android.sh",
            "#!/data/data/com.termux/files/usr/bin/bash\n\
             cd \"$(dirname \"$0\")\" || exit 1\n\
             if command -v termux-wake-lock >/dev/null 2>&1; then\n\
               termux-wake-lock\n\
               echo \"🔒 Termux Wake-Lock aktif (CPU tetap jalan saat layar HP mati).\"\n\
             fi\n\
             BIN=\"./trade-bot\"\n\
             if [ ! -x \"$BIN\" ] && [ -x \"./target/release/trade-bot\" ]; then\n\
               BIN=\"./target/release/trade-bot\"\n\
             fi\n\
             \"$BIN\" --config config.json --worker-id main start --daemon\n",
        ),
        (
            "start-gui-android.sh",
            "#!/data/data/com.termux/files/usr/bin/bash\n\
             cd \"$(dirname \"$0\")\" || exit 1\n\
             if command -v termux-wake-lock >/dev/null 2>&1; then\n\
               termux-wake-lock\n\
             fi\n\
             BIN=\"./trade-bot\"\n\
             if [ ! -x \"$BIN\" ] && [ -x \"./target/release/trade-bot\" ]; then\n\
               BIN=\"./target/release/trade-bot\"\n\
             fi\n\
             if command -v termux-open-url >/dev/null 2>&1; then\n\
               (sleep 2 && termux-open-url \"http://127.0.0.1:8787\") &\n\
             fi\n\
             \"$BIN\" --config config.json gui --host 0.0.0.0 --port 8787 --no-open\n",
        ),
        (
            "stop-daemon-android.sh",
            "#!/data/data/com.termux/files/usr/bin/bash\n\
             cd \"$(dirname \"$0\")\" || exit 1\n\
             BIN=\"./trade-bot\"\n\
             if [ ! -x \"$BIN\" ] && [ -x \"./target/release/trade-bot\" ]; then\n\
               BIN=\"./target/release/trade-bot\"\n\
             fi\n\
             \"$BIN\" --config config.json --worker-id main stop\n\
             if command -v termux-wake-unlock >/dev/null 2>&1; then\n\
               termux-wake-unlock\n\
               echo \"🔓 Termux Wake-Lock dilepas.\"\n\
             fi\n",
        ),
        (
            "README-ANDROID.md",
            "# Panduan Singkat Trade-Bot di Android (Termux 24/7)\n\n\
             Lihat panduan lengkap langkah-demi-langkah di file `ANDROID_GUIDE.md`.\n\n\
             Folder ini **self-contained**: jika binary `./trade-bot` (ARM64 ELF) sudah pre-staged \
             dari laptop dev, Anda cukup unzip & jalankan — tidak perlu build apa pun di HP.\n\n\
             ## Mode A (Rekomendasi): Binary Pre-Built dari Laptop Dev\n\
             Di laptop macOS/Linux dev (sekali saja):\n\
             ```bash\n\
             cargo install cargo-ndk\n\
             rustup target add aarch64-linux-android\n\
             # export ANDROID_NDK_HOME=/path/to/android-ndk    # sesuaikan\n\
             cargo ndk -t arm64-v8a build --release\n\
             ./target/release/trade-bot package-app\n\
             # Hasil: dist/android-termux/trade-bot (ARM64 ELF) sudah ter-copy otomatis.\n\
             cd dist && zip -r android-termux.zip android-termux\n\
             ```\n\
             Transfer `android-termux.zip` ke HP, unzip di Termux, lalu langkah di HP:\n\
             1. Pastikan izin baterai aplikasi **Termux** disetel ke **Unrestricted / Jangan Optimalkan**.\n\
             2. `cd android-termux && bash setup-termux.sh` (otomatis deteksi binary, skip build).\n\
             3. Salin `.env.example` ke `.env` dan isi API Key serta `TELEGRAM_BOT_TOKEN`.\n\
             4. `./start-daemon-android.sh` untuk menyalakan worker 24 jam dengan `termux-wake-lock`.\n\
             5. `./start-gui-android.sh` untuk membuka Dashboard Web App di Chrome Android (`http://127.0.0.1:8787`).\n\n\
             ## Mode B (Fallback): Build On-Device\n\
             Jika dev machine Anda tidak punya NDK, salin seluruh repo (termasuk `Cargo.toml` + `src/`) \
             ke HP, lalu `bash setup-termux.sh` akan otomatis `pkg install rust clang` + `cargo build --release` \
             on-device (~5-15 menit). Selebihnya sama dengan langkah 3-5 di atas.\n",
        ),
    ]
}

/// Formats the packaging report and cross-compilation instructions for macOS, Windows `.exe`, Android Termux, and iPhone PWA.
pub fn format_cross_compile_instructions(
    windows_exe_copied: bool,
    windows_exe_source: &std::path::Path,
    android_bin_copied: bool,
    android_bin_source: &std::path::Path,
    output_dir: &std::path::Path,
) -> String {
    let win_status = if windows_exe_copied {
        format!(
            "✅ File Windows `trade-bot.exe` ditemukan di `{}` dan berhasil disalin ke `{}/windows-portable/trade-bot.exe`!",
            windows_exe_source.display(),
            output_dir.display()
        )
    } else {
        format!(
            "ℹ️ File `trade-bot.exe` belum di-cross-compile (belum ada di `{}`).\n   \
             Untuk menghasilkan `trade-bot.exe` Windows langsung dari macOS:\n   \
             • Opsi A (cargo-xwin / MSVC):\n     \
               cargo xwin build --release --target x86_64-pc-windows-msvc\n   \
             • Opsi B (MinGW / GNU):\n     \
               brew install mingw-w64 && rustup target add x86_64-pc-windows-gnu && cargo build --release --target x86_64-pc-windows-gnu\n   \
             Lalu jalankan ulang `./target/release/trade-bot package-app` agar `trade-bot.exe` otomatis masuk ke `{}/windows-portable/`.",
            windows_exe_source.display(),
            output_dir.display()
        )
    };

    let android_status = if android_bin_copied {
        format!(
            "✅ Binary Android ARM64 ditemukan di `{}` dan berhasil disalin ke `{}/android-termux/trade-bot`!\n   \
             Folder `{}/android-termux/` sekarang **self-contained** — zip & transfer saja ke HP, lalu `bash setup-termux.sh` otomatis skip build.",
            android_bin_source.display(),
            output_dir.display(),
            output_dir.display()
        )
    } else {
        format!(
            "ℹ️ Binary Android ARM64 belum di-cross-compile (belum ada di `{}`).\n   \
             Untuk menghasilkan binary ARM64 Android langsung dari macOS/Linux dev:\n   \
             • Install prasyarat (sekali saja):\n     \
               cargo install cargo-ndk && rustup target add aarch64-linux-android\n     \
               (pastikan Android NDK terpasang & env var `ANDROID_NDK_HOME` ter-set)\n   \
             • Cross-compile:\n     \
               cargo ndk -t arm64-v8a build --release\n   \
             Lalu jalankan ulang `./target/release/trade-bot package-app` agar `trade-bot` otomatis masuk ke `{}/android-termux/` dan folder jadi self-contained.",
            android_bin_source.display(),
            output_dir.display()
        )
    };

    format!(
        "========================================================================\n\
         📦  PAKET APLIKASI DESKTOP & MOBILE BERHASIL DIBUAT DI: {out}\n\
         ========================================================================\n\
         🍎 [1] Aplikasi Klik-Ganda macOS (Setara .exe untuk Mac):\n\
            - {out}/TradeBot.app              (Double-click di Finder atau geser ke Applications/Dock)\n\
            - {out}/Start-TradeBot-Mac.command (Double-click untuk membuka Desktop App GUI di Mac)\n\n\
         🪟 [2] Paket Portable Windows ({out}/windows-portable/):\n\
            - Start-TradeBot-GUI.bat          (Double-click di Windows untuk membuka Desktop GUI)\n\
            - Start-Daemon.bat                (Menjalankan background daemon di Windows)\n\
            - Run-Wizard.bat                  (Setup Wizard interaktif di Windows)\n\
            - Check-Config.bat                (Validasi config & .env di Windows)\n\
            - config.json & .env.example\n\n\
         🤖 [3] Paket Portable Android 24/7 ({out}/android-termux/ & ANDROID_GUIDE.md):\n\
            - setup-termux.sh                 (Auto-detect pre-staged binary; fallback build on-device bila perlu)\n\
            - start-daemon-android.sh         (Menyalakan daemon 24 jam + `termux-wake-lock`)\n\
            - start-gui-android.sh            (Membuka GUI di Chrome Android `http://127.0.0.1:8787`)\n\
            - stop-daemon-android.sh          (Menghentikan daemon & melepas wake-lock)\n\
            - trade-bot                       (Binary ARM64 Android ELF — ada jika sudah cross-compile dengan `cargo ndk -t arm64-v8a build --release`)\n\
            - config.json & .env.example\n\n\
         📱 [4] Aplikasi iPhone (iOS Full-Screen Web App / PWA):\n\
            - Buka `http://<IP-Mac-atau-PC-Anda>:8787` di Safari iPhone\n\
            - Tap tombol Share -> Add to Home Screen (Tambahkan ke Layar Utama)\n\n\
         🔧 [5] Status Binary Windows (.exe) dari macOS:\n\
         {win_status}\n\n\
         🔧 [6] Status Binary Android (ARM64 ELF) dari macOS:\n\
         {android_status}\n\
         ========================================================================",
        out = output_dir.display(),
        win_status = win_status,
        android_status = android_status
    )
}

/// Generates clickable macOS `.app` bundle (`TradeBot.app`), `.command` script, `windows-portable/`, and `android-termux/`.
pub fn package_desktop_app_bundles(
    output_dir: &std::path::Path,
    config_path: &std::path::Path,
) -> Result<String, DomainError> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let release_bin = cwd.join("target/release/trade-bot");
    let active_bin = if release_bin.exists() {
        release_bin
    } else {
        std::env::current_exe().unwrap_or_else(|_| cwd.join("target/debug/trade-bot"))
    };

    // 1. Create macOS TradeBot.app bundle
    let macos_contents = output_dir.join("TradeBot.app").join("Contents");
    let macos_bin_dir = macos_contents.join("MacOS");
    std::fs::create_dir_all(&macos_bin_dir).map_err(|e| DomainError::StateError {
        message: format!("Failed to create {}: {}", macos_bin_dir.display(), e),
    })?;

    let plist_xml = build_macos_info_plist("TradeBot", "local.tradebot.desktop", "0.1.0");
    std::fs::write(macos_contents.join("Info.plist"), plist_xml).map_err(|e| {
        DomainError::StateError {
            message: format!("Failed to write Info.plist: {}", e),
        }
    })?;

    let launcher_sh = build_macos_launcher_script(&cwd, &active_bin);
    let app_exec_path = macos_bin_dir.join("TradeBot");
    std::fs::write(&app_exec_path, &launcher_sh).map_err(|e| DomainError::StateError {
        message: format!("Failed to write {}: {}", app_exec_path.display(), e),
    })?;

    let command_script_path = output_dir.join("Start-TradeBot-Mac.command");
    std::fs::write(&command_script_path, &launcher_sh).map_err(|e| DomainError::StateError {
        message: format!("Failed to write {}: {}", command_script_path.display(), e),
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&app_exec_path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&app_exec_path, perms);
        }
        if let Ok(meta) = std::fs::metadata(&command_script_path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&command_script_path, perms);
        }
    }

    // 2. Create Windows portable bundle directory
    let win_dir = output_dir.join("windows-portable");
    std::fs::create_dir_all(&win_dir).map_err(|e| DomainError::StateError {
        message: format!("Failed to create {}: {}", win_dir.display(), e),
    })?;

    for (filename, content) in build_windows_launcher_scripts() {
        let script_path = win_dir.join(filename);
        std::fs::write(&script_path, content).map_err(|e| DomainError::StateError {
            message: format!("Failed to write {}: {}", script_path.display(), e),
        })?;
    }

    // Copy config.json (or generate default) and .env.example into windows-portable/
    let cfg = load_config_file(config_path).unwrap_or_default();
    let _ = save_config_file(&win_dir.join("config.json"), &cfg);
    if std::path::Path::new(".env.example").exists() {
        let _ = std::fs::copy(".env.example", win_dir.join(".env.example"));
    }

    // Check if cross-compiled Windows trade-bot.exe exists (MSVC or GNU)
    let (cross_exe, cross_exe_exists) = resolve_windows_cross_compiled_exe(&cwd);
    let windows_exe_copied = if cross_exe_exists {
        std::fs::copy(&cross_exe, win_dir.join("trade-bot.exe")).is_ok()
    } else {
        false
    };

    // 3. Create Android (Termux) portable bundle directory
    let android_dir = output_dir.join("android-termux");
    std::fs::create_dir_all(&android_dir).map_err(|e| DomainError::StateError {
        message: format!("Failed to create {}: {}", android_dir.display(), e),
    })?;

    for (filename, content) in build_android_termux_scripts() {
        let script_path = android_dir.join(filename);
        std::fs::write(&script_path, content).map_err(|e| DomainError::StateError {
            message: format!("Failed to write {}: {}", script_path.display(), e),
        })?;
        #[cfg(unix)]
        if filename.ends_with(".sh") {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(&script_path) {
                let mut perms = meta.permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(&script_path, perms);
            }
        }
    }

    let _ = save_config_file(&android_dir.join("config.json"), &cfg);
    if std::path::Path::new(".env.example").exists() {
        let _ = std::fs::copy(".env.example", android_dir.join(".env.example"));
    }
    let (android_bin, android_bin_exists) = resolve_android_cross_compiled_bin(&cwd);
    if android_bin_exists {
        let _ = std::fs::copy(&android_bin, android_dir.join("trade-bot"));
    }

    Ok(format_cross_compile_instructions(
        windows_exe_copied,
        &cross_exe,
        android_bin_exists,
        &android_bin,
        output_dir,
    ))
}

/// Dispatches CLI commands and returns user-facing output text.
pub async fn execute_cli(cli: Cli) -> Result<String, DomainError> {
    let _ = load_dotenv_file(std::path::Path::new(".env"));
    let command = cli.command.unwrap_or(Commands::Gui {
        host: "0.0.0.0".to_string(),
        port: 8787,
        no_open: false,
    });
    match command {
        Commands::InitConfig { force } => {
            if cli.config.exists() && !force {
                return Err(DomainError::InvalidConfig {
                    field: "config",
                    reason: format!(
                        "config file '{}' already exists (use --force to overwrite)",
                        cli.config.display()
                    ),
                });
            }
            let default_cfg = BotConfig::default();
            save_config_file(&cli.config, &default_cfg)?;
            Ok(format!(
                "Initialized default configuration at '{}'",
                cli.config.display()
            ))
        }

        Commands::Start { daemon, foreground } => {
            let cfg = load_config_file(&cli.config)?;
            if !cli.config.exists() {
                save_config_file(&cli.config, &cfg)?;
            }
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            if daemon && !foreground {
                let pid = spawn_background_daemon(&cli.config, &cfg, &store)?;
                Ok(format!(
                    "✓ Trading bot daemon started in background (Worker: {}, PID: {}, Exchange: {}, Mode: {}, Symbol: {}, Log: {})\n\
                     💡 Tip: Jalankan 'trade-bot monitor' atau 'trade-bot logs -f' untuk melihat aktivitas bot secara live!",
                    store.worker_id(),
                    pid,
                    cfg.exchange.provider,
                    cfg.mode,
                    cfg.symbol,
                    store.log_file_path().display()
                ))
            } else {
                run_worker_loop(&cfg, Arc::new(store), true).await?;
                Ok("Foreground worker stopped.".to_string())
            }
        }

        Commands::Stop => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            match stop_background_daemon(&store)? {
                Some(pid) => Ok(format!("Stopped background trading bot daemon (PID: {}).", pid)),
                None => Ok("Trading bot daemon is not currently running.".to_string()),
            }
        }

        Commands::Status => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            let state = store.load_state()?.unwrap_or_else(|| BotState::new(&cfg));
            let live_pid = read_pid_file(&store.pid_file_path())?
                .filter(|&pid| is_pid_alive(pid));
            Ok(format_status_report(&cfg, &state, live_pid))
        }

        Commands::Positions => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            let state = store.load_state()?.unwrap_or_else(|| BotState::new(&cfg));
            Ok(format_positions_report(&state))
        }

        Commands::Logs { lines, follow } => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            let entries = read_recent_logs(&store.log_file_path(), lines)?;
            if !follow {
                if entries.is_empty() {
                    Ok("No daemon logs found yet.".to_string())
                } else {
                    Ok(entries.join("\n"))
                }
            } else {
                println!(
                    "=== Mengikuti Live Log ({}) — Tekan Ctrl+C untuk keluar ===",
                    store.log_file_path().display()
                );
                for line in &entries {
                    println!("{}", line);
                }
                let mut prev_last = entries.last().cloned();
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(std::time::Duration::from_millis(800)) => {
                            let latest = read_recent_logs(&store.log_file_path(), 20)?;
                            if let Some(last) = latest.last() {
                                if prev_last.as_ref() != Some(last) {
                                    println!("{}", last);
                                    prev_last = Some(last.clone());
                                }
                            }
                        }
                        _ = tokio::signal::ctrl_c() => {
                            break;
                        }
                    }
                }
                Ok("Exited live log follow.".to_string())
            }
        }

        Commands::Monitor {
            refresh_ms,
            max_frames,
        } => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            let interval = refresh_ms.max(100);
            let mut step = 0usize;

            let final_frame = loop {
                let state = store.load_state()?.unwrap_or_else(|| BotState::new(&cfg));
                let live_pid = read_pid_file(&store.pid_file_path())?
                    .filter(|&pid| is_pid_alive(pid));
                let recent_logs = read_recent_logs(&store.log_file_path(), 6)?;
                let now_ms = chrono::Utc::now().timestamp_millis();

                let frame = format_live_dashboard_frame(
                    &cfg,
                    &state,
                    live_pid,
                    &recent_logs,
                    step,
                    now_ms,
                );

                // Clear terminal screen and position cursor at top-left when running interactively
                if max_frames.is_none() {
                    print!("\x1B[2J\x1B[H{}", frame);
                }
                step += 1;

                if let Some(limit) = max_frames {
                    if step >= limit {
                        break frame;
                    }
                }

                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_millis(interval)) => {}
                    _ = tokio::signal::ctrl_c() => {
                        break frame;
                    }
                }
            };
            Ok(final_frame)
        }

        Commands::Approve => {
            let cfg = load_config_file(&cli.config)?;
            let store = Arc::new(JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id));
            let fill = approve_pending_order(&cfg, Arc::clone(&store)).await?;
            let msg = format!(
                "✓ Approved & executed pending order: {} {:?} {} qty={:.3} @ {:.2} (SL={:?}, TP={:?})",
                fill.order_id,
                fill.position_side,
                fill.symbol,
                fill.executed_qty,
                fill.avg_price,
                fill.stop_loss,
                fill.take_profit
            );
            let _ = append_log_line(&store.log_file_path(), &msg);
            let tg = TelegramBotAdapter::from_env(&cfg.telegram);
            if tg.is_ready() {
                let _ = tg.send_notification(&format!("[Trade-Bot] {}", msg)).await;
            }
            Ok(msg)
        }

        Commands::Reject => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            let had_pending = reject_pending_order(&store)?;
            let msg = if had_pending {
                "✓ Pending order proposal rejected and cleared.".to_string()
            } else {
                "No pending order proposal to reject.".to_string()
            };
            let _ = append_log_line(&store.log_file_path(), &msg);
            Ok(msg)
        }

        Commands::PanicClose => {
            let cfg = load_config_file(&cli.config)?;
            let store = Arc::new(JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id));
            let stopped_pid = stop_background_daemon(&store)?;
            let closed_count = close_all_exchange_positions(&cfg, Arc::clone(&store)).await?;

            let msg = format!(
                "Panic close complete: stopped daemon PID {:?}, closed {} open position(s).",
                stopped_pid, closed_count
            );
            let _ = append_log_line(&store.log_file_path(), &msg);
            let tg = TelegramBotAdapter::from_env(&cfg.telegram);
            if tg.is_ready() {
                let _ = tg.send_notification(&format!("[Trade-Bot] {}", msg)).await;
            }
            Ok(msg)
        }

        Commands::TickOnce => {
            let cfg = load_config_file(&cli.config)?;
            let store = Arc::new(JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id));
            let report = run_single_cycle(&cfg, Arc::clone(&store)).await?;
            let line = format_cycle_report(&report);
            let _ = append_log_line(&store.log_file_path(), &line);
            Ok(line)
        }

        Commands::ConfigInfo => {
            let cfg = load_config_file(&cli.config)?;
            Ok(format_config_keys_reference(&cfg))
        }

        Commands::ActualSkill => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            if let Ok(md) = store.load_skills_markdown() {
                Ok(md)
            } else {
                let state = store.load_state()?.unwrap_or_else(|| BotState::new(&cfg));
                let md = format_skills_markdown(&cfg.symbol, &state.skill_knowledge, &state);
                let _ = store.save_skills_markdown(&md);
                Ok(md)
            }
        }

        Commands::CheckConfig => {
            let cfg = load_config_file(&cli.config)?;
            let (_, report) = format_check_config_report(&cli.config, &cfg);
            Ok(report)
        }

        Commands::Wizard { non_interactive } => run_setup_wizard(&cli.config, non_interactive),

        Commands::Query { prompt } => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            let question = prompt.join(" ");
            Ok(answer_ai_query(&question, &cfg, &store).await)
        }

        Commands::StockCheck { symbol } => {
            let cfg = load_config_file(&cli.config)?;
            let store = JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id);
            let target = symbol.as_deref().unwrap_or(&cfg.symbol);
            let decision = evaluate_stock_for_symbol(target, &cfg, &store).await?;
            Ok(format_stock_decision_report(&decision))
        }

        Commands::Gui {
            host,
            port,
            no_open,
        } => {
            let cfg = load_config_file(&cli.config)?;
            if !cli.config.exists() {
                save_config_file(&cli.config, &cfg)?;
            }
            run_desktop_gui_server(&cli.config, &cli.worker_id, &host, port, no_open).await
        }

        Commands::PackageApp { output_dir } => {
            package_desktop_app_bundles(&output_dir, &cli.config)
        }

        Commands::TelegramTest => {
            let mut cfg = load_config_file(&cli.config)?;
            cfg.telegram.enabled = true;
            let tg = TelegramBotAdapter::from_env(&cfg.telegram);
            tg.send_notification(&format!(
                "[Trade-Bot Test] Koneksi Bot Telegram berhasil! (Mode: {}, Symbol: {})",
                cfg.mode, cfg.symbol
            ))
            .await?;
            Ok("Telegram test message sent successfully.".to_string())
        }

        Commands::TelegramWhoami => {
            let mut cfg = load_config_file(&cli.config)?;
            cfg.telegram.enabled = true;
            let tg = TelegramBotAdapter::from_env(&cfg.telegram);
            let chats = tg.discover_chats().await?;
            Ok(format_telegram_whoami_report(&chats))
        }

        Commands::RunWorker => {
            let cfg = load_config_file(&cli.config)?;
            let store = Arc::new(JsonStateStore::with_worker(&cfg.data_dir, &cli.worker_id));
            run_worker_loop(&cfg, store, false).await?;
            Ok("Worker finished.".to_string())
        }
    }
}

async fn close_all_exchange_positions(
    cfg: &BotConfig,
    store: Arc<JsonStateStore>,
) -> Result<usize, DomainError> {
    let closed = match cfg.mode {
        ExecutionMode::Paper => {
            let exchange = PaperExchangeAdapter::new(cfg, Arc::clone(&store), SystemClock);
            exchange.close_all_positions(&cfg.symbol).await?
        }
        ExecutionMode::Testnet | ExecutionMode::Live => {
            let api_key = std::env::var(&cfg.exchange.api_key_env).unwrap_or_default();
            let api_secret = std::env::var(&cfg.exchange.api_secret_env).unwrap_or_default();
            let base_url = resolve_binance_base_url(cfg.mode, &cfg.exchange);
            let exchange = BinanceFuturesClient::new(
                base_url,
                api_key,
                api_secret,
                cfg.exchange.recv_window_ms,
                SystemClock,
            )
            .with_provider(cfg.exchange.provider);
            exchange.close_all_positions(&cfg.symbol).await?
        }
    };
    Ok(closed.len())
}

/// Approves and executes the currently held [`PendingOrderProposal`] in [`BotState`].
pub async fn approve_pending_order(
    cfg: &BotConfig,
    store: Arc<JsonStateStore>,
) -> Result<OrderFill, DomainError> {
    let state = store.load_state()?.unwrap_or_else(|| BotState::new(cfg));
    let Some(proposal) = state.pending_order.clone() else {
        return Err(DomainError::StateError {
            message: "Tidak ada pending order yang menunggu konfirmasi saat ini.".to_string(),
        });
    };

    let (fill, account) = match cfg.mode {
        ExecutionMode::Paper => {
            let exchange = PaperExchangeAdapter::new(cfg, Arc::clone(&store), SystemClock);
            exchange
                .set_leverage(&proposal.request.symbol, proposal.request.leverage)
                .await?;
            let fill = exchange.place_order(&proposal.request).await?;
            let acct = exchange.fetch_account(&proposal.request.symbol).await?;
            (fill, acct)
        }
        ExecutionMode::Testnet | ExecutionMode::Live => {
            let api_key = std::env::var(&cfg.exchange.api_key_env).unwrap_or_default();
            let api_secret = std::env::var(&cfg.exchange.api_secret_env).unwrap_or_default();
            let base_url = resolve_binance_base_url(cfg.mode, &cfg.exchange);
            let exchange = BinanceFuturesClient::new(
                base_url,
                api_key,
                api_secret,
                cfg.exchange.recv_window_ms,
                SystemClock,
            )
            .with_provider(cfg.exchange.provider);
            exchange
                .set_leverage(&proposal.request.symbol, proposal.request.leverage)
                .await?;
            let fill = exchange.place_order(&proposal.request).await?;
            let acct = exchange.fetch_account(&proposal.request.symbol).await?;
            (fill, acct)
        }
    };

    let mut updated_state = store.load_state()?.unwrap_or_else(|| BotState::new(cfg));
    updated_state.pending_order = None;
    updated_state.total_trades += 1;
    updated_state.recent_fills.push(fill.clone());
    updated_state.current_balance_usdt = account.total_wallet_balance;
    updated_state.open_positions = account.positions;
    store.save_state(&updated_state)?;

    Ok(fill)
}

/// Rejects and clears any held [`PendingOrderProposal`] in [`BotState`].
pub fn reject_pending_order(store: &JsonStateStore) -> Result<bool, DomainError> {
    let Some(mut state) = store.load_state()? else {
        return Ok(false);
    };
    let had_pending = state.pending_order.is_some();
    state.pending_order = None;
    store.save_state(&state)?;
    Ok(had_pending)
}

async fn run_worker_loop(
    cfg: &BotConfig,
    store: Arc<JsonStateStore>,
    print_stdout: bool,
) -> Result<(), DomainError> {
    let poll_secs = cfg.poll_interval_secs.max(1);
    let tg = TelegramBotAdapter::from_env(&cfg.telegram);
    let mut tg_offset: i64 = 0;
    let mut cycle_idx: usize = 0;

    let _ = append_log_line(
        &store.log_file_path(),
        &format!(
            "Worker loop active (mode={}, symbol={}, poll={}s, telegram_ready={})",
            cfg.mode,
            cfg.symbol,
            poll_secs,
            tg.is_ready()
        ),
    );

    if print_stdout {
        println!(
            "=== Trade-Bot Foreground Worker Active (Mode: {}, Symbol: {}, Interval: {}, Poll: {}s) ===",
            cfg.mode, cfg.symbol, cfg.interval, poll_secs
        );
        println!("Tekan Ctrl+C kapan saja untuk menghentikan bot.\n");
    }

    if tg.is_ready() {
        let _ = tg
            .send_notification(&format!(
                "[Trade-Bot] Daemon aktif di background (Mode: {}, Symbol: {}, Interval: {})\nKetik /help untuk daftar perintah monitoring.",
                cfg.mode, cfg.symbol, cfg.interval
            ))
            .await;
    }

    loop {
        cycle_idx += 1;
        if print_stdout {
            println!(
                "{} [Siklus #{}] Mengevaluasi market {} ({})...",
                spinner_glyph(cycle_idx),
                cycle_idx,
                cfg.symbol,
                cfg.interval
            );
        }

        match run_single_cycle(cfg, Arc::clone(&store)).await {
            Ok(report) => {
                let summary = format_cycle_report(&report);
                let _ = append_log_line(&store.log_file_path(), &summary);
                if print_stdout {
                    println!(
                        "  ✓ Selesai: {}\n  ⏳ Menunggu {}s untuk siklus berikutnya...",
                        summary, poll_secs
                    );
                }

                if tg.is_ready() {
                    if let Ok(Some(state)) = store.load_state() {
                        if let Some(alert) = format_telegram_cycle_notification(
                            &report,
                            &state,
                            cfg.telegram.notify_on_trade,
                            cfg.telegram.notify_on_cycle,
                        ) {
                            let _ = tg.send_notification(&alert).await;
                        }
                    }
                }
            }
            Err(err) => {
                let _ = append_log_line(&store.log_file_path(), &format!("Cycle error: {}", err));
                if print_stdout {
                    println!("  ✗ Error siklus: {}", err);
                }
            }
        }

        // Only the primary ("default") worker polls Telegram getUpdates to avoid HTTP 409 conflicts across workers
        if tg.is_ready() && cfg.telegram.listen_commands && store.is_primary_worker() {
            if let Ok(updates) = tg.fetch_updates(tg_offset).await {
                for upd in updates {
                    tg_offset = upd.update_id + 1;
                    let access = evaluate_telegram_access(
                        &upd,
                        tg.owner_id(),
                        tg.authorized_chat_id(),
                    );
                    if access == TelegramAccessDecision::DenySilent {
                        if !upd.is_group {
                            let _ = append_log_line(
                                &store.log_file_path(),
                                &format!(
                                    "Telegram private message silently ignored from non-owner sender_id={} chat_id={}",
                                    upd.sender_id, upd.chat_id
                                ),
                            );
                        } else {
                            let _ = append_log_line(
                                &store.log_file_path(),
                                &format!(
                                    "Telegram command ignored from unauthorized group chat_id={} (add '{}' to TELEGRAM_CHAT_ID in .env to authorize this Group)",
                                    upd.chat_id, upd.chat_id
                                ),
                            );
                        }
                        continue;
                    }
                    if let Some(cmd) = parse_telegram_command(&upd.text) {
                        let should_exit = handle_telegram_command(
                            cmd,
                            &upd.chat_id,
                            access,
                            cfg,
                            Arc::clone(&store),
                            &tg,
                        )
                        .await;
                        if should_exit {
                            return Ok(());
                        }
                    }
                }
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_secs(poll_secs)) => {}
            _ = tokio::signal::ctrl_c() => {
                let _ = append_log_line(&store.log_file_path(), "Received shutdown signal; exiting worker loop.");
                break;
            }
        }
    }

    Ok(())
}

/// Applies a single configuration key-value mutation requested via `/set-config <key> <value>` (Owner Private Chat only).
pub fn apply_telegram_config_mutation(
    cfg: &mut BotConfig,
    key: &str,
    value: &str,
) -> Result<String, String> {
    let k = key.trim().to_lowercase();
    let v = value.trim();
    if k.is_empty() || v.is_empty() {
        return Err(
            "Format: /set-config <key> <value> (contoh: /set-config symbol ETHUSDT)".to_string(),
        );
    }
    match k.as_str() {
        "symbol" => {
            cfg.symbol = v.to_uppercase();
            Ok(format!("✅ Config `symbol` berhasil diubah menjadi `{}`.", cfg.symbol))
        }
        "interval" => {
            cfg.interval = v.to_string();
            Ok(format!("✅ Config `interval` berhasil diubah menjadi `{}`.", cfg.interval))
        }
        "decision_policy" => {
            cfg.strategy.decision_policy = match v.to_lowercase().as_str() {
                "auto" => DecisionPolicy::Auto,
                "confirm_by_chat" => DecisionPolicy::ConfirmByChat,
                "skip" => DecisionPolicy::Skip,
                _ => return Err("Nilai `decision_policy` harus: auto | confirm_by_chat | skip".to_string()),
            };
            Ok(format!(
                "✅ Config `decision_policy` berhasil diubah menjadi `{}`.",
                cfg.strategy.decision_policy
            ))
        }
        "min_order_usdt" => {
            let num: f64 = v
                .parse()
                .map_err(|_| "Nilai `min_order_usdt` harus berupa angka.".to_string())?;
            cfg.risk.min_order_usdt = num;
            Ok(format!("✅ Config `min_order_usdt` berhasil diubah menjadi `${:.2}`.", num))
        }
        "max_order_usdt" => {
            let num: f64 = v
                .parse()
                .map_err(|_| "Nilai `max_order_usdt` harus berupa angka.".to_string())?;
            cfg.risk.max_order_usdt = num;
            Ok(format!("✅ Config `max_order_usdt` berhasil diubah menjadi `${:.2}`.", num))
        }
        "leverage" => {
            let lev: u32 = v
                .parse()
                .map_err(|_| "Nilai `leverage` harus berupa bilangan bulat positif.".to_string())?;
            cfg.risk.leverage = lev;
            Ok(format!("✅ Config `leverage` berhasil diubah menjadi `{}x`.", lev))
        }
        _ => Err(format!(
            "Key `{}` tidak didukung via chat. Gunakan: symbol, interval, decision_policy, min_order_usdt, max_order_usdt, leverage.",
            k
        )),
    }
}

async fn handle_telegram_command(
    cmd: TelegramCommand,
    reply_chat_id: &str,
    access: TelegramAccessDecision,
    cfg: &BotConfig,
    store: Arc<JsonStateStore>,
    tg: &TelegramBotAdapter,
) -> bool {
    if access == TelegramAccessDecision::DenySilent {
        return false;
    }
    let is_group = access == TelegramAccessDecision::AuthorizedGroup;

    match cmd {
        TelegramCommand::Status => {
            let state = store
                .load_state()
                .ok()
                .flatten()
                .unwrap_or_else(|| BotState::new(cfg));
            let live_pid = read_pid_file(&store.pid_file_path())
                .ok()
                .flatten()
                .filter(|&pid| is_pid_alive(pid));
            let raw = format_status_report(cfg, &state, live_pid);
            let out = if is_group {
                sanitize_group_non_pii(&raw)
            } else {
                raw
            };
            let _ = tg.send_message_to_chat(reply_chat_id, &out).await;
            false
        }
        TelegramCommand::Positions => {
            let state = store
                .load_state()
                .ok()
                .flatten()
                .unwrap_or_else(|| BotState::new(cfg));
            let raw = format_positions_report(&state);
            let out = if is_group {
                sanitize_group_non_pii(&raw)
            } else {
                raw
            };
            let _ = tg.send_message_to_chat(reply_chat_id, &out).await;
            false
        }
        TelegramCommand::Logs => {
            let lines = read_recent_logs(&store.log_file_path(), 10).unwrap_or_default();
            let raw = if lines.is_empty() {
                "No logs yet.".to_string()
            } else {
                lines.join("\n")
            };
            let out = if is_group {
                sanitize_group_non_pii(&raw)
            } else {
                raw
            };
            let _ = tg.send_message_to_chat(reply_chat_id, &out).await;
            false
        }
        TelegramCommand::Config => {
            let raw = format!(
                "=== Active Config ===\nExchange: {}\nMode: {}\nSymbol: {} ({})\nDecision Policy: {}\nSizing Mode: {} (Min: ${:.2}, Max: ${:.2}, +EV: {})\nLeverage: {}x\nRisk/Trade: {:.2}%\nSL/TP ATR: {:.1}x / {:.1}x\nMax Daily Drawdown: {:.1}%\nAI Enabled: {}",
                cfg.exchange.provider,
                cfg.mode,
                cfg.symbol,
                cfg.interval,
                cfg.strategy.decision_policy,
                cfg.risk.sizing_mode,
                cfg.risk.min_order_usdt,
                cfg.risk.max_order_usdt,
                cfg.risk.require_positive_ev,
                cfg.risk.leverage,
                cfg.risk.risk_per_trade_pct * 100.0,
                cfg.risk.atr_sl_multiplier,
                cfg.risk.atr_tp_multiplier,
                cfg.risk.max_daily_drawdown_pct * 100.0,
                cfg.ai.enabled
            );
            let out = if is_group {
                sanitize_group_non_pii(&raw)
            } else {
                raw
            };
            let _ = tg.send_message_to_chat(reply_chat_id, &out).await;
            false
        }
        TelegramCommand::SetConfig { key, value } => {
            if is_group {
                let _ = tg
                    .send_message_to_chat(
                        reply_chat_id,
                        "🔒 Perubahan konfigurasi (/set-config) DILARANG di dalam Grup Telegram. Hanya Owner yang dapat mengubah konfigurasi melalui Private Chat (DM).",
                    )
                    .await;
                return false;
            }
            let mut updated_cfg = cfg.clone();
            match apply_telegram_config_mutation(&mut updated_cfg, &key, &value) {
                Ok(msg) => {
                    let override_path =
                        std::path::Path::new(&cfg.data_dir).join("config_override.json");
                    let _ = save_config_file(&override_path, &updated_cfg);
                    let _ = tg.send_message_to_chat(reply_chat_id, &msg).await;
                }
                Err(err) => {
                    let _ = tg
                        .send_message_to_chat(reply_chat_id, &format!("⚠️ {}", err))
                        .await;
                }
            }
            false
        }
        TelegramCommand::ActualSkill => {
            let raw = store.load_skills_markdown().unwrap_or_else(|_| {
                let state = store
                    .load_state()
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| BotState::new(cfg));
                format_skills_markdown(&cfg.symbol, &state.skill_knowledge, &state)
            });
            let out = if is_group {
                sanitize_group_non_pii(&raw)
            } else {
                raw
            };
            let _ = tg.send_message_to_chat(reply_chat_id, &out).await;
            false
        }
        TelegramCommand::Query(question) => {
            let q_lower = question.to_lowercase();
            if is_group
                && (q_lower.contains("ubah config")
                    || q_lower.contains("ganti config")
                    || q_lower.contains("set-config")
                    || q_lower.contains("set config"))
            {
                let _ = tg
                    .send_message_to_chat(
                        reply_chat_id,
                        "🔒 Perubahan konfigurasi dilarang di dalam Grup Telegram. Silakan tanyakan informasi pasar/sinyal non-PII atau hubungi Owner via Private Chat.",
                    )
                    .await;
                return false;
            }
            let raw_reply = answer_ai_query(&question, cfg, &store).await;
            let out = if is_group {
                sanitize_group_non_pii(&raw_reply)
            } else {
                raw_reply
            };
            let _ = tg.send_message_to_chat(reply_chat_id, &out).await;
            false
        }
        TelegramCommand::StockCheck(sym) => {
            let target = if sym.trim().is_empty() {
                cfg.symbol.as_str()
            } else {
                sym.trim()
            };
            let raw_reply = match evaluate_stock_for_symbol(target, cfg, &store).await {
                Ok(dec) => format_stock_decision_report(&dec),
                Err(e) => format!("⚠️ Gagal menganalisa saham '{}': {}", target, e),
            };
            let out = if is_group {
                sanitize_group_non_pii(&raw_reply)
            } else {
                raw_reply
            };
            let _ = tg.send_message_to_chat(reply_chat_id, &out).await;
            false
        }
        TelegramCommand::Approve => {
            match approve_pending_order(cfg, Arc::clone(&store)).await {
                Ok(fill) => {
                    let msg = format!(
                        "✅ [APPROVED] Order berhasil dieksekusi: {} {:?} {} qty={:.3} @ {:.2} (SL={:?}, TP={:?})",
                        fill.order_id,
                        fill.position_side,
                        fill.symbol,
                        fill.executed_qty,
                        fill.avg_price,
                        fill.stop_loss,
                        fill.take_profit
                    );
                    let _ = append_log_line(&store.log_file_path(), &msg);
                    let _ = tg.send_message_to_chat(reply_chat_id, &msg).await;
                }
                Err(err) => {
                    let _ = tg
                        .send_message_to_chat(
                            reply_chat_id,
                            &format!("⚠️ Gagal eksekusi /approve: {}", err),
                        )
                        .await;
                }
            }
            false
        }
        TelegramCommand::Reject => {
            let had_pending = reject_pending_order(&store).unwrap_or(false);
            let msg = if had_pending {
                "🚫 [REJECTED] Proposal order yang tertahan telah dibatalkan."
            } else {
                "ℹ️ Tidak ada proposal order yang tertahan saat ini."
            };
            let _ = append_log_line(&store.log_file_path(), msg);
            let _ = tg.send_message_to_chat(reply_chat_id, msg).await;
            false
        }
        TelegramCommand::Panic => {
            let closed = close_all_exchange_positions(cfg, Arc::clone(&store))
                .await
                .unwrap_or(0);
            let _ = stop_background_daemon(&store);
            let _ = tg
                .send_message_to_chat(
                    reply_chat_id,
                    &format!(
                        "[PANIC CLOSE] Daemon dihentikan & {} posisi terbuka telah ditutup.",
                        closed
                    ),
                )
                .await;
            true
        }
        TelegramCommand::Help => {
            let _ = tg
                .send_message_to_chat(reply_chat_id, &format_telegram_help())
                .await;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::domain::{
        AgentDecision, DecisionPolicy, OrderFill, OrderSide, Position, PositionSide, SignalAction,
        TechnicalSignal,
    };

    #[test]
    fn should_format_status_positions_and_cycle_reports() {
        let cfg = BotConfig::default();
        let mut state = BotState::new(&cfg);
        state.last_decision = Some(AgentDecision {
            action: SignalAction::Long,
            confidence: 0.78,
            technical_reason: "EMA9 > EMA21".to_string(),
            ai_reason: None,
        });
        state.open_positions.push(Position {
            symbol: "BTCUSDT".to_string(),
            side: PositionSide::Long,
            quantity: 0.02,
            entry_price: 65_000.0,
            mark_price: 65_500.0,
            unrealized_pnl: 10.0,
            leverage: 3,
            stop_loss: Some(64_200.0),
            take_profit: Some(66_600.0),
        });
        state.recent_fills.push(OrderFill {
            order_id: "paper-1".to_string(),
            symbol: "BTCUSDT".to_string(),
            side: OrderSide::Buy,
            position_side: PositionSide::Long,
            executed_qty: 0.02,
            avg_price: 65_000.0,
            stop_loss: Some(64_200.0),
            take_profit: Some(66_600.0),
            realized_pnl: 0.0,
            timestamp_ms: 1_700_000_000_000,
        });

        let status_txt = format_status_report(&cfg, &state, Some(4321));
        assert!(status_txt.contains("RUNNING (PID 4321)"));
        assert!(status_txt.contains("BTCUSDT"));
        assert!(format_action_badge(SignalAction::Short).contains("SHORT"));
        assert!(format_action_badge(SignalAction::Hold).contains("HOLD"));
        assert!(format_action_badge(SignalAction::Close).contains("CLOSE"));

        let pos_txt = format_positions_report(&state);
        assert!(pos_txt.contains("Qty: 0.020"));
        assert!(pos_txt.contains("paper-1"));

        let cycle = CycleReport {
            timestamp_ms: 1_700_000_000_000,
            symbol: "BTCUSDT".to_string(),
            technical: TechnicalSignal {
                action: SignalAction::Long,
                fast_ema: 65_100.0,
                slow_ema: 64_800.0,
                rsi: 56.0,
                atr: 150.0,
                last_price: 65_200.0,
                confidence: 0.75,
                reason: "Bullish".to_string(),
            },
            ai: None,
            decision: state.last_decision.unwrap(),
            executed_order: state.recent_fills.first().cloned(),
            pending_order: None,
            probability: None,
            closed_positions: 0,
        };
        let cycle_txt = format_cycle_report(&cycle);
        assert!(cycle_txt.contains("EXECUTED paper-1"));
    }

    #[tokio::test]
    async fn should_execute_cli_commands_init_tick_status_positions_logs_and_panic_close() {
        let temp_dir = std::env::temp_dir().join(format!(
            "trade_bot_cli_test_{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let cfg_path = temp_dir.join("config.toml");

        // 1. InitConfig
        let out_init = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::InitConfig { force: false }),
        })
        .await
        .unwrap();
        assert!(out_init.contains("Initialized default configuration"));

        // Customize data_dir & unreachable public_base_url so paper tick runs deterministically offline
        let mut cfg = load_config_file(&cfg_path).unwrap();
        cfg.data_dir = temp_dir.join(".trade-bot").to_string_lossy().to_string();
        cfg.exchange.live_base_url = "http://127.0.0.1:9".to_string();
        cfg.strategy.min_confidence = 0.50;
        cfg.strategy.decision_policy = DecisionPolicy::ConfirmByChat;
        save_config_file(&cfg_path, &cfg).unwrap();

        // 2. TickOnce (with ConfirmByChat -> holds pending proposal)
        let out_tick = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::TickOnce),
        })
        .await
        .unwrap();
        assert!(out_tick.contains("Symbol=BTCUSDT"));

        // 2b. Approve pending order via CLI
        let out_approve = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::Approve),
        })
        .await
        .unwrap();
        assert!(out_approve.contains("Approved & executed pending order"));

        // 2c. Reject when no pending order
        let out_reject = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::Reject),
        })
        .await
        .unwrap();
        assert!(out_reject.contains("No pending order proposal"));

        // 3. Status
        let out_status = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::Status),
        })
        .await
        .unwrap();
        assert!(out_status.contains("STOPPED"));

        // 4. Positions
        let out_pos = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::Positions),
        })
        .await
        .unwrap();
        assert!(out_pos.contains("Active Futures Positions"));

        // 5. Logs
        let out_logs = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::Logs {
                lines: 10,
                follow: false,
            }),
        })
        .await
        .unwrap();
        assert!(out_logs.contains("Symbol=BTCUSDT"));

        // 5b. Monitor (bounded 2 frames)
        let out_mon = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::Monitor {
                refresh_ms: 10,
                max_frames: Some(2),
            }),
        })
        .await
        .unwrap();
        assert!(out_mon.contains("TRADE-BOT LIVE ACTIVITY MONITOR"));

        // 6. PanicClose & Stop
        let out_stop = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::Stop),
        })
        .await
        .unwrap();
        assert!(out_stop.contains("not currently running"));

        let out_panic = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::PanicClose),
        })
        .await
        .unwrap();
        assert!(out_panic.contains("Panic close complete"));

        // 7. ConfigInfo, ActualSkill, CheckConfig, Query & Wizard (with SQLite .db config)
        let out_cfg_info = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::ConfigInfo),
        })
        .await
        .unwrap();
        assert!(out_cfg_info.contains("strategy.decision_policy"));
        assert!(out_cfg_info.contains("risk.sizing_mode"));
        assert!(out_cfg_info.contains("risk.require_positive_ev"));
        assert!(out_cfg_info.contains("exchange.provider"));
        assert!(out_cfg_info.contains("ai.system_prompt_env"));
        assert!(out_cfg_info.contains("telegram.enabled"));

        let out_skill = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::ActualSkill),
        })
        .await
        .unwrap();
        assert!(out_skill.contains("Trade-Bot Learned Skills & Context"));

        let out_check = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::CheckConfig),
        })
        .await
        .unwrap();
        assert!(out_check.contains("SEMUA REQUIREMENT TERPENUHI"));

        let out_query = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::Query {
                prompt: vec!["kenapa".to_string(), "belum".to_string(), "beli?".to_string()],
            }),
        })
        .await
        .unwrap();
        assert!(out_query.contains("AI Trade-Bot Assistant"));

        let sqlite_cfg_path = temp_dir.join("bot_config.db");
        let out_wizard = execute_cli(Cli {
            config: sqlite_cfg_path.clone(),
            worker_id: "worker-2".to_string(),
            command: Some(Commands::Wizard {
                non_interactive: true,
            }),
        })
        .await
        .unwrap();
        assert!(out_wizard.contains("Wizard Setup Selesai"));
        assert!(sqlite_cfg_path.exists());

        // 7b. Desktop App GUI HTTP routes + iOS/Android PWA manifest
        let (st_html, ct_html, html_body) =
            handle_gui_http_request("GET", "/", "", &cfg_path, "default").await;
        assert_eq!(st_html, 200);
        assert!(ct_html.contains("text/html"));
        assert!(html_body.contains("Trade-Bot Desktop App"));
        assert!(html_body.contains("apple-mobile-web-app-capable"));

        let (st_manifest, ct_manifest, manifest_body) =
            handle_gui_http_request("GET", "/manifest.json", "", &cfg_path, "default").await;
        assert_eq!(st_manifest, 200);
        assert!(ct_manifest.contains("application/manifest+json"));
        assert!(manifest_body.contains("\"display\":\"standalone\""));

        let (st_api, _, api_body) =
            handle_gui_http_request("GET", "/api/status", "", &cfg_path, "default").await;
        assert_eq!(st_api, 200);
        assert!(api_body.contains("BTCUSDT"));

        let (st_act, _, act_body) = handle_gui_http_request(
            "POST",
            "/api/action",
            "{\"action\":\"tick_once\"}",
            &cfg_path,
            "default",
        )
        .await;
        assert_eq!(st_act, 200);
        assert!(act_body.contains("Symbol=BTCUSDT"));

        let (st_q, _, q_body) = handle_gui_http_request(
            "POST",
            "/api/query",
            "{\"question\":\"status bot?\"}",
            &cfg_path,
            "default",
        )
        .await;
        assert_eq!(st_q, 200);
        assert!(q_body.contains("AI Trade-Bot Assistant"));

        let (st_cfg, _, cfg_body) = handle_gui_http_request(
            "POST",
            "/api/config",
            "{\"provider\":\"bybit\",\"mode\":\"paper\",\"symbol\":\"ETHUSDT\",\"decision_policy\":\"auto\",\"min_order_usdt\":20.0,\"max_order_usdt\":500.0}",
            &cfg_path,
            "default",
        )
        .await;
        assert_eq!(st_cfg, 200);
        assert!(cfg_body.contains("berhasil disimpan"));

        let (st_404, _, _) =
            handle_gui_http_request("GET", "/unknown", "", &cfg_path, "default").await;
        assert_eq!(st_404, 404);

        // 7c. PackageApp (macOS .app bundle + Windows portable directory + Android Termux directory)
        let dist_dir = temp_dir.join("dist_test");
        let out_pkg = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::PackageApp {
                output_dir: dist_dir.clone(),
            }),
        })
        .await
        .unwrap();
        assert!(out_pkg.contains("PAKET APLIKASI DESKTOP & MOBILE BERHASIL DIBUAT"));
        assert!(dist_dir.join("TradeBot.app/Contents/Info.plist").exists());
        assert!(dist_dir.join("TradeBot.app/Contents/MacOS/TradeBot").exists());
        assert!(dist_dir.join("Start-TradeBot-Mac.command").exists());
        assert!(dist_dir.join("windows-portable/Start-TradeBot-GUI.bat").exists());
        assert!(dist_dir.join("windows-portable/config.json").exists());
        assert!(dist_dir.join("android-termux/setup-termux.sh").exists());
        assert!(dist_dir.join("android-termux/start-daemon-android.sh").exists());
        assert!(dist_dir.join("android-termux/start-gui-android.sh").exists());
        assert!(dist_dir.join("android-termux/stop-daemon-android.sh").exists());
        assert!(dist_dir.join("android-termux/README-ANDROID.md").exists());

        let copied_msg = format_cross_compile_instructions(
            true,
            std::path::Path::new("target/x86_64-pc-windows-msvc/release/trade-bot.exe"),
            true,
            std::path::Path::new("target/aarch64-linux-android/release/trade-bot"),
            &dist_dir,
        );
        assert!(copied_msg.contains("berhasil disalin"));
        assert!(copied_msg.contains("self-contained"));

        let missing_msg = format_cross_compile_instructions(
            false,
            std::path::Path::new("target/x86_64-pc-windows-msvc/release/trade-bot.exe"),
            false,
            std::path::Path::new("target/aarch64-linux-android/release/trade-bot"),
            &dist_dir,
        );
        assert!(missing_msg.contains("cargo ndk -t arm64-v8a"));
        assert!(missing_msg.contains("cargo install cargo-ndk"));

        // 8. Telegram command handlers (with disabled Telegram adapter so no network call is made)
        let store = Arc::new(JsonStateStore::new(&cfg.data_dir));
        let tg = TelegramBotAdapter::new(cfg.telegram.clone(), "".to_string(), "".to_string());
        let group_chat_id = "-100987654321";
        let group_access = TelegramAccessDecision::AuthorizedGroup;
        let owner_access = TelegramAccessDecision::OwnerPrivate;

        assert!(!handle_telegram_command(TelegramCommand::Status, group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Positions, group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Logs, group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Config, group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::SetConfig { key: "symbol".to_string(), value: "ETHUSDT".to_string() }, group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::SetConfig { key: "symbol".to_string(), value: "ETHUSDT".to_string() }, "123456789", owner_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::ActualSkill, group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Query("".to_string()), group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Query("ubah config ke ethusdt".to_string()), group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Query("apa kabar bot?".to_string()), group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Approve, group_chat_id, owner_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Reject, group_chat_id, owner_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Help, group_chat_id, group_access, &cfg, Arc::clone(&store), &tg).await);
        assert!(!handle_telegram_command(TelegramCommand::Status, "999999", TelegramAccessDecision::DenySilent, &cfg, Arc::clone(&store), &tg).await);
        assert!(handle_telegram_command(TelegramCommand::Panic, group_chat_id, owner_access, &cfg, Arc::clone(&store), &tg).await);

        let mut test_cfg = BotConfig::default();
        assert!(apply_telegram_config_mutation(&mut test_cfg, "symbol", "solusdt").is_ok());
        assert_eq!(test_cfg.symbol, "SOLUSDT");
        assert!(apply_telegram_config_mutation(&mut test_cfg, "interval", "15m").is_ok());
        assert!(apply_telegram_config_mutation(&mut test_cfg, "decision_policy", "confirm_by_chat").is_ok());
        assert!(apply_telegram_config_mutation(&mut test_cfg, "min_order_usdt", "25").is_ok());
        assert!(apply_telegram_config_mutation(&mut test_cfg, "max_order_usdt", "500").is_ok());
        assert!(apply_telegram_config_mutation(&mut test_cfg, "leverage", "5").is_ok());
        assert!(apply_telegram_config_mutation(&mut test_cfg, "unknown_key", "1").is_err());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn should_format_live_dashboard_frame_and_elapsed_durations() {
        assert_eq!(spinner_glyph(0), "⠋");
        assert_eq!(spinner_glyph(1), "⠙");
        assert_eq!(spinner_glyph(10), "⠋");

        assert_eq!(format_elapsed_duration(None, 10_000), "never");
        assert_eq!(format_elapsed_duration(Some(5_000), 12_000), "7s");
        assert_eq!(format_elapsed_duration(Some(0), 125_000), "2m 5s");
        assert_eq!(format_elapsed_duration(Some(0), 3_725_000), "1h 2m 5s");

        let cfg = BotConfig::default();
        let mut state = BotState::new(&cfg);
        state.started_at_ms = Some(1_000);
        state.last_tick_ms = Some(8_000);

        let logs = vec!["[2026-11-15] Symbol=BTCUSDT | Decision=Long".to_string()];
        let running_frame =
            format_live_dashboard_frame(&cfg, &state, Some(8888), &logs, 0, 12_000);
        assert!(running_frame.contains("[ACTIVE / RUNNING] (PID: 8888)"));
        assert!(running_frame.contains("Last tick: 4s ago"));
        assert!(running_frame.contains("Uptime: 11s"));

        let stopped_frame = format_live_dashboard_frame(&cfg, &state, None, &[], 1, 12_000);
        assert!(stopped_frame.contains("[STOPPED]"));
    }

    #[test]
    fn should_resolve_windows_and_android_binaries_and_generate_termux_scripts() {
        let root = std::env::temp_dir().join(format!(
            "trade-bot-cross-resolve-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        // 1. Missing binaries return default paths with false
        let (win_default, win_found) = resolve_windows_cross_compiled_exe(&root);
        assert!(!win_found);
        assert!(win_default.ends_with("target/x86_64-pc-windows-msvc/release/trade-bot.exe"));

        let (and_default, and_found) = resolve_android_cross_compiled_bin(&root);
        assert!(!and_found);
        assert!(and_default.ends_with("target/aarch64-linux-android/release/trade-bot"));

        // 2. GNU Windows target found when MSVC missing
        let gnu_exe = root.join("target/x86_64-pc-windows-gnu/release/trade-bot.exe");
        std::fs::create_dir_all(gnu_exe.parent().unwrap()).unwrap();
        std::fs::write(&gnu_exe, b"MZ-gnu").unwrap();
        let (win_gnu, win_gnu_found) = resolve_windows_cross_compiled_exe(&root);
        assert!(win_gnu_found);
        assert_eq!(win_gnu, gnu_exe);

        // 3. MSVC Windows target takes priority when both exist
        let msvc_exe = root.join("target/x86_64-pc-windows-msvc/release/trade-bot.exe");
        std::fs::create_dir_all(msvc_exe.parent().unwrap()).unwrap();
        std::fs::write(&msvc_exe, b"MZ-msvc").unwrap();
        let (win_msvc, win_msvc_found) = resolve_windows_cross_compiled_exe(&root);
        assert!(win_msvc_found);
        assert_eq!(win_msvc, msvc_exe);

        // 4. Android ARM64 target found
        let android_bin = root.join("target/aarch64-linux-android/release/trade-bot");
        std::fs::create_dir_all(android_bin.parent().unwrap()).unwrap();
        std::fs::write(&android_bin, b"ELF-android").unwrap();
        let (and_path, and_ok) = resolve_android_cross_compiled_bin(&root);
        assert!(and_ok);
        assert_eq!(and_path, android_bin);

        // 5. Termux scripts contain wake-lock and daemon/gui commands
        let scripts = build_android_termux_scripts();
        assert_eq!(scripts.len(), 5);
        assert!(scripts
            .iter()
            .any(|(name, body)| *name == "start-daemon-android.sh"
                && body.contains("termux-wake-lock")));

        // 6. setup-termux.sh prioritizes pre-staged binary, falls back to on-device build,
        //    and prints the cargo-ndk cross-compile instructions when neither is present.
        let setup = scripts
            .iter()
            .find(|(n, _)| *n == "setup-termux.sh")
            .map(|(_, body)| *body)
            .unwrap();
        assert!(setup.contains("if [ -x \"./trade-bot\" ]"));
        assert!(setup.contains("Skip build"));
        assert!(setup.contains("elif [ -f \"Cargo.toml\" ]"));
        assert!(setup.contains("cargo ndk -t arm64-v8a build --release"));
        assert!(setup.contains("cargo install cargo-ndk"));

        // 7. README-ANDROID.md documents both Mode A (pre-built) and Mode B (on-device build).
        let readme_android = scripts
            .iter()
            .find(|(n, _)| *n == "README-ANDROID.md")
            .map(|(_, body)| *body)
            .unwrap();
        assert!(readme_android.contains("Mode A"));
        assert!(readme_android.contains("Mode B"));
        assert!(readme_android.contains("cargo ndk -t arm64-v8a"));

        // 8. format_cross_compile_instructions reports Android status (both success & fallback paths).
        let out_dir = root.join("dist");
        let ok_msg = format_cross_compile_instructions(
            true,
            &msvc_exe,
            true,
            &android_bin,
            &out_dir,
        );
        assert!(ok_msg.contains("Binary Android ARM64 ditemukan"));
        assert!(ok_msg.contains("self-contained"));

        let empty_root = std::env::temp_dir().join(format!(
            "trade-bot-missing-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(2)
        ));
        let (_, _) = resolve_android_cross_compiled_bin(&empty_root);
        let miss_msg = format_cross_compile_instructions(
            false,
            &empty_root.join("target/x86_64-pc-windows-msvc/release/trade-bot.exe"),
            false,
            &empty_root.join("target/aarch64-linux-android/release/trade-bot"),
            &out_dir,
        );
        assert!(miss_msg.contains("belum di-cross-compile"));
        assert!(miss_msg.contains("cargo ndk -t arm64-v8a build --release"));
        assert!(miss_msg.contains("ANDROID_NDK_HOME"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn should_execute_stock_check_cli_and_gui_endpoint() {
        let temp_dir = std::env::temp_dir().join(format!(
            "trade-bot-stock-check-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let cfg_path = temp_dir.join("config.json");

        let mut cfg = BotConfig::default();
        cfg.data_dir = temp_dir.join(".state").to_string_lossy().to_string();
        cfg.market_intel.enabled = false; // Deterministic offline test
        cfg.ai.enabled = false;
        save_config_file(&cfg_path, &cfg).unwrap();

        let cli_out = execute_cli(Cli {
            config: cfg_path.clone(),
            worker_id: "default".to_string(),
            command: Some(Commands::StockCheck {
                symbol: Some("BBCA.JK".to_string()),
            }),
        })
        .await
        .unwrap();
        assert!(cli_out.contains("ANALISA KEPUTUSAN BELI SAHAM / ASET: BBCA.JK"));

        let (status_code, _, body_str) = handle_gui_http_request(
            "POST",
            "/api/stock-check",
            r#"{"symbol":"BBRI.JK"}"#,
            &cfg_path,
            "default",
        )
        .await;
        assert_eq!(status_code, 200);
        assert!(body_str.contains("BBRI.JK"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
