# OpenScreen

[Architecture](architecture.md) · [Deep Audit](audit.md) · [Test Plan](test-plan.md) · [Roadmap](roadmap.md) · [Privacy](PRIVACY.md) · [Performance](PERFORMANCE.md) · [Development](DEVELOPMENT.md) · [Troubleshooting](TROUBLESHOOTING.md) · [Changelog](CHANGELOG.md)

**Share your screen freely without ever leaking private apps, chats, or notifications.**

OpenScreen is a **local, real-time screen-sharing & recording privacy studio for Windows** built for Discord, Zoom, Google Meet, OBS Studio, and screen recorders. Your own monitor stays 100% sharp and clickable while your audience sees only what you want them to see — powered by hardware **Windows Graphics Capture (WGC)** / **DXGI Desktop Duplication** (with monitor rotation support) and **Direct3D 11 Flip-Model**.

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
- **Fail-Closed Multitasking Protection** — Newly opened desktop apps are automatically protected in `Hide selected` mode, unidentified/elevated processes (`unknown.exe`) and unresolved UWP hosts stay safely `Hidden · Unidentified`, and partial-alpha overlays (`1..=254`) never punch holes through masks.
- **Hardware Capture Pipeline** — Event-driven Windows Graphics Capture (iGPU) with DXGI Desktop Duplication (rotation-aware) and GDI fallbacks, double-buffered GPU staging, and `ID3D11VideoProcessor` VRAM downscaling keep both `OpenScreen Safe Screen` and the isolated `<canvas>` preview smooth with minimal latency.
- **Safe Close-to-Tray (v7.0.0)** — Closing OpenScreen (`×`) hides the studio controller to the Windows System Tray **while preserving active Live, Freeze, and Panic Blackout protection** so streams never disconnect and private apps never leak unexpectedly. Switch to Pass-Through explicitly via the **Protection** toggle or System Tray menu.
- **Persistence Integrity Alerts (v7.0.0)** — Atomic `settings.json` saves with corruption backup and live UI alerts (`Settings not saved`) if disk persistence ever fails.
- **Clean, Distraction-Free Broadcast Studio** — One spacious `940 × 560` control window with a live 16:9 monitor on the left and all open applications on the right — no buried menus or cluttered settings pages.
- **Safe & Private by Design** — Runs completely offline on your machine. No account, no internet requirement, and no invasive DLL injection into Discord or other apps.

---

## Core Features

### 3 Real-Time Privacy Modes
- **Blur** — Fast 4× pyramid Gaussian-style privacy blur over sensitive windows while keeping their taskbar icons visible. *(Note: use **Cover** or **Hide** for highly sensitive secrets such as passwords or API keys.)*
- **Cover** — Instant solid pure-black (`#000000`) redaction box (with optional `Frosted` style in the footer) while keeping taskbar icons visible. Mid-copy transitions from `Cover`/`Hide` to `Blur` retain the solid mask.
- **Hide (Stealth)** — Completely removes the window to reveal your real Windows desktop (wallpaper + desktop icons) and any unprotected windows behind it (via `(HWND, PID)`-keyed `< 250 ms` cache), **automatically removes the app's taskbar icon**, and smoothly compacts the remaining taskbar icons with zero empty gap.

### Smart Protection Controls
- **Focus Mode (`Hide` | `Show only`)** — Switch between hiding selected apps (*Blacklist*) or showing **only** explicitly allowed apps (*Allowlist*) while everything else is automatically hidden. `Show only` enforces exact normalized executable matching (preventing prefix bleed like `Code.exe` → `Code-private.exe`), checks browser permissions before per-tab rules, and preserves inactive mode choices across switches.
- **Per-Tab Browser Protection (`+ Tab`)** — Protect sensitive tabs (e.g., YouTube, Spotify, WhatsApp Web, Gmail) inside Chrome, Brave, Edge, or Firefox without hiding the rest of your browser.
- **Notification Auto-Shield** — Automatically hides incoming Windows 10/11 toast notifications (`ShellExperienceHost`) on the audience feed.
- **Freeze Screen (Custom Keybind)** — Freeze the audience output while your real screen stays completely free to browse or reply to messages — the Windows taskbar clock keeps ticking live (with popup/transparent-layer occlusion protection) so the stream still looks natural.
- **Panic Blackout (`Ctrl + Shift + P`)** — Instantly replace the entire audience screen with solid black in one keystroke, serialized under `publish_lock` so no in-flight frame can overwrite it.
- **Universal Windows App & Unidentified Process Support** — Resolves Microsoft Store / UWP `CoreWindow` child processes (`ApplicationFrameHost.exe` → real app), owned pop-out windows, and untitled startup windows cleanly; unrecognized UWP hosts and unreadable processes (`unknown.exe`) stay fail-closed (`Hidden · Unidentified`).
- **System Tray Quick Controls** — Right-click the tray icon to toggle **Protection**, **Freeze Screen**, **Panic Blackout**, **Focus Mode**, or **Notification Shield** without bringing up the main window.
- **Built-in MCP Server (Single Binary)** — `openscreen.exe` includes local Stdio (`openscreen.exe --mcp`) and Streamable HTTP (`http://127.0.0.1:17420/mcp`) MCP support with 11 annotated tools. See [`mcp/README.md`](./mcp/README.md).

---

## Get Started in 30 Seconds

1. **Install & Launch** — Grab the latest Windows installer (`OpenScreen_7.0.1_x64-setup.exe`, `OpenScreen_7.0.1_x64_en-US.msi`, or standalone `openscreen.exe`) from [GitHub Releases (`v7.0.1`)](https://github.com/MegaProfGPN/OpenScreen/releases/latest) (or build from source below). OpenScreen starts **Live** with `OpenScreen Safe Screen` parked quietly in the background at native Full HD (`1920px`).
2. **Share Safe Screen** — In **Discord, Zoom, Google Meet, or OBS**, choose **Share Window / Application → `OpenScreen Safe Screen`**. *(Never share raw Screen 1 if you want privacy redaction.)*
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
- **Node.js 20+** *(Node 24 recommended for native TypeScript test execution)*
- **Rust (`rustup` / `cargo`)** + Visual Studio 2022 C++ Build Tools (or run `.\setup-tauri-windows.ps1`)

### Verification & Build Commands
```powershell
# Clean frontend dependency install
npm.cmd ci

# Run Node.js frontend/bridge regression tests (17 tests)
node --test tests/openscreen-review.test.mjs

# Lint & production frontend build
npm.cmd run lint
npm.cmd run build

# Run Rust formatter check, linter (-D warnings), and unit/regression tests (116 passed + 1 ignored benchmark)
cargo fmt --manifest-path src-tauri/Cargo.toml --all --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml

# Run live Tauri v2 desktop app in development
npm.cmd run tauri dev

# Build production Windows release + NSIS (.exe) & MSI installers
npm.cmd run tauri build
```

---

## Architecture & Repository Map

```mermaid
flowchart TB
    subgraph UI["Frontend · React 19 + TypeScript (src/)"]
        APP["App.tsx + StudioHeader / StudioFooter"]
        MON["MonitorPanel.tsx + PipMiniMonitor.tsx"]
        LIST["AppRulesList.tsx (Apps & Per-Tab Rules)"]
        HOOK["use-openscreen-state.ts + openscreen-bridge.ts"]
        APP --> MON
        APP --> LIST
        APP --> HOOK
        MON --> HOOK
    end

    subgraph CORE["Backend · Modular Rust + Tauri v2 (src-tauri/src/)"]
        ENTRY["main.rs + lib.rs + commands.rs + tray.rs"]
        STATE["state.rs + shortcuts.rs (AppState, Locks & Hotkeys)"]
        WIN32["win32_apps/ (enumerate · affinity · wallpaper · taskbar)"]
        CAP["capture/ (wgc · dxgi · gdi · gpu_downscaler · cursor · clock · taskbar · encode · pipeline)"]
        RED["redactor.rs (Blur · Cover · Hide · CleanBackground)"]
        SAFE["safe_screen_window/ (d3d11 · lifecycle · wndproc)"]
        MOD["models.rs & persistence.rs (Matching & Atomic settings.json)"]

        ENTRY --> STATE
        STATE --> WIN32
        STATE --> CAP
        CAP --> RED
        CAP --> WIN32
        STATE --> SAFE
        STATE --> MOD
    end

    subgraph MCP["Built-in MCP Server (Single Binary)"]
        STDIO["mcp_server.rs (openscreen.exe --mcp · 11 Annotated Tools)"]
        HTTP["mcp_bridge.rs (127.0.0.1:17420 · Token Auth & CSRF Guard)"]
        STDIO <--> HTTP
        HTTP <--> STATE
    end

    HOOK <-->|"Tauri IPC + Events"| ENTRY
    SAFE -->|"Share Window"| EXT["Discord / Zoom / Google Meet / OBS"]
```

### Codebase & Documentation Map

| Path | Responsibility |
|---|---|
| [`src/App.tsx`](./src/App.tsx) | Broadcast Studio shell wiring header, monitor pane, rules pane, and footer (including persistence alerts) |
| [`src/hooks/use-openscreen-state.ts`](./src/hooks/use-openscreen-state.ts) | Centralized frontend state, epoch-sequenced IPC polling, event listeners, and shortcut recording |
| [`src/components/StudioHeader.tsx`](./src/components/StudioHeader.tsx) | Custom titlebar, live FPS/status pill, Protection switch, and safe Close-to-Tray control |
| [`src/components/MonitorPanel.tsx`](./src/components/MonitorPanel.tsx) | Audience / My screen switcher, `PipMiniMonitor`, and Freeze / Hide OpenScreen / Blackout cards |
| [`src/components/PipMiniMonitor.tsx`](./src/components/PipMiniMonitor.tsx) | Isolated `<canvas>` preview fed by zero-Base64 binary JPEG frames (`lastSeq` deduplicated) |
| [`src/components/AppRulesList.tsx`](./src/components/AppRulesList.tsx) | Hide / Show only focus mode, active browser tab chips, and Open Applications rule list |
| [`src/components/StudioFooter.tsx`](./src/components/StudioFooter.tsx) | Status bar, persistence error alert (`R1`), Notification Auto-Shield toggle, Cover style cycler, and Safe Screen focus button |
| [`src/components/TablerIcon.tsx`](./src/components/TablerIcon.tsx) | Unified `@tabler/icons-react` icon registry |
| [`src/lib/openscreen-bridge.ts`](./src/lib/openscreen-bridge.ts) | Typed Tauri IPC bridge, browser mock fallback, app/tab rule builders, and Rust-parity visibility resolver |
| [`src/types/openscreen.ts`](./src/types/openscreen.ts) | Shared TypeScript types mirroring Rust `models.rs` structs & enums |
| [`src-tauri/src/main.rs`](./src-tauri/src/main.rs) | Unified binary entrypoint (`--mcp` stdio server, single-instance focus, or Tauri GUI) |
| [`src-tauri/src/lib.rs`](./src-tauri/src/lib.rs) | Tauri builder wiring modules, startup settings load, safe Close-to-Tray lifecycle, and unit tests |
| [`src-tauri/src/state.rs`](./src-tauri/src/state.rs) | `AppState`, `capture_identities`, persistence error tracking, lock ordering, and native Safe Screen frame pump |
| [`src-tauri/src/commands.rs`](./src-tauri/src/commands.rs) | All 24 `#[tauri::command]` IPC handlers |
| [`src-tauri/src/shortcuts.rs`](./src-tauri/src/shortcuts.rs) | Shortcut parser, global shortcut plugin handler, and serialized Screen Freeze transitions |
| [`src-tauri/src/tray.rs`](./src-tauri/src/tray.rs) | Windows System Tray menu & quick-control event handlers |
| [`src-tauri/src/capture/`](./src-tauri/src/capture/) | Modular desktop capture & redaction pipeline (`mod.rs`, `wgc.rs`, `dxgi.rs`, `gdi.rs`, `gpu_downscaler.rs`, `cursor.rs`, `clock.rs`, `taskbar.rs`, `encode.rs`, `pipeline.rs`, `tests.rs`, `review_tests.rs`) |
| [`src-tauri/src/redactor.rs`](./src-tauri/src/redactor.rs) | Fast 4× pyramid Blur, Pure Black / Frosted Cover, Stealth Hide, and `CleanBackground` snapshot tracker |
| [`src-tauri/src/safe_screen_window/`](./src-tauri/src/safe_screen_window/) | Modular native Win32 Safe Screen window (`mod.rs`, `d3d11.rs`, `lifecycle.rs`, `wndproc.rs`) |
| [`src-tauri/src/win32_apps/`](./src-tauri/src/win32_apps/) | Modular Win32 subsystem (`mod.rs`, `enumerate.rs`, `affinity.rs`, `wallpaper.rs`, `taskbar.rs`, `tests.rs`) |
| [`src-tauri/src/models.rs`](./src-tauri/src/models.rs) | Core domain models (`ProtectionRule`, `DetectedApp`, `EngineSnapshot`), exact process matching, `unresolved_host`, and auto-registration |
| [`src-tauri/src/persistence.rs`](./src-tauri/src/persistence.rs) | Atomic `settings.json` persistence with corruption backup and rule deduplication |
| [`src-tauri/src/mcp_server.rs`](./src-tauri/src/mcp_server.rs) | MCP JSON-RPC 2.0 router & stdio transport (`openscreen.exe --mcp`, 11 annotated tools) |
| [`src-tauri/src/mcp_bridge.rs`](./src-tauri/src/mcp_bridge.rs) | Loopback-only HTTP bridge (`127.0.0.1:17420`) with per-session token auth, CSRF/host checks, and worker cap |
| [`mcp/`](./mcp/) | MCP configuration template ([`mcp_config.json`](./mcp/mcp_config.json)) and setup guide ([`mcp/README.md`](./mcp/README.md)) |
| [`tests/openscreen-review.test.mjs`](./tests/openscreen-review.test.mjs) | Node.js regression suite (17 tests) verifying Rust↔TS privacy parity and DPI-aware preview resolution |
| [`architecture.md`](./architecture.md) · [`audit.md`](./audit.md) · [`test-plan.md`](./test-plan.md) · [`roadmap.md`](./roadmap.md) | Full Mermaid architecture diagrams, v7.0.0 deep audit report & technical ratings, verification plan, and roadmap |
| [`PRIVACY.md`](./PRIVACY.md) · [`PERFORMANCE.md`](./PERFORMANCE.md) · [`DEVELOPMENT.md`](./DEVELOPMENT.md) · [`TROUBLESHOOTING.md`](./TROUBLESHOOTING.md) · [`CONTRIBUTING.md`](./CONTRIBUTING.md) · [`RELEASE.md`](./RELEASE.md) · [`CHANGELOG.md`](./CHANGELOG.md) | Privacy guarantees, performance architecture, developer/contributor guides, troubleshooting, and release handbook |
| [`.agents/skills/openscreen-review/SKILL.md`](./.agents/skills/openscreen-review/SKILL.md) · [`readme.skill`](./readme.skill) | Reusable OpenScreen privacy audit & regression review skill |

---

## Tech Stack
- **Core Engine:** Rust, Win32 API (`windows-rs`), Windows Graphics Capture (WGC), DXGI Desktop Duplication, Direct3D 11 Flip-Model SwapChain, Windows UI Automation
- **Desktop Shell:** Tauri v2 (Single-binary app + System Tray + Global Shortcuts + Built-in MCP server)
- **Frontend UI:** React 19, TypeScript, Tailwind CSS v4, Wingo UI, Tabler Icons
