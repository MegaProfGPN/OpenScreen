# Arsitektur OpenScreen v7.0.0

Dokumen ini menjelaskan arsitektur aktual aplikasi desktop Windows **OpenScreen v7.0.0** berdasarkan source code di `src/` dan `src-tauri/src/`. Untuk temuan audit dan perbaikan lihat [audit.md](audit.md), untuk verifikasi lihat [test-plan.md](test-plan.md), dan untuk prioritas berikutnya lihat [roadmap.md](roadmap.md).

## 1. Prinsip Arsitektur

- **Offline-first & 100% lokal**: Tidak ada upload frame, tidak ada telemetri, tidak ada akun wajib, dan tidak ada injeksi DLL ke aplikasi konferensi.
- **Satu biner terpadu (`openscreen.exe`)**: Berjalan sebagai GUI Tauri v2 + native Win32 Safe Screen window + server MCP lokal (`--mcp` stdio dan `127.0.0.1:17420` Streamable HTTP).
- **Model berbagi**: Pengguna membagikan jendela **OpenScreen Safe Screen** pada Discord, Zoom, Google Meet, atau OBS. Preview `My screen` di studio hanya untuk pemantauan lokal pengguna.

## 2. Diagram Arsitektur Sistem

```mermaid
flowchart TB
  subgraph FE["Frontend · React 19 + TypeScript (src/)"]
    UI["App.tsx + StudioHeader + StudioFooter"]
    MON["MonitorPanel.tsx + PipMiniMonitor.tsx"]
    RULES["AppRulesList.tsx"]
    HOOK["use-openscreen-state.ts + openscreen-bridge.ts"]
    UI --> MON
    UI --> RULES
    UI --> HOOK
    MON --> HOOK
  end

  subgraph BE["Backend · Rust + Tauri v2 (src-tauri/src/)"]
    MAIN["main.rs + lib.rs"]
    CMD["commands.rs (24 IPC Commands)"]
    TRAY["tray.rs + shortcuts.rs"]
    STATE["state.rs (AppState + Locks + scene_gen)"]
    PERSIST["persistence.rs (Atomic settings.json)"]
    MODELS["models.rs (Normalization + Matching)"]
    WIN32["win32_apps/ (enumerate · affinity · taskbar · wallpaper)"]
    CAP["capture/ (wgc · dxgi · gdi · gpu_downscaler · pipeline)"]
    RED["redactor.rs (Blur · Cover · Hide · CleanBackground)"]
    SAFE["safe_screen_window/ (d3d11 · lifecycle · wndproc)"]

    MAIN --> CMD
    MAIN --> TRAY
    CMD --> STATE
    TRAY --> STATE
    STATE --> PERSIST
    STATE --> MODELS
    STATE --> WIN32
    STATE --> CAP
    CAP --> RED
    CAP --> WIN32
    STATE --> SAFE
  end

  subgraph MCP["Built-in Local MCP"]
    STDIO["mcp_server.rs (--mcp Stdio)"]
    HTTP["mcp_bridge.rs (127.0.0.1:17420 + Token Auth)"]
    STDIO <--> HTTP
    HTTP <--> STATE
  end

  HOOK <-->|"Tauri IPC + Events"| CMD
  SAFE -->|"Share Window"| EXT["Discord / Zoom / Meet / OBS"]
```

## 3. Pipeline Capture dan Rendering

```mermaid
flowchart LR
  START["Producer Tick (lifecycle.rs)"] --> BO{"panic_blackout?"}
  BO -->|Ya| BLK["Solid Black 1280x720 + publish_lock"]
  BO -->|Tidak| FRZ{"live & screen_frozen?"}
  FRZ -->|Ya| CLK["refresh_frozen_frame_with_dirty (clock.rs)"]
  FRZ -->|Tidak| WGC["1. WGC (wgc.rs + GPU Downscaler)"]
  WGC -->|"Unavailable / Error"| DXGI["2. DXGI Duplication (dxgi.rs + Rotation)"]
  DXGI -->|"Unavailable / Error"| GDI["3. GDI DIBSection (gdi.rs)"]
  WGC -->|RawDesktopFrame| PAIR["Paired Snapshots (pre_apps, post_apps)"]
  DXGI -->|RawDesktopFrame| PAIR
  GDI -->|RawDesktopFrame| PAIR
  PAIR --> AUTO["auto_protect_detected_apps + capture_identities"]
  AUTO --> BRACKET["merge_bracketed_apps_with_strategy"]
  BRACKET --> ZORD["Z-Order Occlusion & Visible Rects"]
  ZORD --> REDACT["redactor.rs (Blur / Cover / Hide + Taskbar + Cursor)"]
  REDACT --> PUB{"Validasi scene_gen, live, freeze, blackout"}
  PUB -->|Valid| PUSH["push_frame_shared -> D3D11 Flip-Model / GDI Zoom Compat"]
  PUB -->|Stale| DROP["Drop Frame"]
  BLK --> PUSH
  CLK --> PUSH
```

### Rincian Tahap Capture

1. **Prioritas backend (`capture/mod.rs`)**: Mencoba **Windows Graphics Capture (`wgc.rs`)** pada iGPU (`DXGI_GPU_PREFERENCE_MINIMUM_POWER`) terlebih dahulu, lalu **DXGI Desktop Duplication (`dxgi.rs`)** khusus monitor utama `(0, 0)` dengan dukungan rotasi `0/90/180/270°`, lalu **GDI DIBSection (`gdi.rs`)** sebagai fallback terakhir.
2. **Double-buffered staging ring (`queue_readback`)**: Pada mode streaming (`skip_if_unchanged = true`), copy ke slot tulis dan baca slot sebelumnya agar CPU tidak stall menunggu GPU; pada Freeze/sinkron membaca slot yang sama secara langsung.
3. **Bracketing snapshot (`pre`, `post`)**: Setiap slot menyimpan pasangan daftar jendela sebelum dan sesudah `CopyResource`. Pada heartbeat tanpa frame GPU baru, `merge_heartbeat_paired_apps` mempertahankan `post` milik piksel lama secara utuh dan menambahkan perubahan identitas (`DetectedApp` penuh) ke `pre`.
4. **Komposisi jendela bawah (`capture/gdi.rs`)**: Saat mode `Hide` menyingkap jendela publik di bawah jendela tersembunyi, `composite_window_into_clip_bgra` mengindeks cache berdasarkan `(HWND, PID)`, menolak data berumur `≥ 250 ms`, dan mengosongkan buffer jika refresh gagal.
5. **Presentasi (`safe_screen_window/`)**: Menggunakan `D3D11Presenter` (3 staging buffer + `DXGI_SWAP_EFFECT_FLIP_DISCARD` + `ALLOW_TEARING`) secara default, dan beralih mulus ke `gdi-zoom-compat` (`WM_PAINT`/`WM_PRINT`/`WM_PRINTCLIENT`) saat Zoom terdeteksi atau perangkat D3D11 hilang.

## 4. Alur Keputusan Privasi

```mermaid
flowchart TD
  IN["DetectedApp (enumerate.rs)"] --> MIN{"is_minimized atau rect tidak valid?"}
  MIN -->|Ya| NONE1["None (tanpa mask)"]
  MIN -->|Tidak| TOAST{"is_windows_notification_toast?"}
  TOAST -->|Ya| TMODE{"hide_notifications?"}
  TMODE -->|Ya| HIDE1["Hide"]
  TMODE -->|Tidak| NONE2["None"]
  TOAST -->|Tidak| UNRES{"unresolved_host? (unknown.exe / kosong / UWP belum ter-resolve)"}
  UNRES -->|Ya| HIDE2["Hide (fail-closed, tanpa shared rule)"]
  UNRES -->|Tidak| STRAT{"strategy == Allowlist (Show only)?"}
  STRAT -->|Ya| ALLOW{"matches_allowlisted_app? (exact_process_target / exact UWP display_name)"}
  ALLOW -->|Tidak| HIDE3["Hide (tolak seluruh jendela sebelum tab rule)"]
  ALLOW -->|Ya| TAB1{"Ada Tab rule cocok?"}
  TAB1 -->|Ya| TMODE1["Mode Tab (Blur / Cover / Hide)"]
  TAB1 -->|Tidak| NONE3["None (Visible)"]
  STRAT -->|Tidak / Blacklist| TAB2{"Ada Tab rule cocok?"}
  TAB2 -->|Ya| TMODE2["Mode Tab (Blur / Cover / Hide)"]
  TAB2 -->|Tidak| APP{"Ada App rule aktif cocok?"}
  APP -->|Ya| AMODE["Mode App (Blur / Cover / Hide)"]
  APP -->|Tidak| NONE4["None (Visible)"]
```

### Aturan Konsistensi Kritis

- **Alpha Transparency (`win32_apps/mod.rs`, `enumerate.rs`)**: `layered_alpha(0)` = `Invisible`, `1..=254` = `Partial` (`is_semi_transparent = true`, tidak pernah melubangi mask), hanya `255` tanpa `LWA_COLORKEY` = `Opaque`.
- **Mid-Copy Downgrade Guard (`capture/pipeline.rs`)**: Jika tab berpindah dari `Cover`/`Hide` ke `Blur` di tengah copy, mask solid `pre` tetap dipertahankan di depan. Perubahan mode redaksi atau reuse PID pada HWND sama memicu `protected_transitioned = true` / `protected_appeared_mid_capture = true`.
- **Kesetaraan UI (`src/lib/openscreen-bridge.ts`)**: `resolveEffectiveAudienceModeForApp` dan `findAllMatchingRulesForApp` menyamakan aturan `isUnresolvedHost`, `canGrantVisibility`, opt-out exact process, dan title-fallback guard dengan Rust.

## 5. Siklus Hidup Aplikasi

```mermaid
flowchart TD
  BOOT["main.rs: Cek --mcp atau focus existing instance"] --> SETUP["lib.rs setup(): Muat settings.json + normalisasi aturan"]
  SETUP --> OPENSS["Buka OpenScreen Safe Screen di background"]
  OPENSS --> TRAY["Inisialisasi System Tray + Global Shortcuts (Ctrl+Shift+P/B/Freeze) + MCP Bridge"]
  TRAY --> RUN["Running (Live = true)"]
  RUN -->|"Tombol × (CloseRequested)"| HIDETRAY["Sembunyikan main window ke Tray (pertahankan Live / Freeze / Blackout)"]
  HIDETRAY -->|"Klik Tray / Open / FocusMain"| RESTORE["Tampilkan main window + resume_from_tray (Live = true, pertahankan Freeze/Blackout)"]
  RESTORE --> RUN
  RUN -->|"Minimize"| MINWIN["Minimize main window (proteksi tetap aktif)"]
  RUN -->|"Tray Quit / Destroyed"| QUIT["quitting = true -> tutup Safe Screen -> exit(0)"]
```

## 6. Diagram Transisi State Output

```mermaid
stateDiagram-v2
  [*] --> Live: Startup (settings dimuat)
  Live --> Frozen: Freeze keybind / Toggle Freeze
  Frozen --> Live: Unfreeze keybind / Disarm Freeze
  Live --> PassThrough: Matikan Protection (set_live false)
  Frozen --> PassThrough: Matikan Protection (otomatis unfreeze)
  PassThrough --> Live: Nyalakan Protection / Buka dari Tray
  Live --> PanicBlackout: Ctrl+Shift+P / Toggle Blackout
  Frozen --> PanicBlackout: Ctrl+Shift+P (Freeze tetap tersimpan)
  PassThrough --> PanicBlackout: Ctrl+Shift+P
  PanicBlackout --> Live: Matikan Blackout (jika live & tidak frozen)
  PanicBlackout --> Frozen: Matikan Blackout (jika live & frozen)
  PanicBlackout --> PassThrough: Matikan Blackout (jika !live)
```

## 7. Komunikasi IPC & MCP

```mermaid
sequenceDiagram
  participant UI as React UI (use-openscreen-state / PipMiniMonitor)
  participant IPC as Tauri IPC (commands.rs)
  participant STATE as AppState (state.rs)
  participant DISK as settings.json (persistence.rs)
  participant SAFE as Safe Screen Thread (lifecycle.rs)

  UI->>IPC: invoke("set_rule_mode" / "toggle_rule" / "set_strategy")
  IPC->>STATE: Mutasi rules/strategy + invalidate_frame_caches() (bump scene_gen)
  STATE->>DISK: save_settings_with_lock (atomic tmp + retry rename)
  alt Gagal simpan ke disk
    DISK-->>STATE: Err(msg) -> last_persist_error = Some(msg)
    STATE-->>UI: emit("openscreen://state-changed") -> Banner "Settings not saved"
  else Sukses simpan
    DISK-->>STATE: Ok(()) -> last_persist_error = None
  end
  IPC-->>UI: Return updated state (divalidasi dengan snapshotEpochRef)
  SAFE->>STATE: render_native_safe_screen_frame (cek scene_gen + publish_lock)
  UI->>IPC: invoke("capture_safe_frame_binary", lastSeq)
  IPC-->>UI: 0 bytes (unchanged) atau [12B header + raw JPEG]
```

## 8. Sinkronisasi Lock & Persistensi

- **Urutan lock konsisten**: Jalur yang membutuhkan kedua lock selalu mengambil `freeze_transition_lock` terlebih dahulu lalu `publish_lock` (`shortcuts.rs`, `state.rs::set_live_inner`) untuk mencegah deadlock AB-BA.
- **Anti-race publikasi**: `render_native_safe_screen_frame` memverifikasi `scene_gen`, `live`, `screen_frozen`, dan `panic_blackout` di bawah `publish_lock` sebelum memperbarui `latest_audience_raw` dan `SafeScreenHandle::push_frame_shared`.
- **Persistensi atomik (`persistence.rs`)**: `save_settings_with_lock` memegang `SAVE_LOCK` sebelum membaca snapshot `AppState`, menulis ke file `.tmp` unik per PID/sequence, dan mencoba atomic rename hingga 3 kali. Jika tetap gagal, error dicatat ke `AppState.last_persist_error`, disertakan dalam `EngineSnapshot.persistError`, dan ditampilkan di `StudioFooter`.
