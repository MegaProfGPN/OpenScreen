# Performance Engineering — OpenScreen

Dokumen ini menjelaskan desain kinerja pipeline capture, redaksi, dan preview pada **OpenScreen v7.0.1** serta batasan pengukuran saat ini.

## 1. Optimasi Jalur Panas (*Hot Path*)

| Tahap | Teknik Implementasi | File |
|---|---|---|
| **Desktop Acquisition** | Event-driven **Windows Graphics Capture (WGC)** pada iGPU (`DXGI_GPU_PREFERENCE_MINIMUM_POWER`) dengan fallback **DXGI Desktop Duplication** dan **GDI DIBSection**. | `capture/wgc.rs`, `capture/dxgi.rs`, `capture/mod.rs` |
| **GPU Scaling** | Hardware `ID3D11VideoProcessor` downscaling di VRAM hanya saat monitor > `1920px` (mis. `2560×1600 → 1920×1200`), dan 1:1 lossless copy pada monitor Full HD `1920px`. | `capture/gpu_downscaler.rs`, `capture/mod.rs` |
| **Zero-Stall Readback** | Double-buffered staging ring (`queue_readback`) pada mode streaming; menghindari GPU/CPU sync stall setiap frame. | `capture/mod.rs`, `capture/wgc.rs`, `capture/dxgi.rs` |
| **Idle Skipping** | Ketika piksel desktop, kursor, dan `scene_gen` tidak berubah (dan heartbeat 350 ms belum jatuh tempo), siklus dilewati untuk CPU idle rendah. | `capture/wgc.rs`, `capture/dxgi.rs`, `state.rs` |
| **Native BGRA End-to-End** | Seluruh pipeline mempertahankan format BGRA tanpa konversi BGRA↔RGBA pada jalur Safe Screen. | `capture/pipeline.rs`, `redactor.rs`, `safe_screen_window/d3d11.rs` |
| **4× Pyramid Box Blur** | Untuk jendela `>= 48×48` dengan `radius >= 6`, downsample 4× (16× lebih sedikit piksel), 2-pass sliding window fixed-point (tanpa pembagian integer di inner loop), dan bilinear upsample menggunakan `thread_local!` scratch buffer. | `redactor.rs` |
| **Throttled CleanBackground** | Pembaruan piksel latar di luar area terproteksi di-throttle 4 Hz (250 ms saat semua piksel sudah diketahui, 80 ms saat belum penuh) dan ditunda selama `protected_transitioned`. | `redactor.rs`, `capture/pipeline.rs` |
| **Async Taskbar UIA Cache** | Enumerasi tombol taskbar via Windows UI Automation dijalankan di background thread (TTL 2000 ms) dengan guard panic backoff agar tidak memblokir capture loop. | `capture/taskbar.rs` |
| **Async Lower-Window Cache** | `PrintWindow` jendela di bawah mode `Hide` di-cache per `(HWND, PID)` di background thread dengan batas kesegaran ketat `< 250 ms`. | `capture/gdi.rs` |
| **Zero-Base64 Binary Preview** | `capture_safe_frame_binary` memakai 2×2 bilinear downscaler (JPEG quality 86, hingga `1920px` saat diperbesar), mengembalikan `0` byte saat `lastSeq` sama, `bitmap.close()` segera setelah draw, dan vblank-locked `requestAnimationFrame` (60–120 FPS fokus / 30 FPS unfocused). | `commands.rs`, `capture/encode.rs`, `src/components/PipMiniMonitor.tsx` |
| **High-Res Pacing** | `HighResSleepTimer` memakai `CreateWaitableTimerExW(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION)` untuk target 8,333 ms (120 FPS) tanpa mengubah resolusi timer sistem global (`timeBeginPeriod`). | `safe_screen_window/lifecycle.rs` |
| **D3D11 Flip-Model Presenter** | 3-slot staging ring + 3 backbuffer `DXGI_SWAP_EFFECT_FLIP_DISCARD` + `DXGI_PRESENT_ALLOW_TEARING` pada adapter display primer. | `safe_screen_window/d3d11.rs` |

## 2. Peluang Optimasi Berikutnya

1. **Frontend Bundle Splitting**: Bundle JS utama saat ini ~599 kB (~189 kB gzip) sehingga Vite memunculkan warning chunk > 500 kB. Pemisahan ikon atau lazy-loading subkomponen dapat menurunkan ukuran chunk awal.
2. **Perbandingan Identitas di Heartbeat**: `capture_identities` dan `merge_heartbeat_paired_apps` membandingkan struct `DetectedApp` penuh (`Vec::contains`, O(n²)). Pada desktop dengan jumlah jendela normal (< 30) biayanya sangat kecil, namun bisa diindeks dengan `HashSet` jika diuji pada puluhan jendela simultan.
3. **Deduplikasi Fast-Refresh Warnings**: 11 warning `react(only-export-components)` di `src/components/ui/field.tsx` dan `src/lib/ui-config.tsx` hanya berdampak pada HMR dev, bukan performa produksi.

## 3. Status Benchmark

- Benchmark unit CPU `capture::tests::bench_pipeline_stages` tersedia di `src-tauri/src/capture/tests.rs` (ditandai `#[ignore]` untuk run normal).
- **Catatan jujur**: Audit v7.0.0 ini **belum** menjalankan pengukuran FPS aktual, latensi p95, konsumsi VRAM, atau perekaman streaming langsung pada monitor fisik / OBS / Discord / Zoom. Klaim performa perangkat keras harus diverifikasi sesuai [test-plan.md](test-plan.md).
