#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Unified single binary:
    // - `openscreen.exe --mcp` -> runs MCP JSON-RPC 2.0 stdio server for Antigravity
    // - `openscreen.exe`       -> single-instance check + C05 desktop flyout GUI + HTTP MCP
    if std::env::args().any(|arg| arg == "--mcp") {
        openscreen_lib::mcp_server::run_stdio_server();
        return;
    }

    if openscreen_lib::mcp_server::try_focus_existing_instance() {
        return;
    }

    openscreen_lib::run()
}
