---
name: openscreen-review
description: Review perubahan OpenScreen Rust/Tauri dan React, uji regresi privasi Safe Screen, serta beri rating kualitas repo berbasis bukti. Gunakan saat audit, perbaikan logika capture, atau persiapan rilis OpenScreen.
---

# Review OpenScreen

Kerjakan dari root repo. Jika tersedia, baca `architecture.md`, `audit.md`, `test-plan.md`, dan `roadmap.md`. Gunakan bahasa pengguna. Catat SHA, versi manifest, status Git, dan cakupan diff. Pertahankan perubahan lokal pengguna. Bedakan mode audit saja dari permintaan implementasi. Untuk implementasi, buat tes yang gagal (RED) terlebih dahulu sebelum mengubah logika produksi. Jangan menerbitkan rilis atau mengirim data layar selama review kecuali diminta secara eksplisit oleh pengguna.

## Telusuri satu kasus dari input sampai output

1. Identifikasi jendela di `src-tauri/src/win32_apps/enumerate.rs` dan aturan di `src-tauri/src/models.rs`. Telusuri identitas proses yang belum diketahui (`unknown.exe` / kosong), jendela tanpa judul, UWP (`ApplicationFrameHost.exe`), ukuran, alpha transparency (`layered_alpha`), dan status minimized.
2. Ikuti `src-tauri/src/capture/pipeline.rs` dari pasangan snapshot sebelum dan sesudah capture (`pre`/`post`) sampai mask, urutan Z, cache latar (`CleanBackground`), dan cache jendela bawah (`capture/gdi.rs`). Untuk uji piksel, gunakan fixture sintetis di `src-tauri/src/capture/review_tests.rs`. Pada frame stabil wajibkan hasil `Some` dan periksa piksel. Hanya terima `None` jika skenario mengizinkan drop.
3. Cocokkan hasil Rust dengan `src/lib/openscreen-bridge.ts` dan badge di `src/components/AppRulesList.tsx`. Uji matriks berikut dengan data buatan:

| Kondisi saat Live | Hasil yang diuji |
|---|---|
| Show only, Chrome belum diizinkan, tab Blur cocok | `Hide` |
| Show only, Chrome diizinkan, tab Blur cocok | `Blur` |
| Hide selected, tab Blur cocok | `Blur` |
| Identitas `unknown.exe` / kosong, termasuk izin lama | `Hide`, tanpa aturan otomatis bersama |
| Overlay alpha `254` di atas jendela Cover | Cover tetap menutupi area sensitif |
| Minimized atau luas nol | Tidak memproduksi mask |
| `Code.exe` diizinkan dan `Code-private.exe` muncul | Show only menyembunyikan executable kedua |
| `Code.exe` dinonaktifkan di Hide selected | `Code-private.exe` tetap diregistrasi dan disembunyikan |
| Aturan App hanya berisi judul, dokumen editor cocok | UI dan Rust tidak memberi status terlindungi hanya dari judul |
| HWND sama, PID berbeda saat heartbeat | Identitas baru sampai ke auto-register, post lama tetap utuh |
| Tab Cover solid berganti ke Blur saat copy | Piksel yang memerlukan Cover tetap tertutup |
| Transisi Blur → Hide atau reuse PID di HWND sama | `protected_transitioned` / `protected_appeared_mid_capture` aktif |
| UWP `ApplicationFrameHost` ter-resolve saat Freeze | Identitas baru tetap diregistrasi lokal dan tertutup |
| Cache piksel jendela bawah kedaluwarsa (`>= 250ms`) atau refresh gagal | Tidak menyalin piksel lama |
| Gagal simpan `settings.json` | `persistError` tercatat di `EngineSnapshot` & muncul di UI |

4. Untuk tray (`×` mempertahankan mode aktif), freeze, dan blackout, periksa `lib.rs`, `state.rs`, `tray.rs`, `shortcuts.rs`, dan jalur fokus MCP (`mcp_bridge.rs`). Tinjau urutan lock (`freeze_transition_lock` → `publish_lock`) dan validasi `scene_gen` sebelum publikasi.
5. Bila perlu mengubah UI, gunakan Tabler Icons yang sudah tersedia di `src/components/TablerIcon.tsx`. Jangan menambah layanan cloud atau telemetri ke jalur capture lokal.

## Verifikasi

Gunakan Node 20+, toolchain Rust Windows MSVC, dan dependensi Tauri. Di Windows gunakan `npm.cmd`. Jalankan perintah berikut dari root dan catat exit code:

```powershell
node --test tests/openscreen-review.test.mjs
npm.cmd run lint
npm.cmd run build
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
git diff --check
```

Gunakan data sintetis untuk pengujian. Nyatakan keterbatasan secara jujur jika belum ada verifikasi visual langsung pada WGC, DXGI, OBS, atau monitor fisik.

## Laporan

Urutkan risiko berdasarkan dampak pada penonton. Untuk tiap kasus berikan lokasi file dan baris, prasyarat, aktual vs harapan, bukti, dampak, perubahan, dan sisa risiko. Pisahkan temuan menjadi *Confirmed bug*, *Potential issue*, *Design decision*, *Performance opportunity*, dan *Technical debt*. Hitung skor tertimbang: Architecture 25%, Privacy Logic 30%, Testing 20%, Maintainability 15%, Release Readiness 10%.
