# Release Process — OpenScreen

Panduan standar rilis untuk **OpenScreen** agar sinkronisasi versi, gerbang pengujian, artefak installer, dan catatan rilis selalu konsisten dan dapat diaudit.

## 1. File Versi yang Harus Sinkron

Sebelum membuat tag rilis, pastikan seluruh manifest berikut memiliki versi semantik yang identik:

1. `package.json` (`"version"`)
2. `package-lock.json` (`"version"` dan `packages[""].version`)
3. `src-tauri/Cargo.toml` (`version`)
4. `src-tauri/Cargo.lock` (entri `name = "openscreen"`)
5. `src-tauri/tauri.conf.json` (`"version"`)
6. `src-tauri/src/mcp_server.rs` — otomatis membaca `env!("CARGO_PKG_VERSION")` (tidak perlu diedit manual).

## 2. Gerbang Kualitas Otomatis (Wajib Exit 0)

Jalankan seluruh perintah dari root repository:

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

## 3. Build Artefak Windows (Standalone + NSIS + MSI)

```powershell
npm.cmd run tauri build
```

Artefak output yang dihasilkan:
- Standalone + built-in MCP: `src-tauri/target/release/openscreen.exe`
- NSIS per-user installer: `src-tauri/target/release/bundle/nsis/OpenScreen_<ver>_x64-setup.exe`
- MSI machine installer: `src-tauri/target/release/bundle/msi/OpenScreen_<ver>_x64_en-US.msi`

## 4. Verifikasi Pasca-Build & Checklist Rilis

1. Uji smoke CLI MCP pada binary rilis (`initialize` melaporkan versi baru, `tools/list` menampilkan 11 tools).
2. Jalankan verifikasi manual `M1`–`M10` di [test-plan.md](test-plan.md) pada profil Windows bersih dengan jendela dummy. Jika belum dijalankan pada perangkat fisik, nyatakan secara eksplisit cakupan uji di release notes.
3. Perbarui `CHANGELOG.md`, `README.md`, `audit.md`, dan `roadmap.md`.
4. Buat commit bersih, tag anotasi `vX.Y.Z`, push branch & tag, perbarui metadata GitHub (About / Topics), lalu publikasikan GitHub Release beserta artefak `.exe` dan `.msi`.

## 5. Rollback

Jika ditemukan regresi privasi pada rilis publik:
1. Tandai rilis bermasalah sebagai *Pre-release* atau tarik aset di GitHub Releases.
2. Kembalikan tag/release sebelumnya sebagai *Latest*.
3. Buat hotfix branch dari tag stabil terakhir dengan tes regresi yang mereproduksi bug sebelum merilis versi patch berikutnya.
