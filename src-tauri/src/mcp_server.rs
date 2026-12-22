use crate::mcp_bridge::{parse_mcp_tool_command, read_bridge_token, BRIDGE_ADDR};
use crate::win32_apps::{enumerate_detected_apps, is_windows_notification_toast};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const PROTOCOL_VERSION: &str = "2024-11-05";
pub const SERVER_NAME: &str = "openscreen";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_BRIDGE_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_STDIO_LINE_BYTES: usize = 1_048_576;

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
}

pub fn tool_definitions() -> Value {
    json!({
        "tools": [
            {
                "name": "openscreen_launch",
                "description": "Launch the OpenScreen desktop app if it is not already running (or focus it and resume live protection if hidden to tray in pass-through mode).",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_status",
                "description": "Get live OpenScreen status: redaction live state, capture bypass (WDA_EXCLUDEFROMCAPTURE), Panic Blackout, Safe Screen window status, and all active rules.",
                "annotations": {
                    "readOnlyHint": true,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_list_detected_apps",
                "description": "List all visible desktop applications and browser windows currently open on this Windows device (WhatsApp, YouTube tabs, Discord, VS Code, etc.).",
                "annotations": {
                    "readOnlyHint": true,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_set_app_rule",
                "description": "Protect or unprotect a specific app or browser tab in OpenScreen using Blur, Cover, or Hide mode. In Allowlist (Show only) mode, enabled=true hides the app (allowlisted=false). Setting enabled=false on a Tab rule removes it.",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "target": {
                            "type": "string",
                            "minLength": 1,
                            "description": "App or tab keyword to protect, e.g. 'whatsapp', 'youtube', 'discord', 'telegram', 'chrome'."
                        },
                        "mode": {
                            "type": "string",
                            "enum": ["blur", "cover", "hide"],
                            "description": "Redaction mode shown to the audience on Safe Screen."
                        },
                        "enabled": {
                            "type": "boolean",
                            "description": "True to activate protection, false to disable it."
                        },
                        "match_type": {
                            "type": "string",
                            "enum": ["process", "title"],
                            "description": "Optional matching strategy when creating a new rule: 'process' for desktop apps or 'title' for browser tabs."
                        }
                    },
                    "required": ["target", "mode", "enabled"],
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_set_capture_bypass",
                "description": "Enable or disable WDA_EXCLUDEFROMCAPTURE on the OpenScreen flyout so only the local user sees OpenScreen during recording or screen sharing.",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "enabled": {
                            "type": "boolean",
                            "description": "True to hide OpenScreen from Zoom, OBS, Discord, and Windows screen capture."
                        }
                    },
                    "required": ["enabled"],
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_set_freeze_enabled",
                "description": "Arm or disarm the Freeze Safe Screen & cursor keybind feature in Windows (when ON, pressing the custom keybind toggles frozen/live without turning this switch off).",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "enabled": {
                            "type": "boolean",
                            "description": "True to arm the Freeze keybind in Windows, false to disable it."
                        }
                    },
                    "required": ["enabled"],
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_set_screen_freeze",
                "description": "Freeze or unfreeze the Safe Screen audience view (including the mouse cursor position) while the local user continues moving their mouse and using apps freely.",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "frozen": {
                            "type": "boolean",
                            "description": "True to freeze Safe Screen + cursor for the audience, false to resume live stream."
                        }
                    },
                    "required": ["frozen"],
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_set_freeze_shortcut",
                "description": "Configure the custom global Windows keybind used to toggle Safe Screen + cursor freeze (e.g. 'Ctrl+Shift+F', 'Alt+F9', 'F8').",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "shortcut": {
                            "type": "string",
                            "minLength": 1,
                            "description": "Keybind combination such as 'Ctrl+Shift+F', 'Alt+Z', or 'F8'."
                        }
                    },
                    "required": ["shortcut"],
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_set_panic_blackout",
                "description": "Instantly black out or uncover the Safe Screen audience feed.",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "enabled": {
                            "type": "boolean",
                            "description": "True to black out Safe Screen immediately, false to resume."
                        }
                    },
                    "required": ["enabled"],
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_set_safe_screen",
                "description": "Open or close the shareable 'OpenScreen Safe Screen' mirror window used for Share Window in Zoom, Discord, Google Meet, or OBS.",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "open": {
                            "type": "boolean",
                            "description": "True to open/focus Safe Screen window, false to close it."
                        }
                    },
                    "required": ["open"],
                    "additionalProperties": false
                }
            },
            {
                "name": "openscreen_set_live",
                "description": "Start or pause the live OpenScreen privacy redaction engine.",
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "live": {
                            "type": "boolean",
                            "description": "True to keep redaction active, false to pause."
                        }
                    },
                    "required": ["live"],
                    "additionalProperties": false
                }
            }
        ]
    })
}

pub fn tool_ok(data: Value) -> Value {
    let text = serde_json::to_string_pretty(&data).unwrap_or_else(|_| data.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

pub fn tool_err(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}

/// Core JSON-RPC 2.0 router shared by BOTH `openscreen.exe --mcp` (stdio)
/// and `POST http://127.0.0.1:17420/mcp` (Streamable HTTP inside the live GUI app).
pub fn handle_jsonrpc_with<F>(line: &str, mut exec_tool: F) -> Option<JsonRpcResponse>
where
    F: FnMut(&str, &Value) -> Result<Value, String>,
{
    let raw_val: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            return Some(JsonRpcResponse {
                jsonrpc: "2.0",
                id: Value::Null,
                result: None,
                error: Some(JsonRpcError {
                    code: -32700,
                    message: format!("Parse error: {err}"),
                }),
            });
        }
    };

    let Some(obj) = raw_val.as_object() else {
        return Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id: Value::Null,
            result: None,
            error: Some(JsonRpcError {
                code: -32600,
                message: "Invalid Request: expected JSON object".into(),
            }),
        });
    };

    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        let id = obj
            .get("id")
            .filter(|v| v.is_string() || v.is_number() || v.is_null())
            .cloned()
            .unwrap_or(Value::Null);
        return Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code: -32600,
                message: "Invalid Request: 'jsonrpc' must be '2.0'".into(),
            }),
        });
    }

    // Per JSON-RPC 2.0: absence of `id` indicates a notification (no response);
    // explicit `"id": null` is a request and MUST receive a response with `"id": null`.
    let id = match obj.get("id") {
        Some(v) if v.is_string() || v.is_number() || v.is_null() => v.clone(),
        Some(_) => {
            return Some(JsonRpcResponse {
                jsonrpc: "2.0",
                id: Value::Null,
                result: None,
                error: Some(JsonRpcError {
                    code: -32600,
                    message: "Invalid Request: 'id' must be a string, number, or null".into(),
                }),
            });
        }
        None => return None,
    };

    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code: -32600,
                message: "Invalid Request: missing string 'method'".into(),
            }),
        });
    };
    let params = match obj.get("params") {
        None => json!({}),
        Some(p) if p.is_object() => p.clone(),
        Some(_) => {
            return Some(JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32602,
                    message: "Invalid params: expected JSON object".into(),
                }),
            });
        }
    };

    match method {
        "initialize" => Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION
                }
            })),
            error: None,
        }),
        "ping" => Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(json!({})),
            error: None,
        }),
        "tools/list" => Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(tool_definitions()),
            error: None,
        }),
        "tools/call" => {
            let Some(name) = params
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(JsonRpcResponse {
                    jsonrpc: "2.0",
                    id,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32602,
                        message: "Invalid params: 'name' must be a non-empty string".into(),
                    }),
                });
            };
            let args = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return Some(JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: "Invalid params: 'arguments' must be a JSON object".into(),
                        }),
                    });
                }
            };
            let tool_result = match exec_tool(name, &args) {
                Ok(val) => tool_ok(val),
                Err(msg) => tool_err(msg),
            };
            Some(JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(tool_result),
                error: None,
            })
        }
        method => Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code: -32601,
                message: format!("Method not found: {method}"),
            }),
        }),
    }
}

enum BridgeCallError {
    NotRunning(String),
    Failed(String),
}

impl BridgeCallError {
    fn into_message(self) -> String {
        match self {
            Self::NotRunning(msg) | Self::Failed(msg) => msg,
        }
    }
}

fn read_stream_to_string_limited<R: Read>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<String, String> {
    let mut buf = Vec::new();
    reader
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() > max_bytes {
        return Err(format!(
            "OpenScreen bridge response exceeded {max_bytes} byte limit"
        ));
    }
    String::from_utf8(buf).map_err(|e| format!("Invalid UTF-8 from OpenScreen bridge: {e}"))
}

#[derive(Debug)]
enum StdioReadError {
    TooLong,
    InvalidUtf8(String),
    Io,
}

fn read_stdio_line_limited<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, StdioReadError> {
    let mut buf = Vec::new();
    let mut limited = reader.by_ref().take((max_bytes + 1) as u64);
    let n = limited
        .read_until(b'\n', &mut buf)
        .map_err(|_| StdioReadError::Io)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes && !buf.ends_with(b"\n") {
        // Drain the rest of the oversized line so subsequent JSON-RPC frames remain aligned.
        let mut discard = Vec::new();
        loop {
            discard.clear();
            let drained = reader
                .by_ref()
                .take(4096)
                .read_until(b'\n', &mut discard)
                .map_err(|_| StdioReadError::Io)?;
            if drained == 0 || discard.ends_with(b"\n") {
                break;
            }
        }
        return Err(StdioReadError::TooLong);
    }
    if buf.len() > max_bytes {
        return Err(StdioReadError::TooLong);
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| StdioReadError::InvalidUtf8(e.to_string()))
}

fn call_local_gui_bridge(payload: Value) -> Result<Value, BridgeCallError> {
    let body =
        serde_json::to_string(&payload).map_err(|e| BridgeCallError::Failed(e.to_string()))?;
    let mut stream = TcpStream::connect_timeout(
        &BRIDGE_ADDR
            .parse()
            .map_err(|e: std::net::AddrParseError| BridgeCallError::Failed(e.to_string()))?,
        Duration::from_millis(600),
    )
    .map_err(|_| {
        BridgeCallError::NotRunning(
            "OpenScreen GUI is not running. Call `openscreen_launch` first or open openscreen.exe."
                .to_string(),
        )
    })?;

    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let token_header = read_bridge_token()
        .map(|t| format!("X-OpenScreen-Token: {t}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "POST /command HTTP/1.1\r\nHost: {BRIDGE_ADDR}\r\n{token_header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| BridgeCallError::Failed(e.to_string()))?;
    stream
        .flush()
        .map_err(|e| BridgeCallError::Failed(e.to_string()))?;

    let raw = read_stream_to_string_limited(&mut stream, MAX_BRIDGE_RESPONSE_BYTES)
        .map_err(BridgeCallError::Failed)?;
    let json_body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&raw);

    let parsed: Value = serde_json::from_str(json_body).map_err(|e| {
        BridgeCallError::Failed(format!("Invalid response from OpenScreen bridge: {e}"))
    })?;

    if parsed.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(parsed.get("data").cloned().unwrap_or(Value::Null))
    } else {
        let msg = parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Unknown OpenScreen bridge error");
        Err(BridgeCallError::Failed(msg.to_string()))
    }
}

fn locate_self_exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

fn launch_gui_instance() -> Result<Value, String> {
    if call_local_gui_bridge(json!({ "action": "focus_main" })).is_ok() {
        let status = call_local_gui_bridge(json!({ "action": "status" })).unwrap_or(Value::Null);
        return Ok(json!({
            "launched": false,
            "alreadyRunning": true,
            "status": status
        }));
    }

    let exe =
        locate_self_exe().ok_or_else(|| "Could not resolve openscreen.exe path".to_string())?;

    // Spawn the SAME binary without `--mcp` and detach stdio completely so the GUI/WebView2
    // process can never write to or hold open the MCP JSON-RPC stdio pipes.
    Command::new(&exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn {}: {e}", exe.display()))?;

    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(status) = call_local_gui_bridge(json!({ "action": "status" })) {
            return Ok(json!({
                "launched": true,
                "alreadyRunning": false,
                "exePath": exe.display().to_string(),
                "status": status
            }));
        }
    }

    Ok(json!({
        "launched": true,
        "exePath": exe.display().to_string(),
        "note": "GUI process spawned; localhost bridge is still starting."
    }))
}

fn execute_stdio_tool(name: &str, args: &Value) -> Result<Value, String> {
    if name == "openscreen_launch" {
        return launch_gui_instance();
    }
    if name == "openscreen_list_detected_apps" {
        return match call_local_gui_bridge(json!({ "action": "list_detected_apps" })) {
            Ok(data) => Ok(data),
            Err(BridgeCallError::NotRunning(_)) => {
                let apps: Vec<_> = enumerate_detected_apps(std::process::id())
                    .into_iter()
                    .filter(|app| {
                        !is_windows_notification_toast(app)
                            && !app.process_name.eq_ignore_ascii_case("openscreen.exe")
                    })
                    .collect();
                Ok(json!({
                    "guiRunning": false,
                    "apps": apps
                }))
            }
            Err(BridgeCallError::Failed(msg)) => Err(msg),
        };
    }

    let cmd = parse_mcp_tool_command(name, args)?;
    let payload = serde_json::to_value(cmd).map_err(|e| e.to_string())?;
    call_local_gui_bridge(payload).map_err(BridgeCallError::into_message)
}

/// If an OpenScreen GUI instance is already listening on localhost, brings it to the foreground
/// and returns `true` so a duplicate process exits cleanly.
pub fn try_focus_existing_instance() -> bool {
    call_local_gui_bridge(json!({ "action": "focus_main" })).is_ok()
}

/// Runs the MCP JSON-RPC 2.0 stdio loop when invoked as `openscreen.exe --mcp`.
pub fn run_stdio_server() {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();

    loop {
        let line = match read_stdio_line_limited(&mut reader, MAX_STDIO_LINE_BYTES) {
            Ok(Some(l)) => l,
            Ok(None) | Err(StdioReadError::Io) => break,
            Err(StdioReadError::TooLong) => {
                let err_resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32600,
                        message: "Invalid Request: JSON-RPC line exceeds 1 MiB limit".into(),
                    }),
                };
                if let Ok(json_line) = serde_json::to_string(&err_resp) {
                    let _ = writeln!(stdout, "{json_line}");
                    let _ = stdout.flush();
                }
                continue;
            }
            Err(StdioReadError::InvalidUtf8(err)) => {
                let err_resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: format!("Parse error: invalid UTF-8 input ({err})"),
                    }),
                };
                if let Ok(json_line) = serde_json::to_string(&err_resp) {
                    let _ = writeln!(stdout, "{json_line}");
                    let _ = stdout.flush();
                }
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_with(trimmed, execute_stdio_tool) {
            if let Ok(serialized) = serde_json::to_string(&resp) {
                let _ = writeln!(stdout, "{serialized}");
                let _ = stdout.flush();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_initialize_handshake_response() {
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        let resp = handle_jsonrpc_with(req, |_, _| Ok(json!({}))).expect("initialize response");
        assert!(resp.error.is_none());
        let res = resp.result.unwrap();
        assert_eq!(res["serverInfo"]["name"], "openscreen");
        assert_eq!(res["protocolVersion"], PROTOCOL_VERSION);
    }

    #[test]
    fn test_tools_list_exposes_all_eleven_tools() {
        let req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;
        let resp = handle_jsonrpc_with(req, |_, _| Ok(json!({}))).expect("tools/list response");
        assert_eq!(resp.result.unwrap()["tools"].as_array().unwrap().len(), 11);
    }

    #[test]
    fn test_notification_returns_none() {
        let req = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert!(handle_jsonrpc_with(req, |_, _| Ok(json!({}))).is_none());
    }

    #[test]
    fn test_explicit_null_id_is_handled_as_request_not_notification() {
        let req = r#"{"jsonrpc":"2.0","id":null,"method":"ping","params":{}}"#;
        let resp = handle_jsonrpc_with(req, |_, _| Ok(json!({}))).expect("null id must respond");
        assert_eq!(resp.id, Value::Null);
        assert!(resp.error.is_none());
    }

    #[test]
    fn test_missing_jsonrpc_without_id_returns_invalid_request() {
        let req = r#"{"method":"ping"}"#;
        let resp =
            handle_jsonrpc_with(req, |_, _| Ok(json!({}))).expect("invalid jsonrpc must respond");
        assert_eq!(resp.id, Value::Null);
        assert_eq!(resp.error.expect("error").code, -32600);
    }

    #[test]
    fn test_privacy_control_tools_declare_destructive_hint() {
        let defs = tool_definitions();
        let tools = defs["tools"].as_array().expect("tools array");
        for sensitive in [
            "openscreen_set_app_rule",
            "openscreen_set_capture_bypass",
            "openscreen_set_freeze_enabled",
            "openscreen_set_screen_freeze",
            "openscreen_set_panic_blackout",
            "openscreen_set_safe_screen",
            "openscreen_set_live",
        ] {
            let tool = tools
                .iter()
                .find(|t| t["name"].as_str() == Some(sensitive))
                .unwrap_or_else(|| panic!("missing tool {sensitive}"));
            assert_eq!(
                tool["annotations"]["destructiveHint"].as_bool(),
                Some(true),
                "{sensitive} can weaken or disable active privacy protection and must declare destructiveHint=true"
            );
        }
    }

    #[test]
    fn test_tools_call_rejects_invalid_name_or_non_object_arguments_with_invalid_params() {
        for bad_req in [
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"   "}}"#,
            r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":123}}"#,
            r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"openscreen_status","arguments":[1,2]}}"#,
            r#"{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"openscreen_status","arguments":"bad"}}"#,
        ] {
            let resp = handle_jsonrpc_with(bad_req, |_, _| Ok(json!({})))
                .expect("invalid tools/call must respond");
            assert_eq!(
                resp.error.as_ref().map(|e| e.code),
                Some(-32602),
                "expected -32602 Invalid params for {bad_req}, got {resp:?}"
            );
        }
    }

    #[test]
    fn test_read_bounded_response_and_stdio_line_enforce_size_limits() {
        let mut ok_resp = std::io::Cursor::new(b"HTTP/1.1 200 OK\r\n\r\n{\"ok\":true}");
        assert!(read_stream_to_string_limited(&mut ok_resp, 64).is_ok());

        let mut big_resp = std::io::Cursor::new(vec![b'x'; 80]);
        assert!(
            read_stream_to_string_limited(&mut big_resp, 64).is_err(),
            "oversized bridge response must fail instead of allocating unbounded memory"
        );

        // Oversized stdio line followed by a valid JSON-RPC ping on the next line
        let mut stdio_input = Vec::new();
        stdio_input.extend_from_slice(&vec![b'a'; 80]);
        stdio_input.push(b'\n');
        stdio_input.extend_from_slice(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
        stdio_input.push(b'\n');
        let mut reader = std::io::BufReader::new(std::io::Cursor::new(stdio_input));

        assert!(matches!(
            read_stdio_line_limited(&mut reader, 64),
            Err(StdioReadError::TooLong)
        ));
        let next = read_stdio_line_limited(&mut reader, 64)
            .expect("second line after oversized line must still parse")
            .expect("second line must exist");
        assert_eq!(next.trim(), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
    }

    #[test]
    fn test_locate_self_exe_ignores_openscreen_exe_env_override() {
        let decoy = std::env::temp_dir();
        let prev = std::env::var_os("OPENSCREEN_EXE");
        std::env::set_var("OPENSCREEN_EXE", &decoy);
        let resolved = locate_self_exe();
        match prev {
            Some(v) => std::env::set_var("OPENSCREEN_EXE", v),
            None => std::env::remove_var("OPENSCREEN_EXE"),
        }
        assert_ne!(
            resolved.as_ref(),
            Some(&decoy),
            "openscreen_launch must never execute an arbitrary path from OPENSCREEN_EXE"
        );
        assert_eq!(resolved, std::env::current_exe().ok());
    }
}
