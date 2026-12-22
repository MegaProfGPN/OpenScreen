# Roadmap OpenScreen

Rencana pengembangan teknis berdasarkan hasil audit mendalam **v7.0.0** ([audit.md](audit.md)) dan rencana verifikasi ([test-plan.md](test-plan.md)).

## Selesai di v7.0.0 — Penguatan Privasi, Persistensi & Audit

| Pekerjaan | Status | Bukti |
|---|---|---|
| Izin `Show only`, identitas proses (`unknown.exe`, exact match, opt-out non-prefix) & kesetaraan UI (`F1`, `F2`, `F5`, `F6`, `F10`) | Selesai | Lulus tes regresi Rust & Node (`115` Rust + `16` Node) |
| Transparansi alpha ketat (`1..=254` parsial), heartbeat full identity, anti-downgrade `Cover → Blur`, transisi mode/PID & Freeze UWP resolution (`F3`, `F7`, `F8`, `N1`, `N2`) | Selesai | Lulus tes piksel sintetis dan state transition |
| Cache jendela bawah `(HWND, PID)`, TTL `< 250 ms`, pembersihan saat refresh gagal (`F9`) | Selesai | Lulus `expired_lower_window_pixels_are_not_replayed_while_refreshing` |
| Perilaku tombol `×` mempertahankan mode proteksi aktif di System Tray (`F4`) | Selesai | Diterapkan sesuai keputusan produk + tooltip & docs diselaraskan |
| Pelaporan gagal simpan `settings.json` ke UI (`R1`) | Selesai | `AppState.last_persist_error` → `EngineSnapshot.persistError` → banner `StudioFooter` |
| Dokumentasi arsitektur Mermaid, audit lengkap, test plan, privacy/ops guides & skill review | Selesai | Seluruh dokumen inti & `.agents/skills/openscreen-review/` tersedia |

## P0 · Validasi Perangkat Fisik (Pasca-v7.0.0)

1. **Verifikasi manual `M1`–`M10` ([test-plan.md](test-plan.md))** pada monitor fisik dengan OBS/Discord/Zoom menggunakan aplikasi dummy tanpa data pribadi.
2. **Pengukuran kinerja nyata**: Catat median & p95 latensi, CPU/GPU usage, dan frame drop pada ketiga backend (WGC, DXGI, GDI) di berbagai resolusi dan refresh rate.
3. **Validasi installer bersih**: Uji pasang, jalankan, dan uninstall `OpenScreen_7.0.0_x64-setup.exe` dan `OpenScreen_7.0.0_x64_en-US.msi` pada profil Windows bersih.

## P1 · CI/CD, Kualitas Frontend & Ketahanan

1. **GitHub Actions CI (Windows runner)**: Otomatisasi `npm ci`, `node --test`, `npm run lint`, `npm run build`, `cargo fmt --check`, `cargo test --locked`, dan `cargo clippy --locked --all-targets -- -D warnings` pada setiap PR.
2. **Code-splitting Frontend & Fast Refresh**: Kurangi ukuran bundle JS awal (< 500 kB) dan pisahkan konstanta/helper dari `field.tsx` serta `ui-config.tsx` untuk menghilangkan 11 warning Fast Refresh `oxlint`.
3. **Cakupan Edge Case Tambahan**: Evaluasi interaksi dua aturan tab yang tumpang tindih, aplikasi dengan nama executable identik di path berbeda (pertimbangkan hash/full path executable bila izin Windows memungkinkan), dan pengujian sleep/resume serta perubahan DPI otomatis.

## P2 · Ekspansi Kemampuan

1. **Dukungan Multi-Monitor Penuh**: Rancang dukungan koordinat negatif, DPI campuran per-monitor, rotasi independen, dan pergantian monitor primer dengan tes geometri komprehensif sebelum diiklankan.
2. **Code Signing & Checksum Rilis**: Tambahkan penandatanganan Authenticode untuk installer NSIS/MSI serta file `SHA256SUMS.txt` di setiap GitHub Release.
3. **Updater Opsional Offline-Respecting**: Evaluasi mekanisme cek pembaruan opsional (opt-in, dapat dimatikan total) tanpa akun dan tanpa telemetri.
