use crate::mcp_server::handle_jsonrpc_with;
use crate::models::{ProtectionRule, RedactionMode, RuleCategory, ShareMode};
use crate::{
    apply_bypass_to_main, build_snapshot, close_safe_screen_inner, merged_detected_apps,
    open_safe_screen_inner, persist_current_settings, set_freeze_enabled_inner,
    set_screen_freeze_inner, set_share_mode_inner, update_freeze_shortcut_inner, AppState,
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
    FocusMain,
    ListDetectedApps,
    SetLive {
        live: bool,
    },
    SetShareMode {
        mode: ShareMode,
    },
    SetPanicBlackout {
        enabled: bool,
    },
    SetCaptureBypass {
        enabled: bool,
    },
    SetFreezeEnabled {
        enabled: bool,
    },
    SetScreenFreeze {
        frozen: bool,
    },
    SetFreezeShortcut {
        shortcut: String,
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

/// Validates HTTP headers against browser CSRF and DNS rebinding attacks.
/// Rejects any request carrying browser origin/fetch headers (`Origin`, `Sec-Fetch-Site`, `Referer`)
/// and requires `Host` (when present) to be strictly `127.0.0.1:17420` or `localhost:17420`.
pub fn validate_bridge_headers(headers: &[(String, String)]) -> Result<(), &'static str> {
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("origin")
            || k.eq_ignore_ascii_case("sec-fetch-site")
            || k.eq_ignore_ascii_case("referer")
        {
            return Err("Browser cross-origin requests are not permitted");
        }
        if k.eq_ignore_ascii_case("host") {
            let host = v.trim().to_ascii_lowercase();
            if host != "127.0.0.1:17420" && host != "localhost:17420" {
                return Err("Invalid Host header for localhost bridge");
            }
        }
    }
    Ok(())
}

/// Starts a strictly loopback-only (`127.0.0.1:17420`) HTTP server inside `openscreen.exe`
/// serving BOTH:
/// - `POST /mcp`     -> Direct Streamable HTTP MCP JSON-RPC 2.0 endpoint for Antigravity
/// - `POST /command` -> Fast internal IPC for `openscreen.exe --mcp` stdio mode & single-instance focus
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
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));

    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/command").to_string();

    if !method.eq_ignore_ascii_case("POST") {
        write_http(
            &mut stream,
            "405 Method Not Allowed",
            r#"{"ok":false,"error":"POST required"}"#,
        );
        return;
    }

    let mut content_length: usize = 0;
    let mut headers: Vec<(String, String)> = Vec::new();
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
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }

    if let Err(reason) = validate_bridge_headers(&headers) {
        let msg = serde_json::to_string(&json!({ "ok": false, "error": reason }))
            .unwrap_or_else(|_| r#"{"ok":false,"error":"Forbidden"}"#.into());
        write_http(&mut stream, "403 Forbidden", &msg);
        return;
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
            let _ = dispatch_command(BridgeCommand::FocusMain, app);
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
        "openscreen_set_share_mode" => {
            let m = match args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("safe_screen")
            {
                "entire_screen" => ShareMode::EntireScreen,
                _ => ShareMode::SafeScreen,
            };
            BridgeCommand::SetShareMode { mode: m }
        }
        "openscreen_set_panic_blackout" => BridgeCommand::SetPanicBlackout {
            enabled: args.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        },
        "openscreen_set_capture_bypass" => BridgeCommand::SetCaptureBypass {
            enabled: args.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        },
        "openscreen_set_freeze_enabled" => BridgeCommand::SetFreezeEnabled {
            enabled: args.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        },
        "openscreen_set_screen_freeze" => BridgeCommand::SetScreenFreeze {
            frozen: args.get("frozen").and_then(Value::as_bool).unwrap_or(true),
        },
        "openscreen_set_freeze_shortcut" => BridgeCommand::SetFreezeShortcut {
            shortcut: args
                .get("shortcut")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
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
        BridgeCommand::Status => ok_json(build_snapshot(&state)),
        BridgeCommand::FocusMain => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
            ok_json(json!({ "focused": true }))
        }
        BridgeCommand::ListDetectedApps => {
            let apps = merged_detected_apps(&state);
            ok_json(apps)
        }
        BridgeCommand::SetLive { live } => {
            *state.live.lock().unwrap_or_else(|e| e.into_inner()) = live;
            state.sync_overlay();
            state.invalidate_frame_caches();
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(&state))
        }
        BridgeCommand::SetShareMode { mode } => {
            let _ = set_share_mode_inner(app, &state, mode);
            ok_json(build_snapshot(&state))
        }
        BridgeCommand::SetPanicBlackout { enabled } => {
            *state
                .panic_blackout
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = enabled;
            state.sync_overlay();
            state.invalidate_frame_caches();
            let _ = app.emit("openscreen://panic-changed", enabled);
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(&state))
        }
        BridgeCommand::SetCaptureBypass { enabled } => match apply_bypass_to_main(app, enabled) {
            Ok(()) => {
                *state.capture_bypass_enabled.lock().unwrap() = enabled;
                persist_current_settings(app, &state);
                let _ = app.emit("openscreen://bypass-changed", enabled);
                let _ = app.emit("openscreen://state-changed", ());
                ok_json(build_snapshot(&state))
            }
            Err(e) => err_json(e),
        },
        BridgeCommand::SetFreezeEnabled { enabled } => {
            match set_freeze_enabled_inner(app, &state, enabled) {
                Ok(_) => ok_json(build_snapshot(&state)),
                Err(e) => err_json(e),
            }
        }
        BridgeCommand::SetScreenFreeze { frozen } => {
            let _ = set_screen_freeze_inner(app, &state, frozen);
            ok_json(build_snapshot(&state))
        }
        BridgeCommand::SetFreezeShortcut { shortcut } => {
            match update_freeze_shortcut_inner(app, &state, &shortcut) {
                Ok(_) => ok_json(build_snapshot(&state)),
                Err(e) => err_json(e),
            }
        }
        BridgeCommand::SetSafeScreen { open } => {
            let res = if open {
                open_safe_screen_inner(app)
            } else {
                close_safe_screen_inner(app)
            };
            match res {
                Ok(_) => {
                    let _ = app.emit("openscreen://state-changed", ());
                    ok_json(build_snapshot(&state))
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
            persist_current_settings(app, &state);
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(&state))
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
                        match_any: false,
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

            state.sync_overlay();
            state.invalidate_frame_caches();
            persist_current_settings(app, &state);
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(&state))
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
    fn test_validate_bridge_headers_blocks_browser_origin_and_bad_host() {
        let evil_origin = vec![
            ("Host".into(), "127.0.0.1:17420".into()),
            ("Origin".into(), "https://evil.example".into()),
        ];
        assert!(validate_bridge_headers(&evil_origin).is_err());

        let rebind_host = vec![("Host".into(), "attacker-rebind.com:17420".into())];
        assert!(validate_bridge_headers(&rebind_host).is_err());

        let valid_local = vec![("Host".into(), "127.0.0.1:17420".into())];
        assert!(validate_bridge_headers(&valid_local).is_ok());
    }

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
