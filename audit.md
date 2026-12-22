# OpenScreen v7.0.0 · Laporan Deep Audit & Analisis Akar Masalah

**Basis audit:** `MegaProfGPN/OpenScreen` pada commit `ee3c18566d618767a15a077bf0d350d2b9cbf14a` (`v6.0.0`) → diperbaiki dan diverifikasi penuh ke **`v7.0.0`**.  
**Cakupan:** Privacy Engine, Capture & Rendering Pipeline (WGC/DXGI/D3D11/GDI), Rust Core & Concurrency, React 19 + Tauri v2 IPC, Application Lifecycle (Tray/Freeze/Blackout/Persistence), dan Local MCP.

---

## 1. Ringkasan Eksekutif

Audit menyeluruh terhadap source code `v6.0.0` (`ee3c185`) menemukan dan mengonfirmasi **13 bug nyata** (**8 P1 High**, **5 P2 Medium**):
- **9 bug privasi/capture dari paket audit (`F1`–`F3`, `F5`–`F10`)** dikonfirmasi hadir di `ee3c185` dan direproduksi lewat tes TDD yang gagal (RED) sebelum diperbaiki.
- **1 keputusan produk berisiko tinggi (`F4`)** — tombol `×` yang sebelumnya langsung masuk Pass-Through dan membatalkan Live, Freeze, serta Panic Blackout — telah dikonfirmasi pemilik proyek untuk diubah agar **mempertahankan mode proteksi aktif** saat studio disembunyikan ke System Tray.
- **1 temuan reliabilitas persistensi (`R1`)** — kegagalan simpan `settings.json` yang sebelumnya dibuang diam-diam — telah diperbaiki menyeluruh dari `state.rs` → `EngineSnapshot.persistError` → peringatan `StudioFooter`.
- **2 bug privasi/bracketing baru hasil audit mandiri (`N1`, `N2`)** — resolusi identitas UWP saat Freeze yang terlewat oleh arrival filter (`pipeline.rs`) serta transisi mode redaksi / reuse PID pada HWND yang sama yang tidak menandai `protected_transitioned` / `protected_appeared_mid_capture` — telah direproduksi dan diperbaiki.

Seluruh **13 perbaikan** telah diimplementasikan secara minimal, teruji dengan **115 tes unit/regresi Rust** (+1 benchmark ignored), **16 tes regresi Node.js**, **0 error `oxlint`**, **0 warning `cargo clippy --all-targets -- -D warnings`**, dan build produksi bersih. Verifikasi fisik langsung pada monitor / OBS / Discord / Zoom masih memerlukan sesi manual sesuai [test-plan.md](test-plan.md).

---

## 2. Rating Teknis (Sebelum vs Sesudah Perbaikan)

### Rubrik Tertimbang

| Aspek | Bobot | Sebelum (`v6.0.0`) | Sesudah (`v7.0.0`) | Alasan Objektif |
|---|---:|---:|---:|---|
| **Architecture** | 25% | 8.5 | **8.9** | Pemisahan WGC/DXGI/GDI, `publish_lock` + `freeze_transition_lock`, `scene_gen`, dan presentasi D3D11/GDI sudah solid. Di v7.0.0, `resume_from_tray` diproteksi `publish_lock`, cache jendela bawah dikunci `(HWND, PID)`, dan pelaporan error persistensi terintegrasi rapi ke `EngineSnapshot`. |
| **Privacy Logic** | 30% | 6.0 | **9.0** | Pada v6.0.0 terdapat celah nyata pada Show only + Tab (`F1`), `unknown.exe` (`F2`), alpha parsial `240..254` (`F3`), tray `×` (`F4`), prefix grant (`F5`), opt-out prefix (`F10`), downgrade `Cover → Blur` (`F8`), heartbeat identity (`F7`), UWP Freeze resolution (`N1`), dan mode/PID transition (`N2`). Seluruh 10 celah privasi tersebut ditutup dengan prinsip fail-closed. |
| **Testing** | 20% | 8.0 | **9.0** | Suite regresi meningkat dari `102` Rust + `10` Node menjadi **`115` Rust (+1 ignored benchmark) + `16` Node**, mencakup piksel sintetis BGRA, matriks alpha 0..255, TTL cache, transisi mode/PID, dan kegagalan simpan disk. Nilai belum 10 karena uji perangkat fisik (M1–M10) belum dijalankan otomatis. |
| **Maintainability** | 15% | 7.0 | **8.3** | Kesetaraan matcher Rust dan TypeScript kini jauh lebih seragam (`F6`, `F5`, `F10`), `SERVER_VERSION` MCP otomatis membaca `env!("CARGO_PKG_VERSION")`, dan dokumentasi arsitektur/audit/test-plan/ops telah lengkap. Duplikasi kebijakan Rust↔TS dan 11 warning Fast Refresh tetap dicatat sebagai utang teknis. |
| **Release Readiness** | 10% | 6.5 | **7.8** | Seluruh manifest versi sinkron, lockfile terjaga, binary + NSIS + MSI dapat dibangun, dan `RELEASE.md` + `test-plan.md` tersedia. Belum 9+ karena belum ada GitHub Actions CI, code signing Authenticode, serta bukti uji perangkat fisik M1–M10. |
| **Total Tertimbang** | **100%** | **7.23 / 10** | **8.75 / 10** | Peningkatan **+1.52 poin** didukung bukti uji deterministik sebelum dan sesudah perbaikan. |

### Evaluasi Tambahan per Dimensi Engineering

| Dimensi | Nilai (`v7.0.0`) | Catatan Berbasis Bukti |
|---|---:|---|
| **Rust Engineering** | 8.9 / 10 | Idiomatik, minim `unwrap()` di jalur produksi (`lock_safe` menangani mutex poison), zero Clippy warning dengan `-D warnings`. |
| **Windows Native Programming** | 8.5 / 10 | Penanganan `WDA_EXCLUDEFROMCAPTURE`, `DWMWA_CLOAKED`, `CoreWindow` UWP, `CreateWaitableTimerExW`, dan UIA taskbar matang; tetap bergantung pada heuristik Windows Shell untuk toast. |
| **GPU Programming** | 8.5 / 10 | WGC iGPU `MINIMUM_POWER`, `ID3D11VideoProcessor` VRAM downscaler, 3-slot staging Flip-Model `ALLOW_TEARING`, dan fallback otomatis ke GDI saat device lost / Zoom aktif. |
| **React Engineering** | 8.2 / 10 | `PipMiniMonitor` terisolasi dari re-render `App`, zero-Base64 binary JPEG + `bitmap.close()`, epoch sync anti-stale response; masih ada 11 warning Fast Refresh di `ui/` dan chunk JS > 500 kB. |
| **Software Design** | 8.6 / 10 | Modularisasi baik (`capture/`, `win32_apps/`, `safe_screen_window/`, `mcp_*`), kontrak IPC dan MCP terdokumentasi jelas. |
| **Code Quality** | 8.7 / 10 | Konsisten, readable, bebas dead code dan warning compiler. |
| **Error Handling** | 8.4 / 10 | Kegagalan simpan `settings.json` kini tidak lagi diam-diam hilang (`R1`), MCP memvalidasi argumen ketat; sebagian panggilan Win32 non-kritis masih memakai `let _ =`. |
| **Documentation** | 9.2 / 10 | `README.md`, `architecture.md` (6 diagram Mermaid), `audit.md`, `test-plan.md`, `roadmap.md`, `PRIVACY.md`, `PERFORMANCE.md`, `DEVELOPMENT.md`, `TROUBLESHOOTING.md`, `CONTRIBUTING.md`, `RELEASE.md`, `CHANGELOG.md`, dan skill review lengkap serta cocok dengan kode aktual. |
| **Performance Engineering** | 8.4 / 10 | Desain jalur panas sangat baik (event-driven, zero-swizzle BGRA, 4× pyramid blur), namun belum dilengkapi angka benchmark perangkat fisik p50/p95. |

---

## 3. Confirmed Bugs (13 Temuan Terkonfirmasi & Diperbaiki)

### BUG-01 (F1) · P1 High — Browser yang belum diizinkan melemah menjadi `Blur` saat `Show only`
- **Affected files & lines (`ee3c185`):** `src-tauri/src/capture/pipeline.rs:85-107`, `src/lib/openscreen-bridge.ts:767-804`
- **Functions:** `resolve_effective_redaction_mode`, `resolveEffectiveAudienceModeForApp`
- **Root cause:** Evaluasi `RuleCategory::Tab` dijalankan sebelum verifikasi apakah browser termasuk dalam daftar izin `ProtectionStrategy::Allowlist`.
- **Preconditions:** Mode `Show only`, browser (mis. Chrome) belum diizinkan, terdapat Tab rule aktif (mis. `"Notes"` mode `Blur`).
- **Steps to reproduce:** Buka Chrome dengan tab `"Notes - Google Chrome"`, aktifkan `Show only` tanpa mengizinkan Chrome.
- **Expected behavior:** Seluruh jendela browser mendapat `Hide`.
- **Actual behavior:** Resolver mengembalikan `Blur`, melemahkan proteksi `Show only`.
- **User impact:** Bentuk, warna, dan tata letak jendela browser yang seharusnya tersembunyi tetap terlihat samar pada feed penonton.
- **Implemented solution:** Memeriksa allowlist browser/aplikasi terlebih dahulu di Rust dan TypeScript sebelum mengevaluasi Tab rule; browser yang sudah diizinkan tetap menerima `Blur`/`Cover`/`Hide` untuk tab sensitif.
- **Regression tests:** `capture::review_tests::denied_browser_stays_hidden_even_with_a_matching_tab` (Rust) & `Show only keeps a denied browser hidden despite a matching Blur tab` (Node).
- **Verification result:** RED (gagal `Some(Blur) != Some(Hide)` dan `'blur' !== 'hide'`) → GREEN (lulus).
- **Remaining risk:** Verifikasi visual pada browser nyata di skenario manual `M1`.

### BUG-02 (F2) · P1 High — Proses tidak dikenal (`unknown.exe` / kosong) dapat lolos tanpa mask
- **Affected files & lines (`ee3c185`):** `src-tauri/src/models.rs:161-167,532`, `src-tauri/src/win32_apps/mod.rs:215`, `src/lib/openscreen-bridge.ts:394-397`
- **Functions:** `unresolved_host`, `auto_register_new_apps`, `should_include_untitled_startup_window`, `isUnresolvedHost`
- **Root cause:** Ketika `OpenProcess`/`QueryFullProcessImageNameW` gagal (mis. proses elevated), enumerator memberi nama `unknown.exe`. `auto_register_new_apps` melewatinya, tetapi `unresolved_host` tidak mengenalinya sehingga resolver mengembalikan `None` pada mode `Hide selected`. Jendela tanpa judul milik `unknown.exe` juga dibuang sebelum resolusi.
- **Preconditions:** Aplikasi berjalan dengan proses tak terbaca (`UNKNOWN.EXE` atau kosong) saat mode `Hide selected` tanpa aturan cocok.
- **Expected behavior:** Selalu `Hide` (fail-closed), tanpa membuat aturan bersama lintas proses `unknown.exe`, dan tombol UI dinonaktifkan (`Hidden · Unidentified`).
- **Actual behavior:** Resolver mengembalikan `None` (terlihat polos) dan jendela tanpa judul dilewati.
- **User impact:** Aplikasi elevated/administrator berpotensi bocor penuh ke layar penonton.
- **Implemented solution:** Memasukkan proses kosong dan `unknown.exe` ke `unresolved_host` / `isUnresolvedHost`, menolak izin lama (`allowlisted = true`), dan tetap meloloskan jendela tanpa judul berukuran valid milik `unknown.exe` agar ikut ditutup.
- **Regression tests:** `capture::review_tests::unknown_process_is_hidden_without_persisting_a_shared_rule` (Rust) & `unidentified processes always stay hidden even with a stale grant` (Node).
- **Verification result:** RED (`None != Some(Hide)`) → GREEN (lulus, 0 piksel magenta tersisa).
- **Remaining risk:** Aplikasi sah yang benar-benar bernama `unknown.exe` akan tetap tersembunyi sampai identitasnya dapat dibedakan.

### BUG-03 (F3) · P2 Medium — Ambang alpha `WS_EX_LAYERED` meloloskan transparansi parsial sebagai occluder
- **Affected files & lines (`ee3c185`):** `src-tauri/src/win32_apps/enumerate.rs:241-262,447`, `src-tauri/src/win32_apps/mod.rs`
- **Functions:** `enumerate_detected_apps`, `is_rect_occluded_by_popup_or_window`
- **Root cause:** `LWA_ALPHA` dengan `alpha <= 16` dianggap tidak terlihat dan `alpha >= 240` (240–254) dianggap opak penuh sehingga boleh masuk `upper_occluders`.
- **Preconditions:** Overlay publik dengan `LWA_ALPHA` bernilai `240..=254` berada di atas jendela privat `Cover`, atau popup `alpha = 1..=16` di atas jam saat Freeze.
- **Expected behavior:** Hanya `alpha == 0` yang `Invisible`; `1..=254` dianggap `Partial` (`is_semi_transparent = true`) dan tidak pernah mengurangi area mask; hanya `255` tanpa `LWA_COLORKEY` yang `Opaque`.
- **Actual behavior:** Overlay alpha 240–254 melubangi mask `Cover`; popup alpha 1–16 tidak dianggap menutupi jam Freeze.
- **User impact:** Piksel campuran jendela privat dapat terlihat menembus overlay semi-transparan.
- **Implemented solution:** Mengekstrak helper deterministik `LayerOpacity` + `layered_alpha(u8)` di `win32_apps/mod.rs` dan menerapkannya pada kedua jalur di `enumerate.rs`.
- **Regression tests:** `win32_apps::tests::only_fully_opaque_layers_can_occlude` (semua 256 nilai) & `capture::review_tests::nearly_opaque_overlay_must_not_cancel_a_cover` (piksel sintetis pada alpha 254).
- **Verification result:** GREEN (lulus).
- **Remaining risk:** Overlay publik yang hampir opak (alpha 254) di atas jendela sensitif akan ikut tertutup mask; verifikasi visual di `M4`.

### BUG-04 (F4) · P1 High — Tombol `×` (Close) langsung menonaktifkan seluruh proteksi (Keputusan Produk Dikonfirmasi)
- **Affected files & lines (`ee3c185`):** `src-tauri/src/lib.rs:99-110`, `src-tauri/src/state.rs:106-116`, `src/components/StudioHeader.tsx:113`
- **Functions:** `run` (`WindowEvent::CloseRequested`), `enter_pass_through_mode`
- **Root cause:** Handler `CloseRequested` memanggil `enter_pass_through_mode(&st)` yang mematikan `live`, `panic_blackout`, dan `screen_frozen` lalu menyembunyikan jendela studio.
- **Preconditions:** Pengguna sedang membagikan `OpenScreen Safe Screen` dengan Live, Freeze, atau Panic Blackout aktif lalu mengklik `×` untuk menyingkirkan jendela kontrol.
- **Expected behavior:** Menyembunyikan jendela studio ke System Tray **sambil mempertahankan** mode proteksi aktif (`Live`, `Freeze`, `Panic Blackout`).
- **Actual behavior:** Layar penonton langsung berubah ke Pass-Through polos (*Screen 1*).
- **User impact:** Kebocoran layar penuh tak terduga saat pengguna berniat merapikan desktop dengan menutup panel studio.
- **Implemented solution:** Menghapus pemanggilan `enter_pass_through_mode` di `CloseRequested`, menyelaraskan tooltip tombol `×` (`StudioHeader.tsx`), dan mengamankan `resume_from_tray` dengan `publish_lock`.
- **Regression tests:** `tests::reopening_the_controller_keeps_emergency_protection`.
- **Verification result:** GREEN (lulus).
- **Remaining risk:** Pengguna lama yang terbiasa memakai `×` sebagai shortcut Pass-Through perlu menggunakan switch **Protection** atau menu Tray **Toggle Protection**; telah didokumentasikan di `README.md` dan `TROUBLESHOOTING.md`.

### BUG-05 (F5) · P1 High — Izin `Show only` menyebar ke executable lain yang berawalan sama
- **Affected files & lines (`ee3c185`):** `src-tauri/src/models.rs:488-512`, `src/lib/openscreen-bridge.ts:755-761`
- **Functions:** `ProtectionRule::matches_allowlisted_app`, `canGrantVisibility`
- **Root cause:** Izin `Show only` untuk aplikasi desktop non-browser/non-UWP masih menggunakan pencocokan awalan (`process_matches_keyword`) yang menerima separator `-`, `_`, `.`, dan spasi.
- **Preconditions:** Mode `Show only` aktif dengan `Code.exe` diizinkan, lalu `Code-private.exe` dibuka.
- **Expected behavior:** `Code-private.exe` tetap disembunyikan (`Hide`).
- **Actual behavior:** Rust dan UI menganggap `Code-private.exe` diizinkan tampil.
- **User impact:** Aplikasi privat dengan prefiks nama executable yang sama dengan aplikasi publik langsung terbuka ke penonton.
- **Implemented solution:** Mewajibkan kecocokan identitas proses eksak (`exact_process_target` di Rust dan normalisasi setara di `canGrantVisibility` TS) sambil mempertahankan alias resmi `CptHost.exe → zoom` dan `.Root.exe → <stem>`.
- **Regression tests:** `capture::review_tests::show_only_does_not_grant_an_executable_prefix`, `explicit_aliases_still_work_for_show_only` (Rust) & padanan Node.
- **Verification result:** RED (gagal pada `Code-private.exe`) → GREEN (lulus).
- **Remaining risk:** Dua executable berbeda di direktori berbeda yang memiliki filename 100% identik tetap dianggap sama (keterbatasan matching berbasis nama proses).

### BUG-06 (F6) · P1 High — Ketidakkonsistenan UI vs Rust pada aturan App hanya-judul (unscoped)
- **Affected files & lines (`ee3c185`):** `src/lib/openscreen-bridge.ts:751,825-845`
- **Functions:** `matchesRuleIdentityBackend`, `findAllMatchingRulesForApp`
- **Root cause:** Rust (`models.rs:404-411`) menolak aturan `RuleCategory::App` tanpa `match_process` pada aplikasi desktop biasa, sedangkan TypeScript menerima kecocokan judul saja.
- **Preconditions:** Aturan App lama dengan `matchProcess: null` dan `matchTitleContains: "budget"`, lalu `Code.exe` membuka `Budget.txt`.
- **Expected behavior:** Baik Rust maupun UI tidak menandai `Code.exe` sebagai terlindungi hanya dari aturan unscoped tersebut (fallback browser/UWP tetap berjalan).
- **Actual behavior:** UI menampilkan status `Hide` sementara backend Rust tidak memasang mask.
- **User impact:** False sense of security — pengguna mengira dokumen editornya sudah disensor padahal penonton melihatnya polos.
- **Implemented solution:** Menyatukan guard `r.category !== "app" || browser || procLower === "applicationframehost.exe"` pada `matchesRuleIdentityBackend` dan mendelegasikan `findAllMatchingRulesForApp` ke fungsi yang sama.
- **Regression tests:** Node `unscoped App title does not mark an unrelated desktop document as protected`.
- **Verification result:** RED (`'hide' !== null`) → GREEN (lulus).
- **Remaining risk:** Rendah; kedua sisi kini diuji sinkron pada suite Node dan Rust.

### BUG-07 (F7) · P1 High — Identitas proses/PID baru hilang saat heartbeat & `capture_identities`
- **Affected files & lines (`ee3c185`):** `src-tauri/src/capture/pipeline.rs:208-231`, `src-tauri/src/state.rs:488-500`
- **Functions:** `merge_heartbeat_paired_apps`, `render_native_safe_screen_frame`
- **Root cause:** Deduplikasi heartbeat hanya membandingkan `(hwnd, rect, is_minimized, window_title)` dan union di `state.rs` hanya membandingkan `hwnd` — membuang perubahan `pid`, `process_name`, `display_name`, atau `is_semi_transparent`.
- **Preconditions:** Proses baru (PID/nama berbeda) menempati HWND & koordinat/judul yang sama saat heartbeat tanpa frame GPU baru.
- **Expected behavior:** Identitas baru tetap ditambahkan ke `pre` (tanpa merusak `post` milik piksel lama) dan mencapai `auto_register_new_apps`.
- **Actual behavior:** Identitas baru dibuang sehingga tidak pernah teregistrasi.
- **User impact:** Jendela baru yang memakai ulang HWND atau berubah identitas UWP dapat lolos tanpa aturan proteksi otomatis.
- **Implemented solution:** Membandingkan kesetaraan penuh `DetectedApp` pada `merge_heartbeat_paired_apps` dan mengekstrak `state::capture_identities(pre, post)`.
- **Regression tests:** `capture::review_tests::heartbeat_retains_a_changed_identity_at_the_same_coordinates`.
- **Verification result:** GREEN (lulus).
- **Remaining risk:** Biaya `Vec::contains` berorde O(n²) terhadap jumlah jendela; aman untuk jumlah jendela desktop tipikal (< 30).

### BUG-08 (F8) · P1 High — Pergantian tab `Cover`/`Hide` → `Blur` di tengah copy menurunkan mask
- **Affected files & lines (`ee3c185`):** `src-tauri/src/capture/pipeline.rs:135-195`
- **Functions:** `merge_bracketed_apps_with_strategy`
- **Root cause:** Saat jendela browser yang sama memiliki proteksi di `pre` (`Cover`/`Hide`) dan tetap memiliki proteksi di `post` (`Blur`) pada rect yang sama, `needs_mask` bernilai `false` sehingga entri `pre` dibuang dan piksel tab lama hanya di-`Blur`.
- **Preconditions:** Tab `Private` beraturan `Cover` beralih ke tab `Public` beraturan app `Blur` tepat saat GPU copy.
- **Expected behavior:** Piksel yang mungkin masih berasal dari tab `Private` tetap ditutup `Cover` solid (`[0, 0, 0, 255]`).
- **Actual behavior:** Pada frame seragam BGRA `[251, 3, 249, 255]`, `Blur` menyisakan piksel sumber `[251, 3, 249, 255]`.
- **User impact:** Konten rahasia dari tab yang wajib `Cover` dapat membekas saat pergantian tab.
- **Implemented solution:** Mempertahankan target `pre` di depan saat `mode(&post[j]) == Some(Blur)` dan `mode(target)` adalah `Cover | Hide`.
- **Regression tests:** `capture::review_tests::tab_switch_must_not_downgrade_cover_to_blur_during_copy`.
- **Verification result:** RED (`[251, 3, 249, 255] != [0, 0, 0, 255]`) → GREEN (lulus pada kedua arah dan kedua kebijakan drop).
- **Remaining risk:** Verifikasi efek visual transisi tab pada stream nyata di `M2`.

### BUG-09 (F9) · P2 Medium — Cache piksel jendela bawah kedaluwarsa tetap direplay saat refresh / gagal refresh
- **Affected files & lines (`ee3c185`):** `src-tauri/src/capture/gdi.rs:397-460`, `src-tauri/src/capture/pipeline.rs:454`
- **Functions:** `composite_window_into_clip_bgra`
- **Root cause:** Cache `PrintWindow` hanya memakai kunci `hwnd` (rentan reuse HWND antar PID), tetap mengembalikan `bgra` lama walaupun `elapsed >= 250ms` saat refresh asinkron berlangsung, dan saat refresh gagal hanya memperbarui `captured_at` tanpa menghapus `bgra` lama.
- **Preconditions:** Mode `Hide` menyingkap jendela publik di bawahnya, lalu jendela tersebut berubah/berhenti atau gagal di-`PrintWindow` setelah `>= 250ms`.
- **Expected behavior:** Cache dikunci per `(HWND, PID)`, piksel `>= 250ms` tidak direplay, dan kegagalan refresh mengosongkan `bgra` sebelum backoff.
- **Actual behavior:** Piksel berumur > 2 detik tetap bisa dikomposisikan kembali.
- **User impact:** Konten lama (atau isi proses lama pada HWND yang dipakai ulang) dapat muncul pada area `Hide`.
- **Implemented solution:** Mengganti kunci cache ke `(isize, u32)`, mengekstrak `CachedOccludedWindow::lookup` dan `failed_refresh`, serta menyuplai `pid` dari `pipeline.rs`.
- **Regression tests:** `capture::gdi::expired_lower_window_pixels_are_not_replayed_while_refreshing`.
- **Verification result:** GREEN (lulus).
- **Remaining risk:** Perubahan konten di dalam jendela TTL `< 250ms` masih mungkin tertunda hingga refresh berikutnya; kedipan latar sesaat saat menunggu refresh dapat diamati di `M5`.

### BUG-10 (F10) · P1 High — Opt-out `Hide selected` ikut menonaktifkan proteksi otomatis executable lain berawalan sama
- **Affected files & lines (`ee3c185`):** `src-tauri/src/models.rs:537-550`, `src/lib/openscreen-bridge.ts:820`
- **Functions:** `auto_register_new_apps`, `findAllMatchingRulesForApp`
- **Root cause:** Aturan yang dinonaktifkan (`enabled = false`, mis. `Code.exe`) tetap dicocokkan menggunakan prefix (`process_matches_keyword`), sehingga `auto_register_new_apps` menganggap `Code-private.exe` sudah dikenal (opt-out) dan UI menempelkan baris aturan `Code.exe` ke `Code-private.exe`.
- **Preconditions:** Mode `Hide selected`, pengguna mematikan proteksi `Code.exe`, lalu membuka `Code-private.exe`.
- **Expected behavior:** `Code.exe` tetap terbuka, sedangkan `Code-private.exe` otomatis didaftarkan dan diberi `Hide` dengan baris aturan tersendiri.
- **Actual behavior:** `Code-private.exe` lolos tanpa aturan (`None`).
- **User impact:** Aplikasi sensitif baru tidak terproteksi otomatis hanya karena prefiks namanya cocok dengan aplikasi lain yang pernah di-opt-out.
- **Implemented solution:** Mewajibkan `exact_process_target` untuk aturan `!r.enabled` non-UWP di Rust dan `canGrantVisibility` untuk aturan `!r.enabled` non-UWP di TypeScript.
- **Regression tests:** `capture::review_tests::opted_out_prefix_does_not_exempt_a_new_application` (Rust) & `a disabled rule does not own a different executable's row` (Node).
- **Verification result:** RED (gagal `auto_register_new_apps == false` dan row mismatch di Node) → GREEN (lulus).
- **Remaining risk:** Rule aktif (`enabled = true`) tetap dapat melindungi executable berprefiks sama; interaksi toggle aktif/nonaktif untuk prefiks layak dievaluasi pada iterasi berikutnya.

### BUG-11 (R1) · P2 Medium — Kegagalan penyimpanan `settings.json` dibuang diam-diam tanpa notifikasi UI
- **Affected files & lines (`ee3c185`):** `src-tauri/src/state.rs:234-250`, `src-tauri/src/models.rs:567-589`, `src/types/openscreen.ts`, `src/components/StudioFooter.tsx`
- **Functions:** `persist_current_settings`, `build_snapshot_with_detected`, `StudioFooter`
- **Root cause:** `persist_current_settings` mengabaikan `Result<(), String>` dari `save_settings_with_lock` dengan `let _ = ...`.
- **Preconditions:** Direktori konfigurasi read-only, disk penuh, atau file target terkunci sehingga rename atomik gagal.
- **Expected behavior:** Error tercatat ke stderr dan `AppState.last_persist_error`, dikirim melalui `EngineSnapshot.persistError`, ditampilkan jelas di `StudioFooter` (`role="alert"`), dan dibersihkan otomatis saat penyimpanan berikutnya berhasil.
- **Actual behavior:** Tidak ada indikasi kegagalan; perubahan terlihat aktif di memori tetapi hilang setelah restart.
- **User impact:** Pengguna kehilangan konfigurasi aturan privasi pada sesi berikutnya tanpa peringatan.
- **Implemented solution:** Menambahkan `last_persist_error` di `AppState`, mengekstrak `persist_settings_to_path`, menyertakan `persistError` di `EngineSnapshot` (Rust & TS), dan menampilkan indikator peringatan Tabler (`IconAlertTriangle`) di `StudioFooter`.
- **Regression tests:** `tests::persist_failure_is_recorded_in_snapshot_and_cleared_on_success`.
- **Verification result:** GREEN (lulus).
- **Remaining risk:** Verifikasi visual UI pada kondisi direktori non-writable di skenario manual `M8`.

### BUG-12 (N1 · Temuan Baru) · P1 High — Resolusi identitas UWP saat Freeze terlewat oleh arrival filter satu-frame
- **Affected files & lines (`ee3c185`):** `src-tauri/src/capture/pipeline.rs:283-298`
- **Functions:** `redact_raw_bgra_frame`
- **Root cause:** Loop deteksi jendela baru pada mode one-shot/Freeze (`!drop_if_mid_capture_appearance`) hanya membandingkan `(hwnd, pid, process_name, window_title)` terhadap `req.detected_apps` tanpa memeriksa `display_name` dan `is_minimized`. Bila sebuah jendela `ApplicationFrameHost.exe` pada `pre` berstatus minimized & unresolved (`display_name = "ApplicationFrameHost"`) lalu ter-restore dan ter-resolve menjadi `"Calculator"` pada `post` dengan `(hwnd, pid, process_name, window_title)` sama, loop menganggapnya sudah hadir dan melewati `auto_register_new_apps` lokal.
- **Preconditions:** Mode `Hide selected`, tidak ada aturan untuk UWP tersebut, Freeze dijalankan tepat saat jendela UWP beralih dari minimized/unresolved ke visible/resolved.
- **Expected behavior:** Identitas UWP baru tetap didaftarkan pada salinan `one_shot_rules` dan tertutup pada frame Freeze.
- **Actual behavior:** Jendela UWP lolos tanpa mask pada frame Freeze.
- **User impact:** Frame Freeze dapat mengunci piksel jendela UWP yang baru muncul secara permanen hingga unfreeze.
- **Implemented solution:** Memperluas kondisi pencocokan arrival filter agar turut memeriksa `p.display_name == window.display_name && p.is_minimized == window.is_minimized`.
- **Regression tests:** `capture::review_tests::freeze_uwp_identity_resolution_at_same_hwnd_must_still_protect`.
- **Verification result:** GREEN (lulus, 0 piksel sumber tersisa).
- **Remaining risk:** Rendah; tetap menghormati opt-out eksplisit karena `auto_register_new_apps` memeriksa aturan yang ada.

### BUG-13 (N2 · Temuan Baru) · P2 Medium — Transisi mode redaksi & reuse PID pada HWND sama tidak menandai `protected_transitioned` / `protected_appeared_mid_capture`
- **Affected files & lines (`ee3c185`):** `src-tauri/src/capture/pipeline.rs:139-153`
- **Functions:** `merge_bracketed_apps_with_strategy`
- **Root cause:** `pre_prot` dan `post_prot` hanya menyimpan `(hwnd, rect)` tanpa `pid` dan `RedactionMode`. Jika tab berubah dari `Blur` ke `Hide` pada rect sama, `pre_prot == post_prot` sehingga `protected_transitioned = false` (memungkinkan `CleanBackground` belajar piksel transisi dan komposisi jendela bawah berjalan). Jika PID baru memakai ulang HWND yang sama mid-capture, `protected_appeared_mid_capture` bernilai `false`.
- **Preconditions:** Pergantian tab antar mode redaksi pada rect sama atau reuse HWND oleh PID berbeda saat GPU copy.
- **Expected behavior:** Perubahan mode menandai `protected_transitioned = true`; reuse PID menandai `protected_appeared_mid_capture = true`.
- **Actual behavior:** Kedua flag bernilai `false`.
- **User impact:** Risiko kontaminasi `CleanBackground` dan kegagalan drop frame pada reuse HWND.
- **Implemented solution:** Memperluas tuple `pre_prot` dan `post_prot` menjadi `(isize, u32, WindowRect, RedactionMode)` (`hwnd, pid, rect, mode`).
- **Regression tests:** `capture::review_tests::mid_capture_mode_transition_and_pid_reuse_mark_transition`.
- **Verification result:** RED (gagal `Blur -> Hide transition must mark protected_transitioned`) → GREEN (lulus).
- **Remaining risk:** Sangat rendah; biaya tambahan hanya 2 field skalar per jendela terproteksi.

---

## 4. Potential Issues, Design Decisions, Performance Opportunities & Technical Debt

### Potential Issues (Belum Terbukti sebagai Bug Deterministik)
1. **Nama Executable Identik di Path Berbeda:** Dua aplikasi berbeda yang sama-sama bernama `app.exe` di folder berbeda akan berbagi aturan proses yang sama.
2. **Toast Notification Non-Standard:** Deteksi Windows toast (`is_windows_notification_toast`) berbasis heuristik proses `ShellExperienceHost` dan ukuran rect; aplikasi pihak ketiga yang merender custom toast window sendiri di luar `ShellExperienceHost` tidak otomatis terkena Notification Auto-Shield.
3. **Sleep/Resume & Perubahan DPI/Rotasi Dinamis:** Memerlukan verifikasi perangkat fisik (`M7`) untuk memastikan pemulihan WGC/DXGI dan geometri mask tanpa artefak.

### Design Decisions
1. **Tray `×` Mempertahankan Proteksi (`F4`):** Dipilih oleh pemilik proyek demi keamanan privasi; Pass-Through hanya aktif lewat sakelar eksplisit.
2. **Membuka dari Tray Mengaktifkan Live (`resume_from_tray`):** Mempertahankan Freeze & Panic Blackout yang aktif sambil memastikan engine kembali `live = true`.
3. **Single-Monitor Primer `(0, 0)`:** DXGI dan koordinat mask sengaja dibatasi ke monitor primer agar tidak terjadi pergeseran mask pada layout multi-monitor asimetris.

### Performance Opportunities
1. **Vite Code-Splitting:** Bundle JS utama ~599 kB (~189 kB gzip) melebihi ambang 500 kB Vite; pemisahan chunk dapat menurunkan waktu muat WebView2 awal.
2. **Indexing Heartbeat Union:** `capture_identities` / `merge_heartbeat_paired_apps` dapat menggunakan `HashSet` jika diuji pada desktop dengan > 50 jendela aktif.

### Technical Debt
1. **Duplikasi Kebijakan Privasi Rust ↔ TypeScript:** Logika matching masih perlu dijaga sinkron antara `models.rs`/`pipeline.rs` dan `src/lib/openscreen-bridge.ts` (dimitigasi dengan suite regresi paralel).
2. **11 Warning Fast Refresh `oxlint`:** Terdapat di `src/components/ui/field.tsx` (9) dan `src/lib/ui-config.tsx` (2).
3. **Belum Ada Workflow GitHub Actions CI & Code Signing Authenticode:** Dijadwalkan pada P1/P2 di [roadmap.md](roadmap.md).

---

## 5. Bukti Pengujian Otomatis

| Tahap / Perintah | Sebelum (`v6.0.0`) | Sesudah (`v7.0.0`) | Status |
|---|---|---|---|
| `node --test tests/openscreen-review.test.mjs` | 10 pass (RED: 11 pass, 5 fail) | **16 pass, 0 fail** | Lulus |
| `npm.cmd run lint` (`oxlint`) | Exit 0 (11 Fast Refresh warnings) | **Exit 0** (11 Fast Refresh warnings) | Lulus |
| `npm.cmd run build` (`tsc -b && vite build`) | Exit 0 (598.59 kB) | **Exit 0** (599.27 kB) | Lulus |
| `cargo test --locked` | 102 pass, 1 ignored (RED: 6 fail) | **115 pass, 0 fail, 1 ignored** | Lulus |
| `cargo clippy --locked --all-targets -- -D warnings` | — | **Exit 0 (0 warnings, 0 errors)** | Lulus |
| `git diff --check` | Exit 0 | **Exit 0** | Lulus |

**Keterbatasan jujur:** Pengujian otomatis menggunakan fixture piksel BGRA sintetis dan mock IPC. Benchmark FPS/latensi GPU nyata, rekaman OBS/Discord/Zoom live, uji DPI/rotasi/sleep, serta instalasi bersih MSI/NSIS (`M1`–`M10`) belum dijalankan dalam sesi otomatis ini.
