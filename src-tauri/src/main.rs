#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Unified single binary:
    // - `openscreen.exe --mcp` -> runs MCP JSON-RPC 2.0 stdio server for Antigravity
    // - `openscreen.exe`       -> runs the C05 desktop flyout GUI + built-in HTTP MCP at 127.0.0.1:17420/mcp
    if std::env::args().any(|arg| arg == "--mcp") {
        openscreen_lib::mcp_server::run_stdio_server();
        return;
    }

    openscreen_lib::run()
}
