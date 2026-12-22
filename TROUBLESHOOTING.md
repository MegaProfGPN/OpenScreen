# Troubleshooting — OpenScreen

Panduan pemecahan masalah umum saat menjalankan **OpenScreen** di Windows 10/11.

## 1. Aplikasi konferensi masih menampilkan layar asli / aplikasi privat

- **Penyebab**: Kamu memilih **Screen 1 / Entire Screen** di Discord, Zoom, Google Meet, atau OBS, bukan jendela **OpenScreen Safe Screen**.
- **Solusi**: Hentikan share, lalu pilih **Share Window / Application → `OpenScreen Safe Screen`**.

## 2. `OpenScreen Safe Screen` tampil hitam/blank di Zoom

- **Penyebab**: Zoom versi tertentu memakai `PrintWindow` GDI yang tidak menangkap surface D3D11 Flip-Model atau mengabaikan jendela yang diparkir di luar layar.
- **Solusi**: OpenScreen otomatis mendeteksi proses Zoom dalam ≤ 2 detik, beralih ke renderer `gdi-zoom-compat`, dan memindahkan jendela ke pojok monitor primer (`HWND_BOTTOM`). Jika Zoom dibuka sebelum OpenScreen, klik tombol **Safe Screen** di footer studio untuk menyegarkan jendela.

## 3. Aplikasi tampil dengan label `Hidden · Unidentified` dan switch tidak bisa diklik

- **Penyebab**: Windows tidak mengizinkan OpenScreen membaca nama executable proses tersebut (`unknown.exe`, misalnya proses elevated/administrator saat OpenScreen berjalan non-admin) atau host UWP `ApplicationFrameHost.exe` belum melaporkan identitas aplikasi anaknya.
- **Solusi**: Ini adalah perilaku **fail-closed** yang disengaja agar jendela tak dikenal tidak bocor ke penonton. Jalankan OpenScreen dengan level hak akses yang sesuai jika kamu memang perlu mengonfigurasi aturan khusus untuk aplikasi elevated tersebut.

## 4. Muncul peringatan `Settings not saved` di footer bawah

- **Penyebab**: OpenScreen gagal menulis atau me-rename `settings.json` di `%APPDATA%/com.openscreen.privacy/` (misalnya folder read-only, disk penuh, atau dikunci antivirus/indexer secara persisten).
- **Solusi**:
  1. Periksa ruang disk dan izin tulis pada folder konfigurasi aplikasi.
  2. Cek apakah antivirus memblokir pembuatan file `.tmp` di direktori konfigurasi OpenScreen.
  3. Ubah satu toggle (misalnya Notification Shield) untuk memicu simpan ulang; peringatan akan hilang otomatis setelah penyimpanan berhasil.

## 5. Menekan tombol `×` tidak mematikan proteksi

- **Perilaku v7.0.0**: Menutup jendela studio (`×`) menyembunyikan OpenScreen ke **System Tray** sambil **mempertahankan** mode proteksi aktif (`Live`, `Freeze`, atau `Panic Blackout`) agar layar pribadi tidak mendadak bocor saat stream masih berjalan.
- **Cara berbagi layar polos (Pass-Through)**: Matikan switch **Protection** secara eksplisit di header atau lewat klik kanan ikon System Tray → **Toggle Protection (Live / Pass-Through)**.
- **Cara keluar sepenuhnya**: Klik kanan ikon System Tray → **Quit OpenScreen**.

## 6. Kartu menampilkan `Shortcut unavailable`

- **Penyebab**: Pintasan global (`Ctrl+Shift+P`, `Ctrl+Shift+B`, atau shortcut Freeze kustom) sudah didaftarkan oleh aplikasi Windows lain (misalnya overlay GPU, screen recorder, atau IDE).
- **Solusi**: Gunakan switch manual pada kartu studio, atau untuk Freeze klik tombol shortcut lalu rekam kombinasi tombol lain yang belum terpakai.

## 7. Masalah koneksi MCP (`openscreen.exe --mcp` atau `127.0.0.1:17420`)

- **Stdio (`--mcp`)**: Pastikan path `openscreen.exe` pada konfigurasi MCP cocok dengan lokasi instalasi (`C:/Program Files/OpenScreen/openscreen.exe` untuk MSI atau `%LOCALAPPDATA%/OpenScreen/openscreen.exe` untuk NSIS).
- **HTTP (`127.0.0.1:17420/mcp`)**: Pastikan GUI OpenScreen sedang berjalan dan header `Authorization: Bearer <token>` memakai token terbaru dari `%LOCALAPPDATA%/com.openscreen.privacy/bridge.token`. Request dari browser web (memiliki header `Origin` / `Referer` / `Sec-Fetch-Site`) sengaja ditolak (`403 Forbidden`) untuk mencegah CSRF/DNS rebinding.

## 8. Setelah ubah DPI, rotasi monitor, atau sleep/resume, area mask terasa bergeser

- **Solusi**: Klik tombol **Refresh** di daftar aplikasi atau matikan-nyalakan **Protection** sekali untuk mereset cache `CleanBackground` dan memaksa re-enumerasi geometri monitor primer. Jika memakai multi-monitor, pastikan jendela sensitif berada di monitor primer `(0, 0)` (dukungan penuh multi-monitor dijadwalkan pada P2 di [roadmap.md](roadmap.md)).
