# OpenScreen

Local real-time screen-sharing privacy engine for Windows (Zoom, Discord, Google Meet, OBS Studio) built with **Tauri v2**, **React 19**, **Tailwind CSS v4**, **Wingo UI**, **Tabler Icons**, and **Rust**.

## Features
- **PIP Mini-Monitor Flyout UI:** Compact dark flyout (`448px`) with a live Picture-in-Picture Safe Screen preview (`Audience` vs `My screen`), 2×2 quick app shield tiles, local OCR switches, and instant Panic Blackout (`Ctrl + Shift + P`).
- **Bypass Share Screen & Record (ON/OFF):** Uses Windows `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (`Ctrl + Shift + B`) so **only you** see the OpenScreen control flyout while recording or screen sharing — toggle OFF (`WDA_NONE`) whenever you want OpenScreen visible.
- **Detected Apps on Device:** Real Windows `EnumWindows` + DWM extended frame bounds enumeration lists active desktop windows (WhatsApp, YouTube tabs, Discord, VS Code, Telegram, etc.) with per-app **Blur**, **Cover**, or **Hide** controls.
- **Shareable Safe Screen Window:** Opens a dedicated `OpenScreen Safe Screen` window (`WDA_NONE`) to select via **Share Window** in Zoom, Discord, Google Meet, or OBS — your display stays sharp while your audience sees redacted output.
- **Offline Local OCR:** Pattern detection for API keys (`sk-...`, `ghp_...`, `AIza...`, `AKIA...`, JWTs) and currency balances (`Rp ...`, `$...`) powered locally by `Windows.Media.Ocr` with zero internet calls.
- **Built-in Antigravity MCP Server (Single Binary):** `openscreen.exe` ships with both Stdio (`openscreen.exe --mcp`) and Streamable HTTP (`http://127.0.0.1:17420/mcp`) MCP transports plus a 1-click **Copy MCP** button inside the UI. See [`mcp/README.md`](./mcp/README.md).

## Download
Grab the latest Windows installer (`OpenScreen_0.1.0_x64-setup.exe` / `.msi`) or portable `openscreen.exe` from [GitHub Releases](https://github.com/MegaProfGPN/OpenScreen/releases).

## Development

### Prerequisites (Windows)
- Node.js 20+
- Rust (`rustup` / `cargo`) + Visual Studio 2022 C++ Build Tools (or run `.\setup-tauri-windows.ps1`)

### Commands
```bash
# Install frontend dependencies
npm install

# Run frontend web preview
npm run dev

# Run Rust unit tests & clippy
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml

# Launch live Tauri v2 desktop app
npm run tauri dev

# Build production Windows .exe & .msi installers
npm run tauri build
```
