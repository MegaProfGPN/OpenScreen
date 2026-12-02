# OpenScreen — Windows Tauri v2 Toolchain Installer
# Run this script in PowerShell (as Administrator if prompted by Visual Studio Installer).

Write-Host "=== OpenScreen Tauri v2 Windows Setup ===" -ForegroundColor Cyan

Write-Host "`n[1/2] Installing Rustup (Rust compiler + Cargo)..." -ForegroundColor Yellow
winget install --id Rustlang.Rustup -e --source winget --accept-package-agreements --accept-source-agreements

Write-Host "`n[2/2] Installing Visual Studio 2022 C++ Build Tools (MSVC + Windows SDK)..." -ForegroundColor Yellow
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --source winget `
  --accept-package-agreements --accept-source-agreements `
  --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"

Write-Host "`nDone! Restart your terminal, then run:" -ForegroundColor Green
Write-Host "  npm run tauri dev     # Run live desktop app"
Write-Host "  npm run tauri build   # Build Windows .exe / .msi installer"
Write-Host "  cargo test --manifest-path src-tauri/Cargo.toml"
