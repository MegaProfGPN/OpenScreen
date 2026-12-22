# Contributing to OpenScreen

Terima kasih telah tertarik berkontribusi ke **OpenScreen**. Semua kontribusi harus mempertahankan jaminan privasi utama proyek: **offline-first, local-only, zero telemetry, zero DLL injection, dan fail-closed privacy logic**.

## Alur Pengembangan

1. Fork atau buat branch baru dari `main`.
2. Ikuti alur **TDD (Red → Green → Refactor)** untuk setiap perbaikan logika privasi, capture, state, atau bridge:
   - Tulis tes regresi yang gagal terlebih dahulu di `src-tauri/src/capture/review_tests.rs`, `src-tauri/src/win32_apps/tests.rs`, `src-tauri/src/persistence.rs`, `src-tauri/src/lib.rs`, atau `tests/openscreen-review.test.mjs`.
   - Implementasikan perbaikan minimal dan bersih.
   - Verifikasi kesetaraan logika antara Rust (`models.rs`, `capture/pipeline.rs`) dan TypeScript (`src/lib/openscreen-bridge.ts`).
3. Gunakan bahasa Inggris untuk source code dan komentar kode.
4. Untuk perubahan UI, gunakan komponen Wingo UI / Tailwind CSS v4 yang sudah ada dan ikon dari `src/components/TablerIcon.tsx` (`@tabler/icons-react`).

## Gerbang Verifikasi Wajib Sebelum PR

Jalankan seluruh perintah berikut dari root repository di Windows dan pastikan semuanya keluar dengan kode `0`:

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

## Kebijakan Data & Pengujian

- Gunakan selalu **fixture sintetis** (warna/piksel buatan, judul dummy seperti `"Private"` / `"Notes"`) di dalam unit test, screenshot, dan laporan bug.
- **Jangan pernah** menyertakan screenshot layar pribadi nyata, judul dokumen pribadi, atau isi `%LOCALAPPDATA%/com.openscreen.privacy/bridge.token` di commit, issue, atau PR.
- Untuk verifikasi manual pada monitor fisik, ikuti skenario `M1`–`M10` di [test-plan.md](test-plan.md).
