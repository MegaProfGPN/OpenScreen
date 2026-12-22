# Development Guide — OpenScreen

Panduan lengkap untuk menyiapkan lingkungan pengembangan lokal, memahami struktur modul, menjalankan pengujian, dan menguji MCP secara lokal di Windows.

## 1. Prasyarat Windows

- **OS**: Windows 10 (2004+) atau Windows 11 x64.
- **Node.js**: v20+ (disarankan v24 LTS untuk `node --test` TypeScript stripping native).
- **Rust**: Toolchain MSVC stabil (`x86_64-pc-windows-msvc`) dengan `rustfmt` dan `clippy`.
- **Build Tools**: Visual Studio 2022 C++ Build Tools + Windows 10/11 SDK (atau jalankan `.\setup-tauri-windows.ps1`).

## 2. Setup Awal

```powershell
# Instal dependensi frontend sesuai package-lock.json
npm.cmd ci

# Cek kompilasi dan test Rust
cargo test --locked --manifest-path src-tauri/Cargo.toml

# Cek regresi bridge TypeScript via Node
node --test tests/openscreen-review.test.mjs
```

## 3. Menjalankan Aplikasi dalam Mode Dev

```powershell
# Menjalankan Vite dev server + Tauri v2 desktop window secara bersamaan
npm.cmd run tauri dev
```

- Frontend dev server berjalan di `http://localhost:1420`.
- Jika dibuka di browser biasa (tanpa `__TAURI_INTERNALS__`), `src/lib/openscreen-bridge.ts` otomatis memakai mock state untuk pengembangan UI cepat.

## 4. Peta Modul Utama

| Area | Lokasi | Peran |
|---|---|---|
| Frontend State & IPC | `src/hooks/use-openscreen-state.ts`, `src/lib/openscreen-bridge.ts` | Epoch sync, event listener cleanup, rule matching parity, binary JPEG decode |
| Studio UI | `src/App.tsx`, `src/components/*.tsx` | Header, MonitorPanel, PipMiniMonitor, AppRulesList, StudioFooter, TablerIcon |
| Core State & Lifecycle | `src-tauri/src/lib.rs`, `state.rs`, `commands.rs`, `tray.rs`, `shortcuts.rs` | `AppState`, 24 IPC commands, tray, global shortcuts, persistence surfacing |
| Privacy Models | `src-tauri/src/models.rs`, `persistence.rs` | Rule normalization, `unresolved_host`, `exact_process_target`, atomic `settings.json` |
| Win32 Subsystem | `src-tauri/src/win32_apps/` | Window enumeration, `layered_alpha`, display affinity, UIA taskbar, wallpaper |
| Capture & Redaction | `src-tauri/src/capture/`, `redactor.rs` | WGC/DXGI/GDI backends, GPU downscaler, Z-order bracketing, Blur/Cover/Hide |
| Safe Screen Window | `src-tauri/src/safe_screen_window/` | D3D11 Flip-Model presenter, GDI Zoom compat, smart off-screen parking |
| Built-in MCP | `src-tauri/src/mcp_server.rs`, `mcp_bridge.rs` | JSON-RPC 2.0 stdio (`--mcp`) dan loopback HTTP (`127.0.0.1:17420`) |

## 5. Menguji Built-in MCP Secara Lokal

Setelah build (`cargo build --manifest-path src-tauri/Cargo.toml`):

```powershell
# Uji handshake initialize dan tools/list via stdio
'{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' | .\src-tauri\target\debug\openscreen.exe --mcp
'{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' | .\src-tauri\target\debug\openscreen.exe --mcp
```

## 6. Konvensi Kode

- Source code dan komentar kode ditulis dalam **bahasa Inggris**.
- Setiap perubahan pada logika matching atau prioritas privasi di Rust (`models.rs`, `capture/pipeline.rs`) **wajib** diselaraskan dengan TypeScript (`src/lib/openscreen-bridge.ts`) dan diuji di kedua suite (`cargo test` dan `node --test`).
- Gunakan `cargo fmt --manifest-path src-tauri/Cargo.toml --all` sebelum commit.
