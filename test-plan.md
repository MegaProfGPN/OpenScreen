# Rencana Verifikasi OpenScreen (v7.0.0)

## 1. Pengujian Otomatis (Dari Root Repository)

Prasyarat: Windows 10/11, Node.js 20+ (disarankan Node 24), Rust MSVC, Windows SDK, dan prasyarat Tauri. Untuk instalasi bersih jalankan `npm.cmd ci`. Setiap perintah wajib keluar dengan exit code `0`:

```powershell
npm.cmd ci
node --test tests/openscreen-review.test.mjs
npm.cmd run lint
npm.cmd run build
cargo fmt --manifest-path src-tauri/Cargo.toml --all --check
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
git diff --check
```

### Cakupan Pengujian Otomatis (`v7.0.0`)

- **Rust (`115` lulus, `0` gagal, `1` benchmark ignored):**
  - Privasi & piksel sintetis BGRA: `src-tauri/src/capture/review_tests.rs` (`F1`, `F2`, `F3`, `F5`, `F7`, `F8`, `F10`, `N1`, `N2`, serta seluruh regresi v6.0.0)
  - Cache piksel jendela bawah: `src-tauri/src/capture/gdi.rs` (`expired_lower_window_pixels_are_not_replayed_while_refreshing`)
  - Enumerasi Win32 & alpha 0..255: `src-tauri/src/win32_apps/tests.rs` (`only_fully_opaque_layers_can_occlude`)
  - Lifecycle tray & persistensi: `src-tauri/src/lib.rs` (`reopening_the_controller_keeps_emergency_protection`, `persist_failure_is_recorded_in_snapshot_and_cleared_on_success`)
  - Models, persistence, redactor, taskbar, D3D11 staging copy, MCP JSON-RPC & HTTP bridge.
- **Node.js (`16` lulus, `0` gagal):**
  - Kesetaraan matcher TypeScript vs Rust: `tests/openscreen-review.test.mjs`.
- **Catatan:** `capture::tests::bench_pipeline_stages` sengaja `#[ignore]` dan tidak mengukur FPS perangkat keras.

## 2. Verifikasi Manual pada Desktop Dummy (`M1`–`M10`)

Gunakan profil Windows uji **tanpa data pribadi**. Buat dua jendela contoh dengan teks besar `PRIVATE` dan `PUBLIC` berwarna kontras. Rekam **OpenScreen Safe Screen** dengan OBS secara lokal dan periksa frame demi frame pada backend aktif (WGC / DXGI / GDI).

| ID | Skenario | Hasil yang Diharapkan |
|---|---|---|
| **M1** | Mode `Show only` tanpa izin Chrome + Tab rule `Blur`, lalu beri izin Chrome | Seluruh Chrome tersembunyi (`Hide`) sebelum izin; setelah izin hanya tab yang cocok diburamkan (`Blur`). |
| **M2** | Ganti berulang antara tab `Cover` solid dan `Blur`, geser jendela, lalu tekan Freeze | Piksel `PRIVATE` yang wajib `Cover` tidak pernah bocor saat transisi maupun saat Freeze aktif. |
| **M3** | Jalankan dua executable dummy berawalan sama (mis. `Code.exe` & `Code-private.exe`) | Izin `Show only` tidak menyebar; opt-out `Hide selected` pada `Code.exe` tidak menonaktifkan `Code-private.exe`. |
| **M4** | Letakkan overlay `LWA_ALPHA` bernilai `0, 1, 16, 17, 239, 240, 254, 255` di atas jendela `Cover` | Alpha `1..=254` tidak pernah melubangi mask `Cover`; popup alpha `>= 1` di atas jam menghentikan clock patch saat Freeze. |
| **M5** | Aktifkan `Hide`, ubah isi jendela publik di bawahnya, lalu hentikan & buka ulang proses | Tidak ada replay piksel kedaluwarsa (`>= 250ms`) atau lintas PID; catat kedipan latar saat refresh bila ada. |
| **M6** | Klik tombol `×` dan buka ulang dari System Tray saat `Live`, `Pass-Through`, `Freeze`, dan `Panic Blackout` | Tombol `×` mempertahankan mode aktif (`Live`/`Freeze`/`Blackout`) tanpa beralih ke Pass-Through; membuka dari tray mengaktifkan `Live` sambil menjaga Freeze/Blackout. |
| **M7** | Ubah skala DPI, rotasi layar, lakukan sleep/resume, dan lepas/pasang monitor sekunder | Area mask tetap selaras pada monitor primer atau frame ditahan saat tidak siap; catat backend yang pulih. |
| **M8** | Ubah aturan & restart normal, lalu uji saat `settings.json` tidak dapat ditulis (read-only/terkunci) | Simpan normal bertahan sesudah restart; gagal simpan memunculkan banner `Settings not saved` di footer dan hilang ketika simpan berhasil lagi. |
| **M9** | Buka preview `My screen` lalu `Audience` saat `Panic Blackout` aktif | Output `OpenScreen Safe Screen` dan preview `Audience` tetap hitam pekat (`#000000`); preview lokal tidak bocor ke penonton. |
| **M10** | Pasang, jalankan, dan hapus installer `OpenScreen_7.0.0_x64-setup.exe` (NSIS) dan `.msi` pada profil uji bersih | Versi `7.0.0` cocok, pintasan, tray, dan `--mcp` berfungsi, uninstall tidak menghapus dokumen pengguna. |

### Format Pencatatan Sesi Manual

Catat untuk setiap sesi: `commit SHA`, `versi`, `OS build`, `GPU & driver`, `DPI`, `backend aktif`, `skenario (M1–M10)`, `frame bermasalah (jika ada)`, `ekspektasi vs aktual`, dan `status (Lulus / Gagal / Belum diuji)`. Jangan pernah melampirkan screenshot data pribadi atau `bridge.token`.
