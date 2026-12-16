# OpenScreen Built-in MCP Server for Antigravity

OpenScreen ships as **one unified Windows executable (`openscreen.exe`)** with an integrated MCP server supporting **both** Antigravity transports:

1. **Stdio (Recommended — works even when GUI is closed):** `openscreen.exe --mcp`
2. **Streamable HTTP (when GUI is running):** `http://127.0.0.1:17420/mcp`

## Connect to Antigravity

1. Open **OpenScreen** and click **Copy MCP** inside the flyout — OpenScreen automatically generates the JSON config with your exact local `openscreen.exe` path:

```json
{
  "mcpServers": {
    "openscreen": {
      "command": "C:/Program Files/OpenScreen/openscreen.exe",
      "args": ["--mcp"]
    }
  }
}
```

*(Install paths: MSI installs to `C:/Program Files/OpenScreen/openscreen.exe`; NSIS per-user installs to `%LOCALAPPDATA%/OpenScreen/openscreen.exe`. Use **Copy MCP** inside OpenScreen to auto-fill your exact path.)*

*(Alternative Streamable HTTP while `openscreen.exe` is open: `"openscreen": { "url": "http://127.0.0.1:17420/mcp", "headers": { "Authorization": "Bearer <token-from-%LOCALAPPDATA%/com.openscreen.privacy/bridge.token>" } }`)*

2. Paste into Antigravity **Additional Options (...) → MCP Servers → Manage MCP Servers → View raw config** (`~/.gemini/config/mcp_config.json`), save, and click **Refresh**.

## 11 Integrated MCP Tools
`openscreen_launch`, `openscreen_status`, `openscreen_list_detected_apps`, `openscreen_set_app_rule`, `openscreen_set_capture_bypass`, `openscreen_set_freeze_enabled`, `openscreen_set_screen_freeze`, `openscreen_set_freeze_shortcut`, `openscreen_set_panic_blackout`, `openscreen_set_safe_screen`, `openscreen_set_live`.
