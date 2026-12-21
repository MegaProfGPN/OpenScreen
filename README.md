# OpenScreen

**Share your screen freely without ever leaking private apps, chats, or notifications.**

OpenScreen is a **local, real-time screen-sharing & recording privacy studio for Windows** built for Discord, Zoom, Google Meet, OBS Studio, and screen recorders. Your own monitor stays 100% sharp and clickable while your audience sees only what you want them to see — powered by hardware **Windows Graphics Capture (WGC)** / **DXGI Desktop Duplication** (with monitor rotation support) and **Direct3D 11 Flip-Model** at **50–60+ FPS**.

> **100% Offline & Local** · Zero cloud uploads · Zero telemetry · Zero DLL injection · Built with **Rust + Tauri v2 + React 19**

---

## Why OpenScreen?

Screen sharing shouldn't force you to close WhatsApp, mute every group chat, or panic every time you Alt-Tab.

| What **You** See | What Your **Audience** Sees |
|---|---|
| Full, sharp, clickable desktop with all your open apps | Protected apps cleanly **Blurred**, **Covered** (`#000000`), or completely **Hidden** |
| OpenScreen Broadcast Studio floating calmly on your screen | **Zero trace of OpenScreen** — window (`WDA_EXCLUDEFROMCAPTURE`) & taskbar icon auto-hidden |
| Multitask freely between Discord, WhatsApp, Chrome, and work | **Real desktop wallpaper + icons** stay intact under `Hide` (with live moving mouse cursor) |
| Incoming Windows chat/OTP notifications visible to you | **Notification Auto-Shield** blocks Windows toast popups from ever appearing on stream |

### Key Benefits
- **Zero Accidental Leaks While Multitasking** — Newly opened desktop apps are automatically protected on Frame 0 so you never have to scramble to toggle them first. Apps you explicitly turn OFF stay visible to your audience.
- **Smooth 50–60+ FPS Performance** — Hardware DXGI Desktop Duplication with double-buffered GPU staging keeps both `OpenScreen Safe Screen` and the live `Audience` / `My screen` preview silky-smooth with minimal latency.
- **No Dropped Discord Streams** — Closing OpenScreen (`×`) hides it to the Windows System Tray in **Pass-Through mode** (streaming plain Screen 1) so your Discord or OBS share never disconnects.
- **Clean, Distraction-Free Broadcast Studio** — One spacious `940 × 560` control window with a live 16:9 monitor on the left and all open applications on the right — no buried menus or cluttered settings pages.
- **Safe & Private by Design** — Runs completely offline on your machine. No account, no internet requirement, and no invasive DLL injection into Discord or other apps.

---

## Core Features

### 3 Real-Time Privacy Modes
- **Blur** — Deep, fast 4× pyramid Gaussian-style privacy blur over sensitive windows while keeping their taskbar icons visible.
- **Cover** — Instant solid pure-black (`#000000`) redaction box (with optional `Frosted` style in the footer) while keeping taskbar icons visible.
- **Hide (Stealth)** — Completely removes the window to reveal your real Windows desktop (wallpaper + desktop icons) and any unprotected windows behind it, **automatically removes the app's taskbar icon**, and smoothly compacts the remaining taskbar icons with zero empty gap.

### Smart Protection Controls
- **Focus Mode (`Hide` | `Show only`)** — Switch between hiding selected apps (*Blacklist*) or showing **only** 1–2 chosen apps (*Allowlist*) while everything else is automatically hidden during high-stakes presentations. Browser permissions are isolated from desktop app rules, inactive mode choices are preserved across switches, and rule rows show `Configured` whenever output is paused/frozen/blacked out.
- **Per-Tab Browser Protection (`+ Tab`)** — Protect sensitive tabs (e.g., YouTube, Spotify, WhatsApp Web, Gmail) inside Chrome, Brave, Edge, or Firefox without hiding the rest of your browser.
- **Notification Auto-Shield** — Automatically hides incoming Windows 10/11 toast notifications (`ShellExperienceHost`) on the audience feed.
- **Freeze Screen (Custom Keybind)** — Freeze the audience output while your real screen stays completely free to browse or reply to messages — the Windows taskbar clock keeps ticking live so the stream still looks natural.
- **Panic Blackout (`Ctrl + Shift + P`)** — Instantly replace the entire audience screen with solid black in one keystroke.
- **Universal Windows App Support** — Resolves Microsoft Store / UWP `CoreWindow` child processes (`ApplicationFrameHost.exe` → real app), owned pop-out windows (e.g. call pop-outs), and untitled Electron startup windows cleanly; unrecognized UWP hosts stay safely hidden (`Hidden · Unidentified`) instead of persisting document titles.
- **System Tray Quick Controls** — Right-click the tray icon to toggle **Protection**, **Freeze Screen**, **Panic Blackout**, **Focus Mode**, or **Notification Shield** without even bringing up the main window.
- **Built-in MCP Server (Single Binary)** — `openscreen.exe` includes local Stdio (`openscreen.exe --mcp`) and Streamable HTTP (`http://127.0.0.1:17420/mcp`) MCP support. See [`mcp/README.md`](./mcp/README.md).

---

## Get Started in 30 Seconds

1. **Install & Launch** — Grab the latest Windows installer (`OpenScreen_6.0.0_x64-setup.exe`, `.msi`, or standalone `openscreen.exe`) from [GitHub Releases (`v6.0.0`)](https://github.com/MegaProfGPN/OpenScreen/releases/latest) (or build from source below). OpenScreen starts **Live** with `OpenScreen Safe Screen` parked quietly in the background.
2. **Share Safe Screen** — In **Discord, Zoom, Google Meet, or OBS**, choose **Share Window / Application → `OpenScreen Safe Screen`**.
3. **Multitask with Confidence** — Pick **Blur**, **Cover**, or **Hide** per app, click **`+ Tab`** on browsers, or switch to **`Show only`** mode while checking the live **Audience / My screen** monitor.

---

## Global Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl + Shift + P` | Toggle **Panic Blackout** (instant solid black audience screen) |
| `Ctrl + Shift + B` | Toggle manual **Hide OpenScreen** (`WDA_EXCLUDEFROMCAPTURE`) |
| `Ctrl + Shift + F` *(customizable)* | Toggle **Freeze Screen** (when Freeze is armed) |

---

## Build from Source (Windows)

### Prerequisites
- **Windows 10 (2004+) / Windows 11**
- **Node.js 20+**
- **Rust (`rustup` / `cargo`)** + Visual Studio 2022 C++ Build Tools (or run `.\setup-tauri-windows.ps1`)

### Commands
```bash
# Install frontend dependencies
npm install

# Run Rust linter & unit tests (103 tests: 102 unit + 1 ignored benchmark)
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml

# Run Node.js frontend/bridge regression tests (10 tests)
node --test tests/openscreen-review.test.mjs

# Run live Tauri v2 desktop app in development
npm run tauri dev

# Build production Windows release + NSIS (.exe) & MSI installers
npm run tauri build
```

---

## Architecture & Repository Map

```mermaid
flowchart TB
    subgraph UI["Frontend · React 19 + TypeScript (src/)"]
        APP["App.tsx + StudioHeader / StudioFooter"]
        MON["MonitorPanel.tsx + PipMiniMonitor.tsx<br/>60 FPS Canvas Binary Preview"]
        LIST["AppRulesList.tsx<br/>Apps & Per-Tab Rules"]
        HOOK["use-openscreen-state.ts + openscreen-bridge.ts<br/>Tauri IPC, Epoch Sync & Rule Helpers"]
        APP --> MON
        APP --> LIST
        APP --> HOOK
        MON --> HOOK
    end

    subgraph CORE["Backend · Modular Rust + Tauri v2 (src-tauri/src/)"]
        ENTRY["lib.rs + commands.rs + tray.rs<br/>24 IPC Commands & System Tray"]
        STATE["state.rs + shortcuts.rs<br/>AppState, Freeze Lock & Global Hotkeys"]
        WIN32["win32_apps/<br/>enumerate · affinity · wallpaper · taskbar"]
        CAP["capture/<br/>wgc · dxgi · gdi · gpu_downscaler · cursor · clock · taskbar · encode · pipeline"]
        RED["redactor.rs<br/>Blur, Black/Frosted Cover, Stealth Hide & CleanBackground"]
        SAFE["safe_screen_window/<br/>d3d11 · lifecycle · wndproc"]
        MOD["models.rs & persistence.rs<br/>Rule Matching & Atomic settings.json"]

        ENTRY --> STATE
        STATE --> WIN32
        STATE --> CAP
        CAP --> RED
        CAP --> WIN32
        STATE --> SAFE
        STATE --> MOD
    end

    subgraph MCP["Built-in MCP Server (Single Binary)"]
        STDIO["mcp_server.rs<br/>openscreen.exe --mcp (JSON-RPC 2.0 Stdio · 11 Annotated Tools)"]
        HTTP["mcp_bridge.rs<br/>127.0.0.1:17420 (/mcp & /command, Token Auth)"]
        STDIO <--> HTTP
        HTTP <--> STATE
    end

    HOOK <-->|"Tauri IPC + Events"| ENTRY
    SAFE -->|"Share Window"| EXT["Discord / Zoom / Google Meet / OBS"]
```

### Codebase Map

| Path | Responsibility |
|---|---|
| [`src/App.tsx`](./src/App.tsx) | Slim Broadcast Studio shell wiring header, monitor pane, rules pane, and footer |
| [`src/hooks/use-openscreen-state.ts`](./src/hooks/use-openscreen-state.ts) | Centralized frontend state, epoch-sequenced IPC polling, event listeners, and shortcut recording |
| [`src/components/StudioHeader.tsx`](./src/components/StudioHeader.tsx) | Custom titlebar, live FPS/status pill, Protection switch, and window/tray controls |
| [`src/components/MonitorPanel.tsx`](./src/components/MonitorPanel.tsx) | Audience / My screen switcher, `PipMiniMonitor`, and Freeze / Hide OpenScreen / Blackout cards |
| [`src/components/PipMiniMonitor.tsx`](./src/components/PipMiniMonitor.tsx) | Isolated 60 FPS `<canvas>` preview fed by zero-Base64 binary JPEG frames (`lastSeq` deduplicated) |
| [`src/components/AppRulesList.tsx`](./src/components/AppRulesList.tsx) | Hide / Show only focus mode, active browser tab chips, and Open Applications rule list |
| [`src/components/StudioFooter.tsx`](./src/components/StudioFooter.tsx) | Status bar, Notification Auto-Shield toggle, Cover style cycler, and Safe Screen focus button |
| [`src/lib/openscreen-bridge.ts`](./src/lib/openscreen-bridge.ts) | Typed Tauri IPC bridge, browser mock fallback, app/tab rule builders, and shortcut key mapping |
| [`src/types/openscreen.ts`](./src/types/openscreen.ts) | Shared TypeScript types mirroring Rust `models.rs` structs & enums |
| [`src/hooks/`](./src/hooks/) | Reusable hooks (`use-openscreen-state.ts`, `use-shortcut.ts`, `use-long-press.ts`, `use-controllable-state.ts`, `use-media-query.ts`) |
| [`src-tauri/src/main.rs`](./src-tauri/src/main.rs) | Unified binary entrypoint (launches `--mcp` stdio server, focuses existing instance, or boots Tauri GUI) |
| [`src-tauri/src/lib.rs`](./src-tauri/src/lib.rs) | Slim Tauri builder wiring modules, startup settings load, and window lifecycle |
| [`src-tauri/src/state.rs`](./src-tauri/src/state.rs) | `AppState`, snapshot builders, Pass-Through / Live transitions, and native Safe Screen frame pump |
| [`src-tauri/src/commands.rs`](./src-tauri/src/commands.rs) | All 24 `#[tauri::command]` IPC handlers |
| [`src-tauri/src/shortcuts.rs`](./src-tauri/src/shortcuts.rs) | Shortcut parser, global shortcut plugin handler, and serialized Screen Freeze transitions |
| [`src-tauri/src/tray.rs`](./src-tauri/src/tray.rs) | Windows System Tray menu & quick-control event handlers |
| [`src-tauri/src/capture/`](./src-tauri/src/capture/) | Modular desktop capture & redaction pipeline (`mod.rs`, `wgc.rs`, `dxgi.rs`, `gdi.rs`, `gpu_downscaler.rs`, `cursor.rs`, `clock.rs`, `taskbar.rs`, `encode.rs`, `pipeline.rs`, `tests.rs`, `review_tests.rs`) |
| [`src-tauri/src/redactor.rs`](./src-tauri/src/redactor.rs) | Fast 4× pyramid Blur, Pure Black / Frosted Cover, Stealth Hide, and `CleanBackground` snapshot tracker |
| [`src-tauri/src/safe_screen_window/`](./src-tauri/src/safe_screen_window/) | Modular native Win32 Safe Screen window (`mod.rs`, `d3d11.rs`, `lifecycle.rs`, `wndproc.rs`) |
| [`src-tauri/src/win32_apps/`](./src-tauri/src/win32_apps/) | Modular Win32 subsystem (`mod.rs`, `enumerate.rs`, `affinity.rs`, `wallpaper.rs`, `taskbar.rs`, `tests.rs`) |
| [`src-tauri/src/models.rs`](./src-tauri/src/models.rs) | Core domain models (`ProtectionRule`, `DetectedApp`, `EngineSnapshot`), normalization, and auto-registration |
| [`src-tauri/src/persistence.rs`](./src-tauri/src/persistence.rs) | Atomic `settings.json` persistence with corruption backup and rule deduplication |
| [`src-tauri/src/mcp_server.rs`](./src-tauri/src/mcp_server.rs) | MCP JSON-RPC 2.0 router & stdio transport (`openscreen.exe --mcp`, 11 annotated tools) |
| [`src-tauri/src/mcp_bridge.rs`](./src-tauri/src/mcp_bridge.rs) | Loopback-only HTTP bridge (`127.0.0.1:17420`) with per-session token auth, CSRF/host checks, and worker cap |
| [`mcp/`](./mcp/) | MCP configuration template ([`mcp_config.json`](./mcp/mcp_config.json)) and setup guide ([`mcp/README.md`](./mcp/README.md)) |
| [`tests/openscreen-review.test.mjs`](./tests/openscreen-review.test.mjs) | Node.js regression suite (10 tests) verifying tab normalization, rule ID parity, browser/UWP Allowlist policies, live status labels, and mock bridge persistence |

---

## Tech Stack
- **Core Engine:** Rust, Win32 API (`windows-rs`), DXGI Desktop Duplication, Direct3D 11 Flip-Model SwapChain, Windows UI Automation
- **Desktop Shell:** Tauri v2 (Single-binary app + System Tray + Global Shortcuts + Built-in MCP server)
- **Frontend UI:** React 19, TypeScript, Tailwind CSS v4, Wingo UI, Tabler Icons
