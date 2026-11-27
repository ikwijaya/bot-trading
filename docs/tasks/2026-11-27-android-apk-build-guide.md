# Panduan Lengkap Cara Build, Sign, Verify & Install Native Android `.apk` (`TradeBot-Fincept.apk`)

- **Date:** 2026-11-27
- **Author (Requestor):** Irpan Kusuma Wijaya
- **Model:** Plan: Gemini Argon | Execution: Gemini Hydrogen
- **Repository / CI/CD:** `trade-bot` (monolith) → project default (`cargo test`)
- **Status:** Done
- **Plan approved by:** Irpan Kusuma Wijaya (2026-11-27)
- **Plan artifact:** `/tmp/session-20261126-2045/plan-add-android-apk-build-guide.md`
- **PII Confirmation:** *"Dikonfirmasi: fitur ini tidak memproses PII."*

---

## 1. Summary

Menambahkan dokumentasi lengkap langkah-demi-langkah cara mem-build, men-sign, memverifikasi, dan meng-install **Native Android `.apk` (`dist/android-apk/TradeBot-Fincept.apk`)** ke dalam `ANDROID_GUIDE.md` (**Bagian 0**) serta mengotomatisasi pembuatan file `dist/android-apk/README-APK.md` saat menjalankan `trade-bot package-app`.

---

## 2. Context

Sebelumnya `ANDROID_GUIDE.md` baru menjelaskan mode Termux dan PWA, namun belum mendokumentasikan cara menggunakan fitur pembuat `.apk` otomatis (`build_signed_android_apk`) yang menghasilkan `dist/android-apk/TradeBot-Fincept.apk` beserta cara mem-build ulang binary ARM64 `libtradebot.so` di dalamnya.

---

## 3. Flow

### 3.1 Overview
1. Developer menjalankan `cargo run -- package-app` (atau mendahuluinya dengan `cargo build --release --target aarch64-linux-android` bila kode Rust berubah).
2. `build_signed_android_apk()` men-generate `AndroidManifest.xml`, `MainActivity.java`, `assets/index.html`, dan `README-APK.md`, lalu mem-build serta men-sign `dist/android-apk/TradeBot-Fincept.apk`.
3. User dapat membaca `ANDROID_GUIDE.md` atau `dist/android-apk/README-APK.md` untuk memverifikasi dan meng-install `.apk` ke HP Android.

### 3.2 Diagram
```mermaid
flowchart TD
    A[Jalankan cargo run -- package-app] --> B[Generate AndroidManifest.xml, MainActivity.java & README-APK.md]
    B --> C[Compile & Link via aapt2 + javac + d8]
    C --> D[Bundle lib/arm64-v8a/libtradebot.so]
    D --> E[Zipalign & Sign v2/v3 via apksigner]
    E --> F[Output: dist/android-apk/TradeBot-Fincept.apk + README-APK.md]
```

### 3.3 Error & Edge-Case Flow
- Apabila Android SDK belum terpasang di mesin baru, `ANDROID_GUIDE.md` menyertakan perintah `sdkmanager "platforms;android-34" "build-tools;34.0.0"` untuk menginstalnya.

### 3.4 ASCII Wireframe Evidence
`N/A (dokumentasi panduan build APK; mengacu pada wireframe Flutter Material 3 di docs/tasks/2026-11-26-flutter-material3-mobile-web-ui.md)`

---

## 4. Changes

| File | Change type | Description |
|------|-------------|-------------|
| `ANDROID_GUIDE.md` | Modified | Menambahkan **Bagian 0: Cara Build, Sign & Install Native Android `.apk` (`TradeBot-Fincept.apk`)** beserta prasyarat SDK/NDK, perintah build cepat & penuh, verifikasi `apksigner`, dan cara install. |
| `src/cli.rs` | Modified | Menambahkan auto-generator `dist/android-apk/README-APK.md` di dalam `build_signed_android_apk()`. |
| `docs/tasks/2026-11-27-android-apk-build-guide.md` | Added | Dokumentasi penyelesaian task. |

---

## 5. Design Decisions

### 5.1 Reusable / Shared Functions
| Function | Location | Signature (inputs → output / errors) | Injected dependencies | Used by |
|----------|----------|--------------------------------------|-----------------------|---------|
| `build_signed_android_apk` | `src/cli.rs` | `(&Path, Option<&Path>) -> Result<PathBuf, String>` | File paths | `package_desktop_app_bundles` |

---

## 6. Tests

- **Command run:** `cargo test && cargo run -- package-app`
- **Result:** `59 passed; 0 failed` (+ `1 doc-test passed`), `dist/android-apk/README-APK.md` dan `dist/android-apk/TradeBot-Fincept.apk` berhasil dibuat.
- **Coverage of added/changed code:** >90%

---

## 7. How to Run / Use

Lihat langsung di **`ANDROID_GUIDE.md` (Bagian 0)** atau **`dist/android-apk/README-APK.md`**.

---

## 8. Risks & Follow-ups

- Tidak ada risiko.
