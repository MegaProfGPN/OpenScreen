use crate::mcp_server::handle_jsonrpc_with;
use crate::models::{ProtectionRule, RedactionMode, RuleCategory};
use crate::{
    apply_bypass_to_main, build_snapshot, close_safe_screen_inner, open_safe_screen_inner, AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use tauri::{AppHandle, Emitter, Manager};

pub const BRIDGE_ADDR: &str = "127.0.0.1:17420";

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BridgeCommand {
    Status,
    ListDetectedApps,
    SetLive {
        live: bool,
    },
    SetPanicBlackout {
        enabled: bool,
    },
    SetCaptureBypass {
        enabled: bool,
    },
    SetSafeScreen {
        open: bool,
    },
    SetOcr {
        api_keys: Option<bool>,
        balances: Option<bool>,
    },
    SetAppRule {
        target: String,
        mode: RedactionMode,
        enabled: bool,
        match_type: Option<String>,
    },
}

#[derive(Debug, Serialize)]
pub struct BridgeResponse {
    pub ok: bool,
    pub data: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Starts a strictly loopback-only (`127.0.0.1:17420`) HTTP server inside `openscreen.exe`
/// serving BOTH:
/// - `POST /mcp`     -> Direct Streamable HTTP MCP JSON-RPC 2.0 endpoint for Antigravity
/// - `POST /command` -> Fast internal IPC for `openscreen.exe --mcp` stdio mode
pub fn start_bridge_server(app: AppHandle) {
    thread::spawn(move || {
        let Ok(listener) = TcpListener::bind(BRIDGE_ADDR) else {
            return;
        };

        for stream in listener.incoming().flatten() {
            let app_clone = app.clone();
            thread::spawn(move || {
                handle_connection(stream, &app_clone);
            });
        }
    });
}

fn handle_connection(mut stream: TcpStream, app: &AppHandle) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }

    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/command")
        .to_string();

    let mut content_length: usize = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() {
            return;
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let mut body = vec![0u8; content_length.min(1_048_576)];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
        return;
    }

    // Streamable HTTP MCP endpoint (`POST /mcp`)
    if path.starts_with("/mcp") {
        let text = String::from_utf8_lossy(&body);
        match handle_jsonrpc_with(text.trim(), |name, args| {
            dispatch_mcp_tool_in_process(name, args, app)
        }) {
            Some(rpc_resp) => {
                let json = serde_json::to_string(&rpc_resp).unwrap_or_else(|_| "{}".into());
                write_http(&mut stream, "200 OK", &json);
            }
            None => {
                // JSON-RPC notification -> 202 Accepted with empty body per Streamable HTTP spec
                write_http(&mut stream, "202 Accepted", "");
            }
        }
        return;
    }

    // Internal IPC endpoint (`POST /command`)
    let response = match serde_json::from_slice::<BridgeCommand>(&body) {
        Ok(cmd) => dispatch_command(cmd, app),
        Err(err) => BridgeResponse {
            ok: false,
            data: Value::Null,
            error: Some(format!("Invalid bridge command JSON: {err}")),
        },
    };

    let json = serde_json::to_string(&response).unwrap_or_else(|_| {
        "{\"ok\":false,\"data\":null,\"error\":\"Serialization failed\"}".into()
    });
    write_http(&mut stream, "200 OK", &json);
}

fn write_http(stream: &mut TcpStream, status: &str, body: &str) {
    let http = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(http.as_bytes());
    let _ = stream.flush();
}

fn dispatch_mcp_tool_in_process(
    name: &str,
    args: &Value,
    app: &AppHandle,
) -> Result<Value, String> {
    let cmd = match name {
        "openscreen_launch" => {
            let resp = dispatch_command(BridgeCommand::Status, app);
            return Ok(json!({
                "launched": false,
                "alreadyRunning": true,
                "status": resp.data
            }));
        }
        "openscreen_status" => BridgeCommand::Status,
        "openscreen_list_detected_apps" => BridgeCommand::ListDetectedApps,
        "openscreen_set_live" => BridgeCommand::SetLive {
            live: args.get("live").and_then(Value::as_bool).unwrap_or(true),
        },
        "openscreen_set_panic_blackout" => BridgeCommand::SetPanicBlackout {
            enabled: args.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        },
        "openscreen_set_capture_bypass" => BridgeCommand::SetCaptureBypass {
            enabled: args.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        },
        "openscreen_set_safe_screen" => BridgeCommand::SetSafeScreen {
            open: args.get("open").and_then(Value::as_bool).unwrap_or(true),
        },
        "openscreen_set_ocr" => BridgeCommand::SetOcr {
            api_keys: args.get("api_keys").and_then(Value::as_bool),
            balances: args.get("balances").and_then(Value::as_bool),
        },
        "openscreen_set_app_rule" => {
            let mode_str = args.get("mode").and_then(Value::as_str).unwrap_or("blur");
            let mode = match mode_str {
                "cover" => RedactionMode::Cover,
                "hide" => RedactionMode::Hide,
                _ => RedactionMode::Blur,
            };
            BridgeCommand::SetAppRule {
                target: args
                    .get("target")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                mode,
                enabled: args.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                match_type: args
                    .get("match_type")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
            }
        }
        other => return Err(format!("Unknown OpenScreen MCP tool: {other}")),
    };

    let resp = dispatch_command(cmd, app);
    if resp.ok {
        Ok(resp.data)
    } else {
        Err(resp
            .error
            .unwrap_or_else(|| "Unknown OpenScreen error".into()))
    }
}

fn dispatch_command(cmd: BridgeCommand, app: &AppHandle) -> BridgeResponse {
    let state = app.state::<AppState>();

    match cmd {
        BridgeCommand::Status => ok_json(build_snapshot(app, &state)),
        BridgeCommand::ListDetectedApps => {
            let apps = crate::win32_apps::enumerate_detected_apps(std::process::id());
            ok_json(apps)
        }
        BridgeCommand::SetLive { live } => {
            *state.live.lock().unwrap() = live;
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(app, &state))
        }
        BridgeCommand::SetPanicBlackout { enabled } => {
            *state.panic_blackout.lock().unwrap() = enabled;
            let _ = app.emit("openscreen://panic-changed", enabled);
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(app, &state))
        }
        BridgeCommand::SetCaptureBypass { enabled } => match apply_bypass_to_main(app, enabled) {
            Ok(()) => {
                *state.capture_bypass_enabled.lock().unwrap() = enabled;
                let _ = app.emit("openscreen://state-changed", ());
                ok_json(build_snapshot(app, &state))
            }
            Err(e) => err_json(e),
        },
        BridgeCommand::SetSafeScreen { open } => {
            let res = if open {
                open_safe_screen_inner(app)
            } else {
                close_safe_screen_inner(app)
            };
            match res {
                Ok(_) => {
                    let _ = app.emit("openscreen://state-changed", ());
                    ok_json(build_snapshot(app, &state))
                }
                Err(e) => err_json(e),
            }
        }
        BridgeCommand::SetOcr { api_keys, balances } => {
            {
                let mut rules = state.rules.lock().unwrap();
                if let Some(enabled) = api_keys {
                    if let Some(r) = rules.iter_mut().find(|r| r.id == "apikeys") {
                        r.enabled = enabled;
                    }
                }
                if let Some(enabled) = balances {
                    if let Some(r) = rules.iter_mut().find(|r| r.id == "balances") {
                        r.enabled = enabled;
                    }
                }
            }
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(app, &state))
        }
        BridgeCommand::SetAppRule {
            target,
            mode,
            enabled,
            match_type,
        } => {
            let normalized = target.trim().to_ascii_lowercase();
            if normalized.is_empty() {
                return err_json("Target app or tab keyword cannot be empty".into());
            }

            {
                let mut rules = state.rules.lock().unwrap();
                if let Some(existing) = rules.iter_mut().find(|r| {
                    r.category != RuleCategory::Ocr
                        && (r.id.eq_ignore_ascii_case(&normalized)
                            || r.name.eq_ignore_ascii_case(&normalized)
                            || r.match_process
                                .as_ref()
                                .is_some_and(|p| p.eq_ignore_ascii_case(&normalized))
                            || r.match_title_contains
                                .as_ref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(&normalized)))
                }) {
                    existing.mode = mode;
                    existing.enabled = enabled;
                } else {
                    let by_title = match_type
                        .as_deref()
                        .is_some_and(|m| m.eq_ignore_ascii_case("title"));
                    let clean_slug: String = normalized
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                        .collect();
                    let display = capitalize(&target);
                    let icon_key = crate::win32_apps::classify_process(&target, &target).1;

                    rules.push(ProtectionRule {
                        id: format!("mcp-{clean_slug}"),
                        name: display.clone(),
                        short_name: display,
                        source_label: if by_title {
                            "Browser tab".into()
                        } else {
                            format!("{target}.exe")
                        },
                        match_process: if by_title {
                            None
                        } else {
                            Some(normalized.clone())
                        },
                        match_title_contains: if by_title { Some(normalized) } else { None },
                        category: if by_title {
                            RuleCategory::Tab
                        } else {
                            RuleCategory::App
                        },
                        icon_key,
                        enabled,
                        mode,
                        pinned: false,
                    });
                }
            }

            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(app, &state))
        }
    }
}

fn capitalize(input: &str) -> String {
    let trimmed = input
        .trim()
        .trim_end_matches(".exe")
        .trim_end_matches(".EXE");
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "App".into(),
    }
}

fn ok_json<T: Serialize>(value: T) -> BridgeResponse {
    BridgeResponse {
        ok: true,
        data: serde_json::to_value(value).unwrap_or(Value::Null),
        error: None,
    }
}

fn err_json(msg: String) -> BridgeResponse {
    BridgeResponse {
        ok: false,
        data: Value::Null,
        error: Some(msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bridge_command_deserialization() {
        let raw = r#"{"action":"set_app_rule","target":"whatsapp","mode":"blur","enabled":true}"#;
        let cmd: BridgeCommand = serde_json::from_str(raw).unwrap();
        match cmd {
            BridgeCommand::SetAppRule {
                target,
                mode,
                enabled,
                ..
            } => {
                assert_eq!(target, "whatsapp");
                assert_eq!(mode, RedactionMode::Blur);
                assert!(enabled);
            }
            _ => panic!("expected SetAppRule"),
        }
    }
}
