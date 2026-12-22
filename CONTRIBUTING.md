# Contributing to OpenScreen

Thank you for your interest in contributing to **OpenScreen**. All contributions must preserve the project's core privacy guarantees: **offline-first, local-only processing, zero telemetry, zero DLL injection, and fail-closed privacy logic**.

## Development Workflow

1. Fork the repository or create a feature branch from `main`.
2. Follow **TDD (Red → Green → Refactor)** for any change affecting privacy logic, capture/rendering, state transitions, persistence, or IPC/MCP bridges:
   - Write a failing regression test first in `src-tauri/src/capture/review_tests.rs`, `src-tauri/src/win32_apps/tests.rs`, `src-tauri/src/persistence.rs`, `src-tauri/src/lib.rs`, or `tests/openscreen-review.test.mjs`.
   - Implement the minimal, clean fix.
   - Verify rule-matching parity between Rust (`src-tauri/src/models.rs`, `src-tauri/src/capture/pipeline.rs`) and TypeScript (`src/lib/openscreen-bridge.ts`).
3. Write all source code and code comments in English.
4. For UI changes, use the existing Wingo UI / Tailwind CSS v4 components and register icons in `src/components/TablerIcon.tsx` (`@tabler/icons-react`).

## Required Pre-PR Verification Gates

Run all commands below from the repository root on Windows and ensure every command exits with code `0`:

```powershell
npm.cmd ci
node --test tests/openscreen-review.test.mjs
npm.cmd run lint
npm.cmd run build
cargo fmt --manifest-path src-tauri/Cargo.toml --all --check
cargo test --locked --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
git diff --check
```

## Privacy & Testing Policy

- Always use **synthetic fixtures** (synthetic BGRA pixel buffers and dummy window titles such as `"Private"` or `"Notes"`) in unit tests, screenshots, and bug reports.
- **Never** include real screen captures, personal document titles, or the contents of `%LOCALAPPDATA%/com.openscreen.privacy/bridge.token` in commits, issues, or pull requests.
- For manual verification on a physical monitor, follow scenarios `M1`–`M10` in [test-plan.md](test-plan.md).
