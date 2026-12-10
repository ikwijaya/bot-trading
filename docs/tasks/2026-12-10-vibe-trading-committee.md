# Multi-Agent Research Committee (Bull vs Bear vs Risk Review)

- **Date:** 2026-12-10
- **Author (Requestor):** irpankusuma
- **Model:** Plan: Auto | Execution: Auto
- **Repository / CI/CD:** trade (monolith, Rust) → project default
- **Status:** Done
- **Plan approved by:** irpankusuma, 2026-12-10 (PII dikonfirmasi: fitur ini tidak memproses PII)
- **Plan artifact:** /tmp/session-20261210-2236/plan-vibe-trading-committee.md

## 1. Summary
Mengadopsi mekanisme **Research Committee** dari `HKUDS/Vibe-Trading` ke `trade-bot` melalui opsi `ai.committee_mode` (default `false`). Saat aktif, `HttpAiAdvisor` menjalankan 3 peran secara paralel (**Bull Analyst**, **Bear Analyst**, **Risk Reviewer**) dan menggabungkannya secara deterministik di `src/core/committee.rs` — termasuk mekanisme **Risk Veto** — menjadi satu `AiAssessment` akhir sebelum keputusan order dieksekusi.

## 2. Context
Sebelumnya `HttpAiAdvisor` hanya mengirim satu prompt generik ke LLM. Dengan pola komite multi-agen ala Vibe-Trading, sudut pandang bullish, bearish, dan audit risiko dipisahkan sehingga keputusan lebih terstruktur dan risiko ekstrem dapat di-veto sebelum order dibuat.

## 3. Flow
### 3.1 Overview
1. `HybridTradingAgent` memanggil `AiAdvisorPort::assess_market(symbol, signal, open_positions)`.
2. `HttpAiAdvisor` memeriksa `ai.enabled`, `api_key`, dan `ai.committee_mode`.
3. Jika `committee_mode == false`, alur single-prompt lama dijalankan seperti biasa.
4. Jika `committee_mode == true`, `HttpAiAdvisor` membangun prompt per peran via `build_committee_role_prompt` dan memanggil LLM secara paralel (`tokio::join!`) untuk `Bull`, `Bear`, dan `Risk`.
5. Hasil ketiga peran digabungkan secara deterministik oleh `synthesize_committee_verdict`:
   - Jika `Risk` mengembalikan `Hold`/`Close` dengan confidence `>= 0.65` → **Risk Veto** aktif, hasil langsung `Hold`/`Close`.
   - Jika tidak di-veto, selisih skor `Bull (Long)` vs `Bear (Short)` harus `>= 0.10` untuk memilih arah; jika seimbang → `Hold`.
6. `CommitteeVerdict::into_assessment()` mengembalikan `AiAssessment` dengan ringkasan `[Bull | Bear | Risk]` ke `HybridTradingAgent`.

### 3.2 Diagram
```mermaid
flowchart TD
    A[assess_market] --> B{committee_mode?}
    B -- false --> C[Single-prompt LLM]
    B -- true --> D[tokio::join! Bull / Bear / Risk]
    D --> E{Risk Veto >= 0.65?}
    E -- ya --> F[Hold / Close + Risk Veto]
    E -- tidak --> G{Margin Bull vs Bear >= 0.10?}
    G -- ya --> H[Long / Short + adjusted confidence]
    G -- tidak --> I[Hold]
    F --> J[AiAssessment]
    H --> J
    I --> J
```

### 3.3 Error & edge-case flow
- Jika 1 atau 2 peran gagal/timeout pada HTTP LLM, `request_committee_role` mengembalikan `None` sehingga komite tetap menghasilkan verdict dari peran yang tersedia (fail-safe).
- Jika ketiga peran gagal (`None`), verdict otomatis `Hold`.
- Nilai confidence di luar `0.0..=1.0` atau `NaN` di-clamp aman ke `0.0..=1.0`.
- Config lama tanpa field `committee_mode` otomatis ter-deserialize sebagai `false`.

### 3.4 ASCII Wireframe Evidence
N/A (backend/core task, tidak menyentuh frontend).

## 4. Changes
| File | Change type | Description |
|------|-------------|-------------|
| `src/core/domain.rs` | modified | Tambah `committee_mode: bool` (default `false`) di `AiConfig` + tipe `CommitteeRole`, `CommitteeOpinion`, `CommitteeVerdict` |
| `src/core/committee.rs` | added | Logika pure & agnostic: `build_committee_role_prompt`, `synthesize_committee_verdict`, `CommitteeVerdict::into_assessment`, serta 6 unit test |
| `src/core/mod.rs` | modified | Ekspor modul `committee` |
| `src/adapters/ai_advisor.rs` | modified | Ekstrak helper `request_assessment` & `request_committee_role`, integrasi `committee_mode` paralel (`tokio::join!`), tambah unit test backward-compat `AiConfig` |
| `docs/tasks/2026-12-10-vibe-trading-committee.md` | added | Dokumentasi task ini |

## 5. Design Decisions
- **Core pure di `src/core/committee.rs`:** Aturan debat dan veto dipisahkan dari HTTP/env agar 100% deterministik dan mudah diuji tanpa mock HTTP.
- **Paralel via `tokio::join!`:** Menjaga latensi tetap setara 1x round-trip LLM meski menjalankan 3 peran.
- **Kontrak `AiAdvisorPort` tidak diubah:** Semua caller dan test eksisting tetap kompatibel.

### 5.1 Reusable / Shared Functions
| Function | Location | Signature (inputs → output / errors) | Injected dependencies | Used by |
|----------|----------|--------------------------------------|-----------------------|---------|
| `build_committee_role_prompt` | `src/core/committee.rs` | `(CommitteeRole, &str, &TechnicalSignal, &[Position], Option<&str>, Option<&str>) → (String, String)` | None (pure) | `HttpAiAdvisor::request_committee_role` |
| `synthesize_committee_verdict` | `src/core/committee.rs` | `(Option<&CommitteeOpinion>, Option<&CommitteeOpinion>, Option<&CommitteeOpinion>) → CommitteeVerdict` | None (pure) | `HttpAiAdvisor::assess_market` |

## 6. Tests
- Test files:
  - `src/core/committee.rs` (6 test): happy path `Long`, happy path `Short`, Risk veto, tie/konflik `Hold`, partial/total failure + clamping, dan prompt builder 3 peran.
  - `src/adapters/ai_advisor.rs` (1 test baru): backward-compatibility deserialisasi `AiConfig` tanpa `committee_mode`.
- Command run: `cargo test`
- Result: **66 passed, 0 failed** (+ 1 doc-test passed).
- Coverage: `cargo-llvm-cov` belum dijalankan; seluruh cabang logika di `src/core/committee.rs` teruji langsung oleh 6 unit test.

## 7. How to Run / Use
Aktifkan di `config.json`:
```json
"ai": {
  "enabled": true,
  "committee_mode": true,
  "endpoint_url": "https://api.openai.com/v1/chat/completions",
  "model": "gpt-4o-mini",
  "api_key_env": "AI_API_KEY",
  "weight": 0.35
}
```
Pastikan `AI_API_KEY` terisi di `.env`, lalu jalankan `tick-once` atau `start`.

## 8. Risks & Follow-ups
- `committee_mode = true` menggunakan ~3x token LLM per siklus dibanding single-prompt.
- Follow-up potensial dari Vibe-Trading: Backtest Engine, Structured Memory (`USER.md` + `theses/`), atau toggle `committee_mode` di Desktop GUI.
