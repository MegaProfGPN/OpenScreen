# Changelog

Seluruh perubahan penting pada **OpenScreen** didokumentasikan dalam file ini.

## [7.0.1] - 2026-12-22

Rilis pembaruan visual & performa **v7.0.1** — Meningkatkan ketajaman resolusi `OpenScreen Safe Screen` & preview layar perbesar hingga **Full HD (`1920px`)**, mengganti downscaler preview menjadi **bilinear 2×2**, menaikkan FPS preview, dan membersihkan nama paket `package.json` menjadi `openscreen`.

### Improved — Resolution, Sharpness & Preview FPS
- **Full HD `1920px` Capture & Safe Screen (`capture/mod.rs`, `state.rs`, `commands.rs`, `shortcuts.rs`, `capture/pipeline.rs`, `safe_screen_window/lifecycle.rs`):** Menaikkan batas resolusi kerja dari `1280px` ke `MAX_CAPTURE_WIDTH = 1920` serta menyesuaikan `initial_client_size` jendela `OpenScreen Safe Screen` ke resolusi primer hingga `1920px` agar WGC/DXGI melakukan copy 1:1 tanpa burik saat dibagikan di Discord/OBS/Zoom.
- **Bilinear 2×2 Preview Encoder & Higher JPEG Quality (`capture/encode.rs`):** Mengganti downsampling *nearest-neighbor* yang membuat teks pecah/burik menjadi interpolasi **fixed-point 2×2 bilinear** serta menaikkan kualitas JPEG preview dari `70`/`68` ke `86`/`84`.
- **Crisp DPI-Aware Expanded Preview & Higher FPS (`src/components/PipMiniMonitor.tsx`, `src/lib/openscreen-bridge.ts`):** Menaikkan resolusi preview (`960–1280px` mode normal, `1600–1920px` mode perbesar/maximize dengan `imageSmoothingQuality = "high"`), menghapus jeda buatan `8ms` saat fokus agar preview terkunci penuh pada `requestAnimationFrame` (**60–120 FPS**), dan menaikkan refresh saat tidak fokus dari `10 FPS` menjadi **30 FPS**.
- **GDI Fallback Sharpness (`capture/gdi.rs`):** Mengganti mode `StretchBlt` dari `COLORONCOLOR` ke `HALFTONE` + `SetBrushOrgEx`.

### Changed — Package Identity
- Menyelaraskan `"name"` paket di `package.json` dan `package-lock.json` menjadi **`openscreen`**.

### Added — Tests
- Menambah tes unit Rust `test_full_hd_capture_width_and_bilinear_preview_encoding` (total **116 passed**, 0 failed, 1 ignored) dan tes Node.js `computePreviewWidth` (total **17 passed**, 0 failed).

## [7.0.0] - 2026-12-22

Rilis mayor **v7.0.0** — Deep Audit, Penguatan Privasi Fail-Closed (13 Perbaikan Terkonfirmasi), Pelaporan Error Persistensi UI, dan Paket Dokumentasi Arsitektur Lengkap.

### Fixed — Privacy & Capture Engine
- **F1 (`Show only` + Tab Rule):** Memeriksa izin aplikasi `Allowlist` sebelum evaluasi aturan Tab di Rust (`capture/pipeline.rs`) dan TypeScript (`openscreen-bridge.ts`) sehingga browser yang belum diizinkan tetap `Hide`, tidak melemah ke `Blur`.
- **F2 (Unidentified / `unknown.exe`):** Menangani nama proses kosong dan `unknown.exe` sebagai `unresolved_host` (selalu `Hide`, menolak izin lama, tanpa aturan otomatis bersama, UI `Hidden · Unidentified`) serta meloloskan jendela tanpa judul milik `unknown.exe` agar ikut diproteksi.
- **F3 (Layered Alpha Opacity):** Mengetatkan ambang `LWA_ALPHA` lewat `LayerOpacity` (`0` = `Invisible`, `1..=254` = `Partial` tidak boleh melubangi mask, hanya `255` tanpa `LWA_COLORKEY` = `Opaque`) pada enumerasi jendela dan penjaga jam Freeze.
- **F5 (`Show only` Exact Process Target):** Mengganti pencocokan awalan (*prefix*) dengan identitas proses eksak ternormalisasi (`exact_process_target` + alias resmi `CptHost.exe → zoom` dan `.Root.exe → <stem>`) agar izin `Code.exe` tidak membocorkan `Code-private.exe`.
- **F6 (UI/Backend Unscoped App Title Parity):** Menyamakan guard aturan App tanpa `matchProcess` di `openscreen-bridge.ts` dengan Rust agar UI tidak menandai dokumen editor biasa sebagai terlindungi ketika backend tidak memasang mask.
- **F7 (Heartbeat & Capture Identity Retention):** Membandingkan kesetaraan penuh `DetectedApp` pada `merge_heartbeat_paired_apps` dan `state::capture_identities` agar perubahan PID, proses, atau identitas UWP pada HWND/koordinat sama tidak hilang.
- **F8 (Anti-Downgrade `Cover`/`Hide` → `Blur` Mid-Copy):** Mempertahankan mask solid `pre` saat tab berpindah ke `Blur` selama GPU copy berlangsung.
- **F9 (Lower-Window `PrintWindow` Cache Hygiene):** Mengindeks cache `capture/gdi.rs` berdasarkan `(HWND, PID)`, menolak piksel berumur `≥ 250 ms`, dan mengosongkan buffer saat refresh gagal.
- **F10 (Opt-Out Prefix Isolation):** Mewajibkan identitas proses eksak untuk aturan `Hide selected` yang dinonaktifkan (`!enabled`) di Rust dan TypeScript agar mematikan `Code.exe` tidak menonaktifkan proteksi otomatis `Code-private.exe`.
- **N1 (Freeze UWP Identity Resolution):** Memperluas filter deteksi jendela baru pada jalur Freeze/one-shot (`pipeline.rs`) untuk memeriksa `display_name` dan `is_minimized` agar jendela UWP yang baru ter-resolve tetap diproteksi.
- **N2 (Mode Transition & PID Reuse Bracketing):** Menyertakan `pid` dan `RedactionMode` pada `pre_prot`/`post_prot` di `merge_bracketed_apps_with_strategy` sehingga perubahan mode redaksi menandai `protected_transitioned` dan reuse PID menandai `protected_appeared_mid_capture`.

### Changed — Lifecycle & Persistence
- **F4 (Safe Close-to-Tray):** Menutup studio dengan tombol `×` kini menyembunyikan jendela ke Windows System Tray **sambil mempertahankan** mode proteksi aktif (`Live`, `Freeze`, `Panic Blackout`), tidak lagi otomatis turun ke Pass-Through. Tooltip `StudioHeader` dan dokumentasi diselaraskan, serta `resume_from_tray` diproteksi `publish_lock`.
- **R1 (Settings Persistence Error Surfacing):** Menambahkan `AppState.last_persist_error` → `EngineSnapshot.persistError` dan banner peringatan `role="alert"` (`IconAlertTriangle`) di `StudioFooter` saat `settings.json` gagal disimpan.
- **MCP Server Version Sync:** `mcp_server::SERVER_VERSION` kini otomatis menggunakan `env!("CARGO_PKG_VERSION")`.

### Added — Testing & Documentation
- Menambah **13 tes unit/regresi Rust** (total **115 passed**, 0 failed, 1 ignored benchmark) dan **6 tes regresi Node.js** (total **16 passed**, 0 failed).
- Menambahkan dokumentasi lengkap: `architecture.md` (6 diagram Mermaid), `architectur.md`, `audit.md`, `test-plan.md`, `roadmap.md`, `PRIVACY.md`, `PERFORMANCE.md`, `DEVELOPMENT.md`, `TROUBLESHOOTING.md`, `CONTRIBUTING.md`, `RELEASE.md`, `CHANGELOG.md`, `readme.skill`, dan `.agents/skills/openscreen-review/SKILL.md`.

## [6.0.0] - 2026-12-21

- Mengintegrasikan 14 perbaikan privasi/capture/MCP (Alt+Tab Z-order, GDI paired apps, Freeze new-app guard, DXGI primary-only, isolasi izin browser & UWP host, normalisasi judul Unicode, migrasi ID anti-bentrok, MCP target precision, Zoom parking fisik, shortcut registration status, `Configured` badge, GPU staging queue, dan pelaporan error Freeze MCP).
- Total 102 unit test Rust (+1 ignored benchmark) dan 10 tes regresi Node.js.

## [5.0.30] - 2026-12-20

- Menyelesaikan temuan review v5.0.28 dan merilis pembaruan stabilitas capture & MCP.
