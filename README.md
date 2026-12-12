# OpenScreen

**Share your screen freely without ever leaking private apps, chats, or notifications.**

OpenScreen is a **local, real-time screen-sharing & recording privacy studio for Windows** built for Discord, Zoom, Google Meet, OBS Studio, and screen recorders. Your own monitor stays 100% sharp and clickable while your audience sees only what you want them to see — powered by hardware **DXGI Desktop Duplication** and **Direct3D 11 Flip-Model** at **50–60+ FPS**.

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
- **Cover** — Instant solid pure-black (`#000000`) redaction box (with optional `Paused` or `Frosted` styles in the footer) while keeping taskbar icons visible.
- **Hide (Stealth)** — Completely removes the window to reveal your real Windows desktop (wallpaper + desktop icons) and any unprotected windows behind it, **automatically removes the app's taskbar icon**, and smoothly compacts the remaining taskbar icons with zero empty gap.

### Smart Protection Controls
- **Focus Mode (`Hide` | `Show only`)** — Switch between hiding selected apps (*Blacklist*) or showing **only** 1–2 chosen apps (*Allowlist*) while everything else is automatically hidden during high-stakes presentations.
- **Per-Tab Browser Protection (`+ Tab`)** — Protect sensitive tabs (e.g., YouTube, Spotify, WhatsApp Web, Gmail) inside Chrome, Brave, Edge, or Firefox without hiding the rest of your browser.
- **Notification Auto-Shield** — Automatically hides incoming Windows 10/11 toast notifications (`ShellExperienceHost`) on the audience feed.
- **Freeze Screen (Custom Keybind)** — Freeze the audience output while your real screen stays completely free to browse or reply to messages — the Windows taskbar clock keeps ticking live so the stream still looks natural.
- **Panic Blackout (`Ctrl + Shift + P`)** — Instantly replace the entire audience screen with solid black in one keystroke.
- **Universal Windows App Support** — Resolves Microsoft Store / UWP `CoreWindow` child processes (`ApplicationFrameHost.exe` → real app), owned pop-out windows (e.g. call pop-outs), and untitled Electron startup windows cleanly.
- **System Tray Quick Controls** — Right-click the tray icon to toggle **Protection**, **Freeze Screen**, **Panic Blackout**, **Focus Mode**, or **Notification Shield** without even bringing up the main window.
- **Built-in MCP Server (Single Binary)** — `openscreen.exe` includes local Stdio (`openscreen.exe --mcp`) and Streamable HTTP (`http://127.0.0.1:17420/mcp`) MCP support. See [`mcp/README.md`](./mcp/README.md).

---

## Get Started in 30 Seconds

1. **Install & Launch** — Grab the Windows installer (`OpenScreen_0.1.0_x64-setup.exe` or `.msi`) from [GitHub Releases](https://github.com/MegaProfGPN/OpenScreen/releases) (or build from source below). OpenScreen starts **Live** with `OpenScreen Safe Screen` parked quietly in the background.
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

# Run Rust linter & unit tests (39 tests)
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml

# Run live Tauri v2 desktop app in development
npm run tauri dev

# Build production Windows release + NSIS (.exe) & MSI installers
npm run tauri build
```

---

## Tech Stack
- **Core Engine:** Rust, Win32 API (`windows-rs`), DXGI Desktop Duplication, Direct3D 11 Flip-Model SwapChain, Windows UI Automation
- **Desktop Shell:** Tauri v2 (Single-binary app + System Tray + Global Shortcuts + Built-in MCP server)
- **Frontend UI:** React 19, TypeScript, Tailwind CSS v4, Wingo UI, Tabler Icons
