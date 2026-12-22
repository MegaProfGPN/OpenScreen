use crate::mcp_server::handle_jsonrpc_with;
use crate::models::{slugify_id, ProtectionRule, ProtectionStrategy, RedactionMode, RuleCategory};
use crate::{
    build_snapshot, close_safe_screen_inner, lock_safe, merged_detected_apps,
    open_safe_screen_inner, persist_current_settings, set_capture_bypass_inner,
    set_freeze_enabled_inner, set_live_inner, set_panic_blackout_inner, set_screen_freeze_inner,
    sync_main_capture_bypass, update_freeze_shortcut_inner, AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

pub const BRIDGE_ADDR: &str = "127.0.0.1:17420";
const MAX_BRIDGE_WORKERS: usize = 16;
const MAX_HEADER_COUNT: usize = 64;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 1_048_576;

static BRIDGE_TOKEN: OnceLock<String> = OnceLock::new();
static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BridgeCommand {
    Status,
    FocusMain,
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

fn resolve_bridge_token_path(
    local_app_data: Option<PathBuf>,
    user_profile: Option<PathBuf>,
    xdg_runtime_dir: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let base = local_app_data
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| {
            user_profile
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.join("AppData").join("Local"))
        })
        .or_else(|| xdg_runtime_dir.filter(|p| !p.as_os_str().is_empty()))
        .or_else(|| {
            home.filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.join(".local").join("state"))
        })?;
    Some(base.join("com.openscreen.privacy").join("bridge.token"))
}

pub fn bridge_token_path() -> Option<PathBuf> {
    resolve_bridge_token_path(
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::var_os("USERPROFILE").map(PathBuf::from),
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn generate_bridge_token() -> String {
    let mut bytes = [0u8; 32];
    #[cfg(windows)]
    let filled = unsafe {
        use windows::Win32::Security::Cryptography::{
            BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        };
        BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG).is_ok()
    };
    #[cfg(not(windows))]
    let filled = false;

    if !filled {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        for round in 0..4usize {
            let mut h = RandomState::new().build_hasher();
            h.write_u32(pid);
            h.write_u128(nanos);
            h.write_usize(round);
            bytes[round * 8..(round + 1) * 8].copy_from_slice(&h.finish().to_le_bytes());
        }
    }
    let mut out = String::with_capacity(64);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn init_bridge_token() -> &'static str {
    BRIDGE_TOKEN.get_or_init(|| {
        let token = generate_bridge_token();
        if let Some(path) = bridge_token_path() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp_path = path.with_file_name(format!("bridge.{}.token.tmp", std::process::id()));
            let write_res = {
                #[cfg(not(windows))]
                {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&tmp_path)
                        .and_then(|mut f| f.write_all(token.as_bytes()))
                }
                #[cfg(windows)]
                {
                    std::fs::write(&tmp_path, &token)
                }
            }
            .and_then(|()| {
                let mut last_err = None;
                for attempt in 0..3 {
                    match std::fs::rename(&tmp_path, &path) {
                        Ok(()) => return Ok(()),
                        Err(e) => {
                            last_err = Some(e);
                            if attempt < 2 {
                                std::thread::sleep(std::time::Duration::from_millis(15));
                            }
                        }
                    }
                }
                let _ = std::fs::remove_file(&tmp_path);
                Err(last_err.unwrap_or_else(|| std::io::Error::other("rename failed")))
            });
            if let Err(err) = write_res {
                eprintln!(
                    "[OpenScreen] Warning: could not write bridge token to {}: {err}",
                    path.display()
                );
            }
        }
        token
    })
}

pub fn read_bridge_token() -> Option<String> {
    let path = bridge_token_path()?;
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_mcp_path(path: &str) -> bool {
    path == "/mcp" || path == "/mcp/" || path.starts_with("/mcp?")
}

fn is_command_path(path: &str) -> bool {
    path == "/command" || path == "/command/" || path.starts_with("/command?")
}

pub fn validate_bridge_auth(
    headers: &[(String, String)],
    expected_token: &str,
    _path: &str,
) -> Result<(), &'static str> {
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("x-openscreen-token")
            && constant_time_eq(v.trim().as_bytes(), expected_token.as_bytes())
        {
            return Ok(());
        }
        if k.eq_ignore_ascii_case("authorization") {
            let trimmed = v.trim();
            if let Some((scheme, rest)) = trimmed.split_once(' ') {
                if scheme.eq_ignore_ascii_case("bearer")
                    && constant_time_eq(rest.trim().as_bytes(), expected_token.as_bytes())
                {
                    return Ok(());
                }
            }
        }
    }
    Err("Unauthorized: missing or invalid OpenScreen bridge token")
}

/// Validates HTTP headers against browser CSRF and DNS rebinding attacks.
/// Rejects any request carrying browser origin/fetch headers (`Origin`, `Sec-Fetch-Site`, `Referer`)
/// and requires `Host` to appear exactly once as `127.0.0.1:17420` or `localhost:17420`.
pub fn validate_bridge_headers(headers: &[(String, String)]) -> Result<(), &'static str> {
    let mut host_count = 0usize;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("origin")
            || k.eq_ignore_ascii_case("sec-fetch-site")
            || k.eq_ignore_ascii_case("referer")
        {
            return Err("Browser cross-origin requests are not permitted");
        }
        if k.eq_ignore_ascii_case("host") {
            host_count += 1;
            let host = v.trim().to_ascii_lowercase();
            if host != "127.0.0.1:17420" && host != "localhost:17420" {
                return Err("Invalid Host header for localhost bridge");
            }
        }
    }
    if host_count != 1 {
        return Err("Missing or duplicate Host header for localhost bridge");
    }
    Ok(())
}

struct WorkerGuard;
impl Drop for WorkerGuard {
    fn drop(&mut self) {
        ACTIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Starts a strictly loopback-only (`127.0.0.1:17420`) HTTP server inside `openscreen.exe`
/// serving BOTH:
/// - `POST /mcp`     -> Direct Streamable HTTP MCP JSON-RPC 2.0 endpoint for Antigravity
/// - `POST /command` -> Fast internal IPC for `openscreen.exe --mcp` stdio mode & single-instance focus
pub fn start_bridge_server(app: AppHandle) {
    thread::spawn(move || {
        let listener = match TcpListener::bind(BRIDGE_ADDR) {
            Ok(l) => l,
            Err(err) => {
                eprintln!("[OpenScreen] Failed to bind localhost bridge on {BRIDGE_ADDR}: {err}");
                return;
            }
        };
        // Only write bridge.token AFTER bind succeeds so a duplicate instance never clobbers
        // the live instance's token on disk.
        let token = init_bridge_token().to_string();

        for mut stream in listener.incoming().flatten() {
            if ACTIVE_WORKERS.fetch_add(1, Ordering::AcqRel) >= MAX_BRIDGE_WORKERS {
                ACTIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
                let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                write_http(
                    &mut stream,
                    "503 Service Unavailable",
                    r#"{"ok":false,"error":"Too many concurrent bridge requests"}"#,
                );
                continue;
            }
            let app_clone = app.clone();
            let token_clone = token.clone();
            thread::spawn(move || {
                let _guard = WorkerGuard;
                handle_connection(stream, &app_clone, &token_clone);
            });
        }
    });
}

enum ReadLineError {
    TooLong,
    Io,
}

fn read_line_limited<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, ReadLineError> {
    let mut buf = Vec::new();
    let mut limited = reader.take((max_bytes + 1) as u64);
    let n = limited
        .read_until(b'\n', &mut buf)
        .map_err(|_| ReadLineError::Io)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        return Err(ReadLineError::TooLong);
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| ReadLineError::Io)
}

fn read_chunked_body<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Vec<u8>, (&'static str, &'static str)> {
    let mut out = Vec::new();
    loop {
        let size_line = read_line_limited(reader, 256)
            .map_err(|_| ("400 Bad Request", "Invalid chunk size line"))?
            .ok_or(("400 Bad Request", "Unexpected EOF in chunked body"))?;
        let hex = size_line.trim().split(';').next().unwrap_or("").trim();
        let chunk_size = usize::from_str_radix(hex, 16)
            .map_err(|_| ("400 Bad Request", "Invalid chunk size"))?;
        if chunk_size == 0 {
            // Drain trailing headers until empty CRLF line
            for _ in 0..16 {
                match read_line_limited(reader, 1024) {
                    Ok(Some(t)) if !t.trim().is_empty() => continue,
                    _ => break,
                }
            }
            break;
        }
        if out.len().saturating_add(chunk_size) > max_bytes {
            return Err(("413 Payload Too Large", "Request body exceeds 1 MiB limit"));
        }
        let start = out.len();
        out.resize(start + chunk_size, 0);
        reader
            .read_exact(&mut out[start..])
            .map_err(|_| ("400 Bad Request", "Truncated chunk payload"))?;
        // Consume and verify CRLF after chunk payload
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .map_err(|_| ("400 Bad Request", "Missing CRLF after chunk"))?;
        if crlf != *b"\r\n" {
            return Err(("400 Bad Request", "Expected CRLF after chunk payload"));
        }
    }
    Ok(out)
}

struct DeadlineReader {
    stream: TcpStream,
    deadline: Instant,
}

impl Read for DeadlineReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Request deadline exceeded",
            ));
        }
        let remaining = (self.deadline - now).min(Duration::from_secs(2));
        let _ = self.stream.set_read_timeout(Some(remaining));
        self.stream.read(buf)
    }
}

fn handle_connection(mut stream: TcpStream, app: &AppHandle, expected_token: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => DeadlineReader {
            stream: s,
            deadline,
        },
        Err(_) => return,
    });

    let Some(request_line) = (match read_line_limited(&mut reader, 2048) {
        Ok(line) => line,
        Err(ReadLineError::TooLong) => {
            write_http(
                &mut stream,
                "414 URI Too Long",
                r#"{"ok":false,"error":"Request line exceeds 2048 bytes"}"#,
            );
            return;
        }
        Err(ReadLineError::Io) => return,
    }) else {
        return;
    };

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let Some(path) = parts.next().map(str::to_string) else {
        write_http(
            &mut stream,
            "400 Bad Request",
            r#"{"ok":false,"error":"Malformed HTTP request line"}"#,
        );
        return;
    };

    if !method.eq_ignore_ascii_case("POST") {
        write_http(
            &mut stream,
            "405 Method Not Allowed",
            r#"{"ok":false,"error":"POST required"}"#,
        );
        return;
    }

    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    let mut total_header_bytes: usize = 0;
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        if Instant::now() > deadline {
            write_http(
                &mut stream,
                "408 Request Timeout",
                r#"{"ok":false,"error":"Request deadline exceeded"}"#,
            );
            return;
        }
        let remaining = MAX_HEADER_BYTES.saturating_sub(total_header_bytes);
        let header = match read_line_limited(&mut reader, remaining) {
            Ok(Some(h)) => h,
            Ok(None) | Err(ReadLineError::Io) => return,
            Err(ReadLineError::TooLong) => {
                write_http(
                    &mut stream,
                    "431 Request Header Fields Too Large",
                    r#"{"ok":false,"error":"HTTP headers exceed size limit"}"#,
                );
                return;
            }
        };
        total_header_bytes += header.len();
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADER_COUNT || total_header_bytes > MAX_HEADER_BYTES {
            write_http(
                &mut stream,
                "431 Request Header Fields Too Large",
                r#"{"ok":false,"error":"Too many or overly large HTTP headers"}"#,
            );
            return;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            write_http(
                &mut stream,
                "400 Bad Request",
                r#"{"ok":false,"error":"Malformed HTTP header line"}"#,
            );
            return;
        };
        let key = k.trim().to_string();
        let val = v.trim().to_string();
        if key.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() || val.starts_with('+') {
                write_http(
                    &mut stream,
                    "400 Bad Request",
                    r#"{"ok":false,"error":"Duplicate or invalid Content-Length header"}"#,
                );
                return;
            }
            match val.parse::<usize>() {
                Ok(len) => content_length = Some(len),
                Err(_) => {
                    write_http(
                        &mut stream,
                        "400 Bad Request",
                        r#"{"ok":false,"error":"Invalid Content-Length header"}"#,
                    );
                    return;
                }
            }
        } else if key.eq_ignore_ascii_case("transfer-encoding") {
            if val.eq_ignore_ascii_case("chunked") {
                is_chunked = true;
            } else {
                write_http(
                    &mut stream,
                    "501 Not Implemented",
                    r#"{"ok":false,"error":"Unsupported Transfer-Encoding"}"#,
                );
                return;
            }
        }
        headers.push((key, val));
    }

    if is_chunked && content_length.is_some() {
        write_http(
            &mut stream,
            "400 Bad Request",
            r#"{"ok":false,"error":"Conflicting Transfer-Encoding and Content-Length headers"}"#,
        );
        return;
    }

    if let Err(reason) = validate_bridge_headers(&headers) {
        let msg = serde_json::to_string(&json!({ "ok": false, "error": reason }))
            .unwrap_or_else(|_| r#"{"ok":false,"error":"Forbidden"}"#.into());
        write_http(&mut stream, "403 Forbidden", &msg);
        return;
    }

    if let Err(reason) = validate_bridge_auth(&headers, expected_token, &path) {
        let msg = serde_json::to_string(&json!({ "ok": false, "error": reason }))
            .unwrap_or_else(|_| r#"{"ok":false,"error":"Unauthorized"}"#.into());
        write_http(&mut stream, "401 Unauthorized", &msg);
        return;
    }

    if !is_mcp_path(&path) && !is_command_path(&path) {
        write_http(
            &mut stream,
            "404 Not Found",
            r#"{"ok":false,"error":"Unknown bridge endpoint"}"#,
        );
        return;
    }

    if Instant::now() > deadline {
        write_http(
            &mut stream,
            "408 Request Timeout",
            r#"{"ok":false,"error":"Request deadline exceeded"}"#,
        );
        return;
    }

    let body = if is_chunked {
        match read_chunked_body(&mut reader, MAX_BODY_BYTES) {
            Ok(b) => b,
            Err((status, reason)) => {
                let msg = serde_json::to_string(&json!({ "ok": false, "error": reason }))
                    .unwrap_or_else(|_| r#"{"ok":false,"error":"Bad body"}"#.into());
                write_http(&mut stream, status, &msg);
                return;
            }
        }
    } else if let Some(len) = content_length {
        if len > MAX_BODY_BYTES {
            write_http(
                &mut stream,
                "413 Payload Too Large",
                r#"{"ok":false,"error":"Request body exceeds 1 MiB limit"}"#,
            );
            return;
        }
        let mut buf = vec![0u8; len];
        if len > 0 && reader.read_exact(&mut buf).is_err() {
            return;
        }
        buf
    } else {
        write_http(
            &mut stream,
            "411 Length Required",
            r#"{"ok":false,"error":"Content-Length or chunked Transfer-Encoding required"}"#,
        );
        return;
    };

    // Streamable HTTP MCP endpoint (`POST /mcp`)
    if is_mcp_path(&path) {
        let Ok(text) = std::str::from_utf8(&body) else {
            write_http(
                &mut stream,
                "400 Bad Request",
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error: invalid UTF-8 body"}}"#,
            );
            return;
        };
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

fn ensure_allowed_keys(args: &Value, allowed: &[&str]) -> Result<(), String> {
    let Some(map) = args.as_object() else {
        return Err("Tool arguments must be a JSON object".into());
    };
    for key in map.keys() {
        if !allowed.iter().any(|k| k == key) {
            return Err(format!("Unexpected parameter '{key}'"));
        }
    }
    Ok(())
}

fn require_bool_arg(args: &Value, key: &str) -> Result<bool, String> {
    args.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("Missing or invalid boolean parameter '{key}'"))
}

fn require_str_arg_bounded(args: &Value, key: &str, max_chars: usize) -> Result<String, String> {
    let raw = args
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing or invalid string parameter '{key}'"))?;
    if raw.chars().any(char::is_control) {
        return Err(format!(
            "Parameter '{key}' must not contain control characters"
        ));
    }
    let val = raw.trim();
    if val.is_empty() {
        return Err(format!("Missing or empty string parameter '{key}'"));
    }
    if val.chars().count() > max_chars {
        return Err(format!(
            "Parameter '{key}' exceeds maximum length of {max_chars} characters"
        ));
    }
    Ok(val.to_string())
}

fn is_unresolved_process_stem(stem: &str) -> bool {
    matches!(stem, "unknown" | "applicationframehost")
}

fn normalize_app_target_stem(trimmed: &str) -> String {
    let lower = trimmed.to_lowercase();
    let stem = lower
        .strip_suffix(".root.exe")
        .or_else(|| lower.strip_suffix(".exe"))
        .or_else(|| lower.strip_suffix(".root"))
        .unwrap_or(&lower)
        .trim();
    if stem == "cpthost" {
        "zoom".to_string()
    } else {
        stem.to_string()
    }
}

/// Shared strict argument validator for BOTH in-process HTTP MCP and stdio `--mcp` mode.
pub(crate) fn parse_mcp_tool_command(name: &str, args: &Value) -> Result<BridgeCommand, String> {
    match name {
        "openscreen_status" => {
            ensure_allowed_keys(args, &[])?;
            Ok(BridgeCommand::Status)
        }
        "openscreen_list_detected_apps" => {
            ensure_allowed_keys(args, &[])?;
            Ok(BridgeCommand::ListDetectedApps)
        }
        "openscreen_set_live" => {
            ensure_allowed_keys(args, &["live"])?;
            Ok(BridgeCommand::SetLive {
                live: require_bool_arg(args, "live")?,
            })
        }
        "openscreen_set_panic_blackout" => {
            ensure_allowed_keys(args, &["enabled"])?;
            Ok(BridgeCommand::SetPanicBlackout {
                enabled: require_bool_arg(args, "enabled")?,
            })
        }
        "openscreen_set_capture_bypass" => {
            ensure_allowed_keys(args, &["enabled"])?;
            Ok(BridgeCommand::SetCaptureBypass {
                enabled: require_bool_arg(args, "enabled")?,
            })
        }
        "openscreen_set_freeze_enabled" => {
            ensure_allowed_keys(args, &["enabled"])?;
            Ok(BridgeCommand::SetFreezeEnabled {
                enabled: require_bool_arg(args, "enabled")?,
            })
        }
        "openscreen_set_screen_freeze" => {
            ensure_allowed_keys(args, &["frozen"])?;
            Ok(BridgeCommand::SetScreenFreeze {
                frozen: require_bool_arg(args, "frozen")?,
            })
        }
        "openscreen_set_freeze_shortcut" => {
            ensure_allowed_keys(args, &["shortcut"])?;
            Ok(BridgeCommand::SetFreezeShortcut {
                shortcut: require_str_arg_bounded(args, "shortcut", 64)?,
            })
        }
        "openscreen_set_safe_screen" => {
            ensure_allowed_keys(args, &["open"])?;
            Ok(BridgeCommand::SetSafeScreen {
                open: require_bool_arg(args, "open")?,
            })
        }
        "openscreen_set_app_rule" => {
            ensure_allowed_keys(args, &["target", "mode", "enabled", "match_type"])?;
            let target = require_str_arg_bounded(args, "target", 128)?;
            let mode_str = require_str_arg_bounded(args, "mode", 16)?;
            let mode = match mode_str.to_ascii_lowercase().as_str() {
                "blur" => RedactionMode::Blur,
                "cover" => RedactionMode::Cover,
                "hide" => RedactionMode::Hide,
                other => {
                    return Err(format!(
                        "Invalid redaction mode '{other}'; expected 'blur', 'cover', or 'hide'"
                    ))
                }
            };
            let enabled = require_bool_arg(args, "enabled")?;
            let match_type = match args.get("match_type") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                    "process" => Some("process".to_string()),
                    "title" => Some("title".to_string()),
                    other => {
                        return Err(format!(
                            "Invalid match_type '{other}'; expected 'process' or 'title'"
                        ))
                    }
                },
                Some(_) => return Err("Invalid parameter 'match_type'; expected string".into()),
            };
            if match_type.as_deref() != Some("title") {
                let stem = normalize_app_target_stem(&target);
                if stem.is_empty() || is_unresolved_process_stem(&stem) {
                    return Err(
                        "Cannot create an app rule for an unresolved host process ('unknown' or 'applicationframehost')"
                            .into(),
                    );
                }
            }
            Ok(BridgeCommand::SetAppRule {
                target,
                mode,
                enabled,
                match_type,
            })
        }
        other => Err(format!("Unknown OpenScreen MCP tool: {other}")),
    }
}

fn dispatch_mcp_tool_in_process(
    name: &str,
    args: &Value,
    app: &AppHandle,
) -> Result<Value, String> {
    if name == "openscreen_launch" {
        let _ = dispatch_command(BridgeCommand::FocusMain, app);
        let resp = dispatch_command(BridgeCommand::Status, app);
        return Ok(json!({
            "launched": false,
            "alreadyRunning": true,
            "status": resp.data
        }));
    }

    let cmd = parse_mcp_tool_command(name, args)?;
    let resp = dispatch_command(cmd, app);
    if resp.ok {
        Ok(resp.data)
    } else {
        Err(resp
            .error
            .unwrap_or_else(|| "Unknown OpenScreen error".into()))
    }
}

fn freeze_result(requested: bool, actual: bool, live: bool) -> Result<(), &'static str> {
    match (requested, actual, live) {
        (true, false, false) => Err("Freeze requires live protection"),
        (true, false, true) => Err("Could not capture a protected frame. Retry Freeze."),
        (false, true, _) => Err("The screen is still frozen"),
        _ => Ok(()),
    }
}

fn dispatch_command(cmd: BridgeCommand, app: &AppHandle) -> BridgeResponse {
    let state = app.state::<AppState>();

    match cmd {
        BridgeCommand::Status => ok_json(build_snapshot(&state)),
        BridgeCommand::FocusMain => {
            crate::resume_from_tray(&state);
            if !state.safe_screen.is_open() {
                let _ = state.safe_screen.open_background(app.clone());
            }
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
            let _ = sync_main_capture_bypass(app, &state);
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(json!({ "focused": true }))
        }
        BridgeCommand::ListDetectedApps => {
            let apps = merged_detected_apps(&state);
            ok_json(json!({
                "guiRunning": true,
                "apps": apps
            }))
        }
        BridgeCommand::SetLive { live } => {
            let _ = set_live_inner(app, &state, live);
            ok_json(build_snapshot(&state))
        }
        BridgeCommand::SetPanicBlackout { enabled } => {
            let _ = set_panic_blackout_inner(app, &state, enabled);
            ok_json(build_snapshot(&state))
        }
        BridgeCommand::SetCaptureBypass { enabled } => {
            match set_capture_bypass_inner(app, &state, enabled) {
                Ok(_) => ok_json(build_snapshot(&state)),
                Err(e) => err_json(e),
            }
        }
        BridgeCommand::SetFreezeEnabled { enabled } => {
            match set_freeze_enabled_inner(app, &state, enabled) {
                Ok(_) => ok_json(build_snapshot(&state)),
                Err(e) => err_json(e),
            }
        }
        BridgeCommand::SetScreenFreeze { frozen } => {
            let applied = set_screen_freeze_inner(app, &state, frozen);
            let snapshot = build_snapshot(&state);
            match freeze_result(frozen, applied, snapshot.live)
                .and_then(|_| freeze_result(frozen, snapshot.screen_frozen, snapshot.live))
            {
                Ok(()) => ok_json(snapshot),
                Err(reason) => err_json(reason.to_string()),
            }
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
        BridgeCommand::SetAppRule {
            target,
            mode,
            enabled,
            match_type,
        } => {
            if target.chars().any(char::is_control) {
                return err_json(
                    "Target app or tab keyword must not contain control characters".into(),
                );
            }
            let trimmed = target.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 128 {
                return err_json(
                    "Target app or tab keyword must be 1..=128 printable characters".into(),
                );
            }
            let by_title = match_type
                .as_deref()
                .is_some_and(|m| m.eq_ignore_ascii_case("title"));
            let normalized_raw = trimmed.to_lowercase();
            let normalized = if by_title {
                crate::models::normalized_title(&normalized_raw)
            } else {
                normalize_app_target_stem(trimmed)
            };
            if normalized.is_empty() {
                return err_json("Target app or tab keyword cannot be empty".into());
            }
            if !by_title && is_unresolved_process_stem(&normalized) {
                return err_json(
                    "Cannot create an app rule for an unresolved host process ('unknown' or 'applicationframehost')"
                        .into(),
                );
            }

            let explicit_proc_target = !by_title
                && (normalized_raw.ends_with(".exe")
                    || normalized_raw.ends_with(".root")
                    || normalized_raw == "cpthost");
            let clean_slug = slugify_id(&normalized);
            let explicit_category = match_type
                .as_deref()
                .and_then(|m| {
                    if m.eq_ignore_ascii_case("title") {
                        Some(RuleCategory::Tab)
                    } else if m.eq_ignore_ascii_case("process") {
                        Some(RuleCategory::App)
                    } else {
                        None
                    }
                })
                .or_else(|| explicit_proc_target.then_some(RuleCategory::App));

            let strategy = *lock_safe(&state.strategy);
            {
                let mut rules = lock_safe(&state.rules);
                if explicit_category.is_none()
                    && !rules.iter().any(|r| {
                        r.category == RuleCategory::App
                            && r.match_process.as_deref() == Some(normalized.as_str())
                    })
                    && rules
                        .iter()
                        .filter(|r| {
                            r.category == RuleCategory::App
                                && r.name.trim().to_lowercase() == normalized
                        })
                        .count()
                        > 1
                {
                    return err_json(
                        "Ambiguous app name. Specify the executable with match_type=process."
                            .into(),
                    );
                }
                if let Some(idx) = find_rule_index_for_set_app_rule(
                    &rules,
                    &normalized,
                    &clean_slug,
                    explicit_category,
                ) {
                    if rules[idx].category == RuleCategory::Tab && !enabled {
                        rules.remove(idx);
                    } else if strategy == ProtectionStrategy::Allowlist
                        && rules[idx].category == RuleCategory::App
                    {
                        // Preserve MCP contract: `enabled = true` means PROTECT (hide),
                        // so in Allowlist ("Show only") mode it sets `allowlisted = false`.
                        rules[idx].allowlisted = !enabled;
                        rules[idx].normalize();
                    } else {
                        rules[idx].mode = mode;
                        rules[idx].enabled = enabled;
                        rules[idx].normalize();
                    }
                } else if !by_title || enabled {
                    let display = capitalize(&normalized);
                    let source_exe = format!("{normalized}.exe");
                    let icon_key = crate::win32_apps::classify_process(&source_exe, "").1;
                    let is_allowlist_app = !by_title && strategy == ProtectionStrategy::Allowlist;

                    let mut rule = ProtectionRule {
                        id: if by_title {
                            let mut h: u32 = 0x811c_9dc5;
                            for b in normalized.as_bytes() {
                                h ^= *b as u32;
                                h = h.wrapping_mul(0x0100_0193);
                            }
                            format!("tab-{clean_slug}-{h:08x}")
                        } else {
                            crate::models::app_rule_id(&normalized)
                        },
                        name: display.clone(),
                        short_name: display,
                        source_label: if by_title {
                            "Browser tab".into()
                        } else {
                            source_exe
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
                        // Preserve MCP contract: `enabled = true` means PROTECT (hide -> allowlisted = false)
                        allowlisted: if is_allowlist_app { !enabled } else { false },
                        mode,
                        pinned: false,
                    };
                    rule.normalize();
                    rule.initialize_inactive_mode(strategy);
                    rule.ensure_unique_id(&rules);
                    rules.push(rule);
                }
            }

            let _ = sync_main_capture_bypass(app, &state);
            state.invalidate_clean_background();
            state.invalidate_frame_caches();
            persist_current_settings(app, &state);
            let _ = app.emit("openscreen://state-changed", ());
            ok_json(build_snapshot(&state))
        }
    }
}

/// Two-pass lookup for `SetAppRule` when `match_type` is omitted: prefer an `App` rule
/// over a `Tab` rule so an earlier browser tab rule never shadows a native app rule.
fn find_rule_index_for_set_app_rule(
    rules: &[ProtectionRule],
    normalized: &str,
    _clean_slug: &str,
    explicit_category: Option<RuleCategory>,
) -> Option<usize> {
    let app = || {
        rules.iter().position(|r| {
            r.category == RuleCategory::App && r.match_process.as_deref() == Some(normalized)
        })
    };
    let tab = || {
        rules.iter().position(|r| {
            r.category == RuleCategory::Tab && r.match_title_contains.as_deref() == Some(normalized)
        })
    };
    match explicit_category {
        Some(RuleCategory::App) => app(),
        Some(RuleCategory::Tab) => tab(),
        Some(_) => None,
        None => app()
            .or_else(|| {
                rules.iter().position(|r| {
                    r.category == RuleCategory::App
                        && (r.id.to_lowercase() == normalized
                            || r.name.trim().to_lowercase() == normalized)
                })
            })
            .or_else(tab)
            .or_else(|| {
                rules.iter().position(|r| {
                    r.category == RuleCategory::Tab
                        && (r.id.to_lowercase() == normalized
                            || r.name.trim().to_lowercase() == normalized)
                })
            }),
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
    fn review_freeze_response_reports_rejection_and_accepts_noops() {
        assert!(freeze_result(true, false, false).is_err());
        assert!(freeze_result(true, false, true).is_err());
        assert!(freeze_result(false, false, false).is_ok());
        assert!(freeze_result(true, true, true).is_ok());
    }

    #[test]
    fn review_explicit_process_beats_an_earlier_display_name() {
        use crate::models::{DetectedApp, WindowRect};
        let mut rules = Vec::new();
        for (id, exe) in [(1, "DiscordCanary.exe"), (2, "Discord.exe")] {
            let (display_name, icon_key) = crate::win32_apps::classify_process(exe, "");
            let app = DetectedApp {
                hwnd: id,
                pid: id as u32,
                process_name: exe.into(),
                display_name,
                icon_key,
                window_title: "Chat".into(),
                rect: WindowRect {
                    x: 0,
                    y: 0,
                    width: 400,
                    height: 240,
                },
                is_minimized: false,
                is_semi_transparent: false,
            };
            rules.push(ProtectionRule::from_detected_app(&app, RedactionMode::Hide));
        }
        // SetAppRule normalizes an explicit Discord.exe target to "discord".
        assert_eq!(
            find_rule_index_for_set_app_rule(&rules, "discord", "discord", Some(RuleCategory::App)),
            Some(1)
        );
    }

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

    #[test]
    fn test_parse_mcp_tool_command_rejects_missing_or_wrong_typed_args() {
        assert!(parse_mcp_tool_command("openscreen_set_panic_blackout", &json!({})).is_err());
        assert!(parse_mcp_tool_command(
            "openscreen_set_panic_blackout",
            &json!({"enabled": "false"})
        )
        .is_err());
        assert!(parse_mcp_tool_command(
            "openscreen_set_app_rule",
            &json!({"target": "whatsapp", "mode": "invalid", "enabled": true})
        )
        .is_err());
        assert!(parse_mcp_tool_command(
            "openscreen_set_app_rule",
            &json!({"target": "whatsapp", "mode": "hide", "enabled": false})
        )
        .is_ok());
    }

    #[test]
    fn test_validate_bridge_auth_and_chunked_body_decoding() {
        let token = "secret-test-token";
        assert!(validate_bridge_auth(&[], token, "/command").is_err());
        assert!(validate_bridge_auth(
            &[("X-OpenScreen-Token".into(), "wrong".into())],
            token,
            "/command"
        )
        .is_err());
        assert!(validate_bridge_auth(
            &[("X-OpenScreen-Token".into(), token.into())],
            token,
            "/command"
        )
        .is_ok());
        assert!(validate_bridge_auth(
            &[("Authorization".into(), format!("Bearer {token}"))],
            token,
            "/mcp"
        )
        .is_ok());

        let chunked = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let mut cursor = std::io::Cursor::new(&chunked[..]);
        let decoded = read_chunked_body(&mut cursor, 1024).expect("chunked decode");
        assert_eq!(decoded, b"hello world");

        let mut cursor_small = std::io::Cursor::new(&chunked[..]);
        assert!(read_chunked_body(&mut cursor_small, 8).is_err());
    }

    #[test]
    fn test_set_app_rule_prefers_app_rule_over_earlier_tab_rule() {
        let rules = vec![
            ProtectionRule {
                id: "tab-whatsapp-1234".into(),
                name: "WhatsApp".into(),
                short_name: "WhatsApp".into(),
                source_label: "Browser tab".into(),
                match_process: None,
                match_title_contains: Some("whatsapp".into()),
                match_any: true,
                category: RuleCategory::Tab,
                icon_key: "whatsapp".into(),
                enabled: true,
                allowlisted: false,
                mode: RedactionMode::Blur,
                pinned: false,
            },
            ProtectionRule {
                id: "app-whatsapp".into(),
                name: "WhatsApp".into(),
                short_name: "WhatsApp".into(),
                source_label: "WhatsApp.exe".into(),
                match_process: Some("whatsapp".into()),
                match_title_contains: Some("whatsapp".into()),
                match_any: true,
                category: RuleCategory::App,
                icon_key: "whatsapp".into(),
                enabled: true,
                allowlisted: false,
                mode: RedactionMode::Hide,
                pinned: false,
            },
        ];

        assert_eq!(
            find_rule_index_for_set_app_rule(&rules, "whatsapp", "whatsapp", None),
            Some(1)
        );
        assert_eq!(
            find_rule_index_for_set_app_rule(
                &rules,
                "whatsapp",
                "whatsapp",
                Some(RuleCategory::Tab)
            ),
            Some(0)
        );
        // Explicit `.exe` targets resolve as `RuleCategory::App` and must never hit a `Tab` rule.
        assert_eq!(
            find_rule_index_for_set_app_rule(
                &rules[..1],
                "whatsapp",
                "whatsapp",
                Some(RuleCategory::App)
            ),
            None
        );
    }

    #[test]
    fn test_mcp_http_auth_never_bypasses_token_check_even_with_env_var() {
        let prev = std::env::var_os("OPENSCREEN_ALLOW_UNAUTH_HTTP_MCP");
        std::env::set_var("OPENSCREEN_ALLOW_UNAUTH_HTTP_MCP", "1");
        let res = validate_bridge_auth(&[], "secret-test-token", "/mcp");
        match prev {
            Some(v) => std::env::set_var("OPENSCREEN_ALLOW_UNAUTH_HTTP_MCP", v),
            None => std::env::remove_var("OPENSCREEN_ALLOW_UNAUTH_HTTP_MCP"),
        }
        assert!(
            res.is_err(),
            "/mcp must ALWAYS require a valid bridge token and never honor unauthenticated env bypass"
        );
    }

    #[test]
    fn test_parse_mcp_tool_command_enforces_schema_bounds_and_rejects_unresolved_hosts() {
        // Unknown extra keys violate `additionalProperties: false`
        assert!(parse_mcp_tool_command("openscreen_status", &json!({"unexpected": true})).is_err());
        assert!(
            parse_mcp_tool_command("openscreen_set_live", &json!({"live": true, "extra": 1}))
                .is_err()
        );

        // Control characters or oversized strings must be rejected
        assert!(parse_mcp_tool_command(
            "openscreen_set_app_rule",
            &json!({"target": "whatsapp\n", "mode": "hide", "enabled": true})
        )
        .is_err());
        assert!(parse_mcp_tool_command(
            "openscreen_set_app_rule",
            &json!({"target": "a".repeat(200), "mode": "hide", "enabled": true})
        )
        .is_err());

        // Unresolved process identities must never be accepted as App targets
        for bad_target in [
            "unknown",
            "unknown.exe",
            "ApplicationFrameHost",
            "ApplicationFrameHost.exe",
        ] {
            assert!(
                parse_mcp_tool_command(
                    "openscreen_set_app_rule",
                    &json!({"target": bad_target, "mode": "blur", "enabled": false})
                )
                .is_err(),
                "must reject unresolved host target {bad_target:?}"
            );
        }

        // Legitimate title keyword mentioning "unknown" with explicit match_type="title" stays valid
        assert!(parse_mcp_tool_command(
            "openscreen_set_app_rule",
            &json!({"target": "unknown", "mode": "blur", "enabled": true, "match_type": "title"})
        )
        .is_ok());
    }

    #[test]
    fn test_resolve_bridge_token_path_prefers_user_scoped_dirs_and_never_uses_shared_temp() {
        let p1 = resolve_bridge_token_path(
            Some(PathBuf::from(r"C:\Users\Alice\AppData\Local")),
            Some(PathBuf::from(r"C:\Users\Alice")),
            None,
            None,
        );
        assert_eq!(
            p1,
            Some(
                PathBuf::from(r"C:\Users\Alice\AppData\Local")
                    .join("com.openscreen.privacy")
                    .join("bridge.token")
            )
        );

        let p2 =
            resolve_bridge_token_path(None, Some(PathBuf::from(r"C:\Users\Alice")), None, None);
        assert_eq!(
            p2,
            Some(
                PathBuf::from(r"C:\Users\Alice")
                    .join("AppData")
                    .join("Local")
                    .join("com.openscreen.privacy")
                    .join("bridge.token")
            )
        );

        let p3 = resolve_bridge_token_path(None, None, None, Some(PathBuf::from("/home/alice")));
        assert_eq!(
            p3,
            Some(
                PathBuf::from("/home/alice")
                    .join(".local")
                    .join("state")
                    .join("com.openscreen.privacy")
                    .join("bridge.token")
            )
        );

        assert_eq!(
            resolve_bridge_token_path(None, None, None, None),
            None,
            "must not fall back to a shared temp directory when no user-scoped path exists"
        );
    }
}
