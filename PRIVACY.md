# Privacy Architecture & Guarantees — OpenScreen

OpenScreen dirancang dengan prinsip **offline-first, local-only, fail-closed** untuk melindungi konten sensitif saat screen sharing maupun screen recording di Windows.

## 1. Jaminan Privasi Inti

- **100% Pemrosesan Lokal**: Seluruh capture (WGC, DXGI, GDI), evaluasi aturan, redaksi piksel (`Blur`, `Cover`, `Hide`), dan presentasi D3D11 berjalan sepenuhnya di memori perangkat lokal.
- **Zero Telemetry & Zero Cloud Uploads**: Tidak ada analitik, pelacakan penggunaan, atau pengiriman screenshot/frame ke server eksternal.
- **Tanpa Akun Wajib**: Tidak memerlukan login, token cloud, atau koneksi internet.
- **Zero DLL Injection**: Tidak menyuntikkan DLL ke Discord, Zoom, Google Meet, OBS, atau aplikasi lain. Penonton cukup memilih jendela `OpenScreen Safe Screen`.
- **Self-Invisibility (`WDA_EXCLUDEFROMCAPTURE`)**: Jendela studio kontrol OpenScreen memakai `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (`0x11`) sehingga tetap tajam bagi pengguna namun tidak terekam oleh capture desktop.

## 2. Prinsip Fail-Closed

1. **Panic Blackout Prioritas Tertinggi**: Saat `panic_blackout = true`, jalur render langsung menghasilkan frame hitam pekat (`#000000`) tanpa bergantung pada capture desktop, dan dilindungi `publish_lock` agar frame live/frozen yang sedang in-flight tidak pernah menimpa blackout.
2. **Identitas Tidak Terverifikasi Selalu `Hide`**: Proses yang gagal dibaca (`unknown.exe`, kosong) atau `ApplicationFrameHost.exe` yang belum teridentifikasi tidak pernah diberi izin tampil dan tidak dibuatkan aturan bersama lintas proses.
3. **Show Only (`Allowlist`) Ketat**:
   - Izin aplikasi diperiksa sebelum aturan tab (aturan tab `Blur` tidak pernah menurunkan status `Hide` pada browser yang belum diizinkan).
   - Izin menggunakan identitas proses yang dinormalisasi secara eksak (bukan kecocokan awalan/prefix), dengan pengecualian alias eksplisit `CptHost.exe → zoom` dan `.Root.exe → <stem>`.
4. **Opt-Out Tidak Menyebar**: Mematikan proteksi `Code.exe` di mode `Hide selected` tidak mematikan proteksi otomatis untuk executable lain yang berawalan sama seperti `Code-private.exe`.
5. **Transparansi & Z-Order**: Hanya jendela berlapis (`WS_EX_LAYERED`) dengan `alpha == 255` tanpa `LWA_COLORKEY` yang boleh mengoklusi jendela terproteksi di bawahnya. Alpha `1..=254` dianggap parsial (`is_semi_transparent = true`) dan tidak pernah melubangi mask.
6. **Transisi Aman di Tengah Copy**:
   - Jika tab berpindah dari `Cover`/`Hide` ke `Blur` saat GPU copy berlangsung, mask solid sebelumnya dipertahankan agar piksel lama tidak bocor lewat blur.
   - Perubahan mode redaksi atau reuse PID pada HWND yang sama menandai `protected_transitioned = true`, menunda pembaruan `CleanBackground` dan komposisi jendela bawah.
7. **Tray Close Aman**: Menutup jendela kontrol (`×`) menyembunyikan studio ke System Tray **tanpa mematikan** Live Protection, Freeze Screen, atau Panic Blackout.
8. **Cache Jendela Bawah Terbatas Waktu**: Piksel `PrintWindow` jendela di bawah area `Hide` dikunci dengan `(HWND, PID)`, ditolak saat berumur `≥ 250 ms`, dan dikosongkan segera jika refresh gagal.

## 3. Batasan yang Harus Diketahui Pengguna

- **Bagikan Hanya `OpenScreen Safe Screen`**: Membagikan layar monitor asli (*Screen 1*) di Discord/Zoom/OBS akan melewati pipeline redaksi OpenScreen.
- **`Blur` Bersifat Visual, Bukan Kriptografis**: Untuk informasi sangat sensitif (kata sandi, kunci API, OTP, data keuangan), gunakan **`Cover` (Solid Black)** atau **`Hide`**.
- **Preview `My screen`**: Tab `My screen` di studio memang menampilkan layar lokal tanpa sensor untuk kebutuhan pemantauan pribadi pengguna.
- **MCP Bridge Lokal**: Server HTTP MCP hanya bind ke `127.0.0.1:17420`, menolak header cross-origin (`Origin`, `Sec-Fetch-Site`, `Referer`), memvalidasi `Host`, dan mewajibkan token per-sesi (`%LOCALAPPDATA%/com.openscreen.privacy/bridge.token`). Jangan membagikan isi `bridge.token` ke pihak luar atau log publik.
- **Nama Executable Bukan Tanda Tangan Penerbit**: Pencocokan identitas berbasis nama executable dan judul jendela, bukan verifikasi Authenticode sertifikat kode.
