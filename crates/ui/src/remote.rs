//! Built-in local/LAN Remote Service: MCP (Streamable HTTP JSON-RPC 2.0) + Web Monitor UI.
//!
//! Disabled by default, binds `127.0.0.1` unless `allow_lan` is explicitly enabled,
//! protected by a generated Bearer token, and read-only unless `allow_write` is enabled.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) const DEFAULT_PORT: u16 = 27680;
const MAX_HTTP_HEADER: usize = 16 * 1024;
const MAX_HTTP_BODY: usize = 256 * 1024;
const MAX_SNAPSHOT_LOGS: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct RemoteConfig {
    pub(super) enabled: bool,
    pub(super) port: u16,
    pub(super) allow_lan: bool,
    pub(super) allow_write: bool,
    pub(super) token: String,
    pub(super) web_password: String,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            allow_lan: false,
            allow_write: false,
            token: String::new(),
            web_password: String::new(),
        }
    }
}

impl RemoteConfig {
    pub(super) fn sanitize(&mut self) {
        if self.port < 1024 {
            self.port = DEFAULT_PORT;
        }
        if self.token.len() > 128
            || self
                .token
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            self.token.clear();
        }
        self.web_password.retain(|c| !c.is_control());
        if self.web_password.len() > 64 {
            self.web_password.truncate(64);
        }
    }

    pub(super) fn ensure_token(&mut self) {
        if self.token.trim().is_empty() {
            self.token = generate_token();
        }
    }

    pub(super) fn bind_host(&self) -> &'static str {
        if self.allow_lan {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        }
    }
}

pub(super) fn generate_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        let state = RandomState::new();
        let mut hasher = state.build_hasher();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        hasher.write_u128(nanos);
        hasher.write_u32(std::process::id());
        let val = hasher.finish().to_le_bytes();
        chunk.copy_from_slice(&val[..chunk.len()]);
    }
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(super) fn detect_lan_ip() -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip.to_string()),
        _ => None,
    }
}

#[cfg(windows)]
pub(super) fn request_firewall_allow(port: u16) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let cmd_args = format!(
        "/c netsh advfirewall firewall delete rule name=\"RustCOM Service\" >nul 2>&1 & netsh advfirewall firewall add rule name=\"RustCOM Service\" dir=in action=allow protocol=TCP localport={port}"
    );
    let ps_script = format!(
        "Start-Process -Verb RunAs -WindowStyle Hidden -FilePath 'cmd.exe' -ArgumentList '{}'",
        cmd_args.replace('\'', "''")
    );
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("无法拉起管理员授权：{e}"))?;
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn request_firewall_allow(_port: u16) -> Result<(), String> {
    Err("当前平台不支持自动配置 Windows 防火墙".into())
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct PortSummary {
    pub(super) name: String,
    pub(super) detail: String,
    pub(super) type_label: String,
    pub(super) manufacturer: String,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct LogSpan {
    pub(super) s: usize,
    pub(super) e: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) fg: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) bg: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) b: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct LogLine {
    pub(super) text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) spans: Vec<LogSpan>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct LogRecord {
    pub(super) seq: u64,
    pub(super) rev: u64,
    pub(super) dir: &'static str,
    pub(super) time: String,
    pub(super) elapsed_ms: u64,
    pub(super) bytes: usize,
    pub(super) text: String,
    pub(super) lines: Vec<LogLine>,
    pub(super) hex: String,
}

pub(super) fn strip_ansi(input: &str) -> String {
    if !input.as_bytes().contains(&0x1b) {
        return input.trim_end_matches('\r').to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                let _ = chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        if ch != '\r' {
            out.push(ch);
        }
    }
    out
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct NoticeSummary {
    pub(super) id: u64,
    pub(super) source: String,
    pub(super) text: String,
    pub(super) unread: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct BookmarkSummary {
    pub(super) id: u64,
    pub(super) source: String,
    pub(super) title: String,
    pub(super) preview: String,
}

#[derive(Clone, Debug)]
pub(super) struct PluginMcpTool {
    pub(super) tool_name: String,
    pub(super) plugin_id: String,
    pub(super) command: String,
    pub(super) description: String,
    pub(super) read_only: bool,
    pub(super) input_schema: Option<Value>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct RemoteSnapshot {
    pub(super) status: String,
    pub(super) connected: bool,
    pub(super) port: String,
    pub(super) baud: u32,
    pub(super) frame: String,
    pub(super) rx: u64,
    pub(super) tx: u64,
    pub(super) theme: &'static str,
    pub(super) ports: Vec<PortSummary>,
    pub(super) logs: Vec<LogRecord>,
    pub(super) notices: Vec<NoticeSummary>,
    pub(super) bookmarks: Vec<BookmarkSummary>,
    pub(super) history_dir: Option<PathBuf>,
    pub(super) plugin_tools: Vec<PluginMcpTool>,
}

pub(super) enum RemoteCommand {
    SendSerial {
        payload: String,
        hex: bool,
        ending: usize,
        reply: mpsc::Sender<Result<usize, String>>,
    },
    InvokePlugin {
        plugin_id: String,
        command: String,
        input: String,
        reply: mpsc::Sender<Result<String, String>>,
    },
}

struct SharedState {
    config: Mutex<RemoteConfig>,
    snapshot: Mutex<RemoteSnapshot>,
    cmd_tx: mpsc::Sender<RemoteCommand>,
}

struct RunningServer {
    bind_host: &'static str,
    port: u16,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl RunningServer {
    fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) struct RemoteService {
    shared: Arc<SharedState>,
    cmd_rx: mpsc::Receiver<RemoteCommand>,
    running: Option<RunningServer>,
    pub(super) last_error: Option<String>,
    pub(super) lan_ip: Option<String>,
}

impl RemoteService {
    pub(super) fn new(config: RemoteConfig) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let shared = Arc::new(SharedState {
            config: Mutex::new(config),
            snapshot: Mutex::new(RemoteSnapshot {
                status: "未连接".into(),
                theme: "dark",
                ..RemoteSnapshot::default()
            }),
            cmd_tx,
        });
        Self {
            shared,
            cmd_rx,
            running: None,
            last_error: None,
            lan_ip: None,
        }
    }

    pub(super) fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn apply_config(&mut self, config: &RemoteConfig) {
        if let Ok(mut guard) = self.shared.config.lock() {
            *guard = config.clone();
        }
        if !config.enabled {
            if let Some(srv) = self.running.take() {
                srv.stop();
            }
            self.last_error = None;
            return;
        }
        let target_host = config.bind_host();
        let needs_restart = match &self.running {
            Some(srv) => srv.bind_host != target_host || srv.port != config.port,
            None => true,
        };
        if !needs_restart {
            return;
        }
        if let Some(srv) = self.running.take() {
            srv.stop();
        }
        self.lan_ip = detect_lan_ip();
        let addr = format!("{target_host}:{}", config.port);
        match TcpListener::bind(&addr) {
            Ok(listener) => {
                if let Err(err) = listener.set_nonblocking(true) {
                    self.last_error = Some(format!("监听配置失败：{err}"));
                    return;
                }
                let stop = Arc::new(AtomicBool::new(false));
                let stop_clone = stop.clone();
                let shared = self.shared.clone();
                match thread::Builder::new()
                    .name("rustcom-remote-http".into())
                    .spawn(move || serve_loop(listener, stop_clone, shared))
                {
                    Ok(worker) => {
                        self.running = Some(RunningServer {
                            bind_host: target_host,
                            port: config.port,
                            stop,
                            worker: Some(worker),
                        });
                        self.last_error = None;
                    }
                    Err(err) => {
                        self.last_error = Some(format!("无法启动远程服务线程：{err}"));
                    }
                }
            }
            Err(err) => {
                self.last_error = Some(format!("端口 {} 监听失败：{err}", config.port));
            }
        }
    }

    pub(super) fn stop(&mut self) {
        if let Some(srv) = self.running.take() {
            srv.stop();
        }
    }

    pub(super) fn update_snapshot(&self, snapshot: RemoteSnapshot) {
        if let Ok(mut guard) = self.shared.snapshot.lock() {
            *guard = snapshot;
        }
    }

    pub(super) fn try_recv_command(&self) -> Option<RemoteCommand> {
        self.cmd_rx.try_recv().ok()
    }
}

impl Drop for RemoteService {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) fn build_plugin_mcp_tools(
    plugins: &[rustcom_plugin_host::Plugin],
) -> Vec<PluginMcpTool> {
    let mut out = Vec::new();
    let mut used = std::collections::HashSet::new();
    for builtin in [
        "serial_list_ports",
        "serial_status",
        "serial_read_logs",
        "serial_send",
        "history_list",
        "history_read",
        "notify_list",
        "bookmarks_list",
    ] {
        used.insert(builtin.to_string());
    }
    for plugin in plugins.iter().filter(|p| p.enabled && !p.mcp.is_empty()) {
        let prefix = sanitize_tool_prefix(
            plugin
                .id
                .rsplit('.')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&plugin.id),
        );
        for spec in &plugin.mcp {
            let candidate = format!("{prefix}_{}", sanitize_tool_prefix(&spec.name));
            let tool_name = if used.insert(candidate.clone()) {
                candidate
            } else {
                let fallback = format!(
                    "{}_{}",
                    sanitize_tool_prefix(&plugin.id),
                    sanitize_tool_prefix(&spec.name)
                );
                if !used.insert(fallback.clone()) {
                    continue;
                }
                fallback
            };
            out.push(PluginMcpTool {
                tool_name,
                plugin_id: plugin.id.clone(),
                command: spec.command.clone(),
                description: format!("[{}] {}", plugin.name, spec.description),
                read_only: spec.read_only,
                input_schema: spec.input_schema.clone(),
            });
        }
    }
    out
}

fn sanitize_tool_prefix(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "plugin".into()
    } else {
        out
    }
}

fn serve_loop(listener: TcpListener, stop: Arc<AtomicBool>, shared: Arc<SharedState>) {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let shared = shared.clone();
                let _ = thread::Builder::new()
                    .name("rustcom-remote-conn".into())
                    .spawn(move || handle_connection(stream, &shared));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct HttpResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    extra_headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type: "application/json; charset=utf-8",
            extra_headers: Vec::new(),
            body: serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
        }
    }

    fn html(body: &'static str) -> Self {
        Self {
            status: 200,
            reason: "OK",
            content_type: "text/html; charset=utf-8",
            extra_headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type: "text/plain; charset=utf-8",
            extra_headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_headers.push((name.into(), value.into()));
        self
    }
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        _ => "Error",
    }
}

fn handle_connection(mut stream: TcpStream, shared: &SharedState) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let req = match parse_http_request(&mut stream) {
        Ok(Some(req)) => req,
        Ok(None) => return,
        Err((status, msg)) => {
            let _ = write_http_response(
                &mut stream,
                &HttpResponse::json(status, &json!({ "error": msg })),
            );
            return;
        }
    };

    let response = dispatch_request(&req, shared);
    let _ = write_http_response(&mut stream, &response);
}

fn parse_http_request(stream: &mut TcpStream) -> Result<Option<HttpRequest>, (u16, &'static str)> {
    let mut reader = BufReader::new(stream);
    let mut first_line = String::new();
    match reader.read_line(&mut first_line) {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(_) => return Ok(None),
    }
    if first_line.len() > 4096 {
        return Err((400, "请求行过长"));
    }
    let parts: Vec<&str> = first_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return Err((400, "无效的 HTTP 请求"));
    }
    let method = parts[0].to_ascii_uppercase();
    let target = parts[1];
    let (raw_path, raw_query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    let mut query = HashMap::new();
    if let Some(q) = raw_query {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                query.insert(percent_decode(k), percent_decode(v));
            }
        }
    }

    let mut headers = HashMap::new();
    let mut total_header_bytes = first_line.len();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(|_| (400, "读取请求头失败"))?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        total_header_bytes += n;
        if total_header_bytes > MAX_HTTP_HEADER {
            return Err((413, "请求头超过上限"));
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let content_length = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > MAX_HTTP_BODY {
        return Err((413, "请求体超过上限"));
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|_| (400, "读取请求体失败"))?;
    }

    Ok(Some(HttpRequest {
        method,
        path: raw_path.to_string(),
        query,
        headers,
        body,
    }))
}

fn write_http_response(stream: &mut TcpStream, resp: &HttpResponse) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n",
        resp.status,
        resp.reason,
        resp.content_type,
        resp.body.len()
    );
    for (k, v) in &resp.extra_headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&resp.body)?;
    stream.flush()
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
                && let Ok(val) = u8::from_str_radix(hex_str, 16)
            {
                out.push(val);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.as_bytes().iter().zip(b.as_bytes().iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn extract_token(req: &HttpRequest) -> Option<String> {
    if let Some(auth) = req.headers.get("authorization") {
        if let Some(token) = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
        {
            return Some(token.trim().to_string());
        }
    }
    if let Some(token) = req.query.get("token") {
        return Some(token.clone());
    }
    if let Some(cookie) = req.headers.get("cookie") {
        for part in cookie.split(';') {
            if let Some((k, v)) = part.trim().split_once('=')
                && k.trim() == "rustcom_token"
            {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn web_cookie_value(config: &RemoteConfig) -> String {
    // Deterministic 128-bit FNV-1a digest over token + password so changing either invalidates cookies.
    fn fnv(seed: u64, parts: &[&[u8]]) -> u64 {
        let mut h = seed;
        for part in parts {
            for &b in *part {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01B3);
            }
            h ^= 0xff;
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
        h
    }
    let a = fnv(
        0xcbf2_9ce4_8422_2325,
        &[config.token.as_bytes(), config.web_password.as_bytes()],
    );
    let b = fnv(
        0x8422_2325_cbf2_9ce4,
        &[config.web_password.as_bytes(), config.token.as_bytes()],
    );
    format!("{a:016x}{b:016x}")
}

fn extract_cookie<'a>(req: &'a HttpRequest, name: &str) -> Option<&'a str> {
    let cookie = req.headers.get("cookie")?;
    for part in cookie.split(';') {
        if let Some((k, v)) = part.trim().split_once('=')
            && k.trim() == name
        {
            return Some(v.trim());
        }
    }
    None
}

fn is_mcp_authorized(req: &HttpRequest, expected_token: &str) -> bool {
    extract_token(req)
        .as_deref()
        .is_some_and(|provided| constant_time_eq(provided, expected_token))
}

fn is_web_authorized(req: &HttpRequest, config: &RemoteConfig) -> bool {
    if config.web_password.is_empty() {
        return true;
    }
    if is_mcp_authorized(req, &config.token) {
        return true;
    }
    let expected = web_cookie_value(config);
    extract_cookie(req, "rustcom_web")
        .is_some_and(|provided| constant_time_eq(provided, &expected))
}

fn dispatch_request(req: &HttpRequest, shared: &SharedState) -> HttpResponse {
    let config = shared
        .config
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    // Web UI root is always reachable so browsers can open directly (no password) or show the password gate.
    if req.method == "GET" && (req.path == "/" || req.path == "/index.html") {
        let mut resp = HttpResponse::html(WEB_MONITOR_HTML);
        if let Some(qtok) = req.query.get("token")
            && constant_time_eq(qtok, &config.token)
        {
            resp = resp.with_header(
                "Set-Cookie",
                format!("rustcom_token={}; Path=/; HttpOnly; SameSite=Strict", config.token),
            );
        }
        return resp;
    }

    if req.method == "POST" && req.path == "/api/auth" {
        if config.web_password.is_empty() {
            return HttpResponse::json(200, &json!({ "ok": true }));
        }
        let parsed: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let provided = parsed
            .get("password")
            .or_else(|| parsed.get("token"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if constant_time_eq(provided, &config.web_password)
            || constant_time_eq(provided, &config.token)
        {
            let cookie_val = web_cookie_value(&config);
            return HttpResponse::json(200, &json!({ "ok": true })).with_header(
                "Set-Cookie",
                format!("rustcom_web={cookie_val}; Path=/; HttpOnly; SameSite=Strict"),
            );
        }
        return HttpResponse::json(401, &json!({ "ok": false, "error": "密码错误" }));
    }

    if req.method == "POST" && req.path == "/api/logout" {
        return HttpResponse::json(200, &json!({ "ok": true }))
            .with_header(
                "Set-Cookie",
                "rustcom_web=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict",
            )
            .with_header(
                "Set-Cookie",
                "rustcom_token=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict",
            );
    }

    let is_mcp = req.path == "/mcp";
    if is_mcp {
        if !is_mcp_authorized(req, &config.token) {
            return HttpResponse::json(
                401,
                &json!({ "error": "未授权，请提供有效的 Bearer Token" }),
            );
        }
    } else if !is_web_authorized(req, &config) {
        return HttpResponse::json(401, &json!({ "error": "未授权，请输入 Web 访问密码" }));
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/mcp") => handle_mcp(req, &config, shared),
        ("GET", "/mcp") => HttpResponse::json(
            200,
            &json!({
                "name": "rustcom",
                "protocol": "mcp-streamable-http",
                "endpoint": "/mcp"
            }),
        ),
        ("GET", "/api/state") => {
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            HttpResponse::json(
                200,
                &json!({
                    "status": snap.status,
                    "connected": snap.connected,
                    "port": snap.port,
                    "baud": snap.baud,
                    "frame": snap.frame,
                    "rx": snap.rx,
                    "tx": snap.tx,
                    "theme": snap.theme,
                    "allow_write": config.allow_write,
                    "auth_required": !config.web_password.is_empty(),
                    "ports": snap.ports,
                    "notices_unread": snap.notices.iter().filter(|n| n.unread).count(),
                }),
            )
        }
        ("GET", "/api/logs") => {
            let after = req
                .query
                .get("after")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let limit = req
                .query
                .get("limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(300)
                .min(MAX_SNAPSHOT_LOGS);
            let dir = req
                .query
                .get("dir")
                .map(String::as_str)
                .unwrap_or("all");
            let needle = req
                .query
                .get("q")
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let filtered: Vec<&LogRecord> = snap
                .logs
                .iter()
                .filter(|r| r.rev > after)
                .filter(|r| dir == "all" || r.dir == dir)
                .filter(|r| {
                    needle.is_empty()
                        || r.text.to_ascii_lowercase().contains(&needle)
                        || r.hex.to_ascii_lowercase().contains(&needle)
                })
                .collect();
            let start = filtered.len().saturating_sub(limit);
            let slice = &filtered[start..];
            let latest_seq = snap.logs.iter().map(|r| r.rev).max().unwrap_or(0);
            let first_seq = snap.logs.first().map(|r| r.seq).unwrap_or(0);
            HttpResponse::json(
                200,
                &json!({
                    "latest_seq": latest_seq,
                    "first_seq": first_seq,
                    "total_blocks": snap.logs.len(),
                    "logs": slice,
                }),
            )
        }
        ("POST", "/api/send") => {
            if !config.allow_write {
                return HttpResponse::json(
                    403,
                    &json!({ "ok": false, "error": "当前为只读模式，请在 RustCOM 全局设置中开启「允许写入与发送」" }),
                );
            }
            let body: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(_) => return HttpResponse::json(400, &json!({ "ok": false, "error": "JSON 格式无效" })),
            };
            let payload = body
                .get("payload")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let hex = body.get("hex").and_then(Value::as_bool).unwrap_or(false);
            let ending = parse_ending(body.get("ending").and_then(Value::as_str).unwrap_or("none"));
            match send_serial_command(shared, payload, hex, ending) {
                Ok(sent) => HttpResponse::json(200, &json!({ "ok": true, "bytes": sent })),
                Err(err) => HttpResponse::json(400, &json!({ "ok": false, "error": err })),
            }
        }
        ("GET", "/api/notices") => {
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            HttpResponse::json(200, &json!({ "notices": snap.notices }))
        }
        ("GET", "/api/bookmarks") => {
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            HttpResponse::json(200, &json!({ "bookmarks": snap.bookmarks }))
        }
        ("GET", "/api/history") => {
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let files = snap
                .history_dir
                .as_deref()
                .map(|dir| collect_history_files(dir, 100))
                .unwrap_or_default();
            HttpResponse::json(200, &json!({ "files": files }))
        }
        ("GET", "/api/history/read") => {
            let rel = req
                .query
                .get("path")
                .map(String::as_str)
                .unwrap_or("");
            let max_bytes = req
                .query
                .get("max_bytes")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(32768)
                .clamp(256, 65536);
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            match snap.history_dir.as_deref() {
                Some(dir) => match read_history_file(dir, rel, max_bytes) {
                    Ok(content) => HttpResponse::json(
                        200,
                        &json!({ "ok": true, "path": rel, "content": content }),
                    ),
                    Err(err) => HttpResponse::json(400, &json!({ "ok": false, "error": err })),
                },
                None => HttpResponse::json(400, &json!({ "ok": false, "error": "历史目录不可用" })),
            }
        }
        ("GET", "/api/plugins") => {
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let tools: Vec<Value> = snap
                .plugin_tools
                .iter()
                .filter(|t| t.read_only || config.allow_write)
                .map(|t| {
                    json!({
                        "name": t.tool_name,
                        "plugin_id": t.plugin_id,
                        "description": t.description,
                        "read_only": t.read_only,
                        "input_schema": t.input_schema.clone().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                    })
                })
                .collect();
            HttpResponse::json(200, &json!({ "tools": tools }))
        }
        ("POST", "/api/plugins/call") => {
            let body: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(_) => return HttpResponse::json(400, &json!({ "ok": false, "error": "JSON 格式无效" })),
            };
            let tool_name = body
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = body
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let Some(tool) = snap.plugin_tools.iter().find(|t| t.tool_name == tool_name) else {
                return HttpResponse::json(404, &json!({ "ok": false, "error": "未找到对应插件工具" }));
            };
            if !tool.read_only && !config.allow_write {
                return HttpResponse::json(
                    403,
                    &json!({ "ok": false, "error": "当前为只读模式，请在 RustCOM 全局设置中开启「允许写入与发送」" }),
                );
            }
            let input = serde_json::to_string(&args).unwrap_or_else(|_| "{}".into());
            match invoke_plugin_command(shared, tool.plugin_id.clone(), tool.command.clone(), input)
            {
                Ok(output) => HttpResponse::json(200, &json!({ "ok": true, "output": output })),
                Err(err) => HttpResponse::json(400, &json!({ "ok": false, "error": err })),
            }
        }
        _ => HttpResponse::json(404, &json!({ "error": "未找到接口" })),
    }
}

fn parse_ending(raw: &str) -> usize {
    match raw.to_ascii_lowercase().as_str() {
        "lf" => 1,
        "cr" => 2,
        "crlf" => 3,
        _ => 0,
    }
}

fn send_serial_command(
    shared: &SharedState,
    payload: String,
    hex: bool,
    ending: usize,
) -> Result<usize, String> {
    let (tx, rx) = mpsc::channel();
    shared
        .cmd_tx
        .send(RemoteCommand::SendSerial {
            payload,
            hex,
            ending,
            reply: tx,
        })
        .map_err(|_| "RustCOM 主界面未就绪".to_string())?;
    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|_| "串口发送超时".to_string())?
}

fn invoke_plugin_command(
    shared: &SharedState,
    plugin_id: String,
    command: String,
    input: String,
) -> Result<String, String> {
    let (tx, rx) = mpsc::channel();
    shared
        .cmd_tx
        .send(RemoteCommand::InvokePlugin {
            plugin_id,
            command,
            input,
            reply: tx,
        })
        .map_err(|_| "RustCOM 主界面未就绪".to_string())?;
    rx.recv_timeout(Duration::from_secs(62))
        .map_err(|_| "插件命令执行超时".to_string())?
}

fn handle_mcp(req: &HttpRequest, config: &RemoteConfig, shared: &SharedState) -> HttpResponse {
    let rpc: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(_) => {
            return HttpResponse::json(
                400,
                &json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": "Parse error" }
                }),
            );
        }
    };

    let method = rpc.get("method").and_then(Value::as_str).unwrap_or("");
    let id = rpc.get("id").cloned();

    // JSON-RPC notification (no id)
    if id.is_none() || method == "notifications/initialized" {
        return HttpResponse::empty(202);
    }
    let id = id.unwrap();

    match method {
        "initialize" => {
            let client_ver = rpc
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2024-11-05");
            HttpResponse::json(
                200,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": client_ver,
                        "capabilities": {
                            "tools": {}
                        },
                        "serverInfo": {
                            "name": "rustcom",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                }),
            )
        }
        "ping" => HttpResponse::json(
            200,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            }),
        ),
        "tools/list" => {
            let snap = shared
                .snapshot
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let tools = list_mcp_tools(config, &snap);
            HttpResponse::json(
                200,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "tools": tools }
                }),
            )
        }
        "tools/call" => {
            let name = rpc
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = rpc
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let (text, is_error) = call_mcp_tool(name, &args, config, shared);
            HttpResponse::json(
                200,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": text }],
                        "isError": is_error
                    }
                }),
            )
        }
        _ => HttpResponse::json(
            200,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        ),
    }
}

fn list_mcp_tools(config: &RemoteConfig, snap: &RemoteSnapshot) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "serial_list_ports",
            "description": "列出当前 RustCOM 扫描到的串口设备列表（端口名、设备详情、类型与厂商）",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "serial_status",
            "description": "获取当前串口连接状态、端口名、波特率、帧格式及 RX/TX 字节统计",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "serial_read_logs",
            "description": "读取当前串口缓存中的近期收发日志，支持方向、关键词筛选及文本/HEX 格式",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "返回条数上限（1..=500，默认 100）" },
                    "direction": { "type": "string", "enum": ["all", "rx", "tx"], "description": "筛选方向" },
                    "query": { "type": "string", "description": "按关键词筛选（不区分大小写）" },
                    "format": { "type": "string", "enum": ["text", "hex", "both"], "description": "输出格式" }
                }
            }
        }),
        json!({
            "name": "history_list",
            "description": "列出 RustCOM 历史目录中保存的串口及插件日志文件",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "返回文件数上限（默认 50）" }
                }
            }
        }),
        json!({
            "name": "history_read",
            "description": "读取指定历史日志文件的片段内容（仅允许读取 RustCOM 历史目录内的文件）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "由 history_list 返回的相对路径" },
                    "max_bytes": { "type": "integer", "description": "最多读取字节数（默认 16384，最大 65536）" }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "notify_list",
            "description": "获取 RustCOM 右侧通知中心的近期告警与状态通知",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "返回条数上限（默认 50）" }
                }
            }
        }),
        json!({
            "name": "bookmarks_list",
            "description": "获取当前串口及插件保存的书签列表",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "返回条数上限（默认 50）" }
                }
            }
        }),
    ];

    if config.allow_write {
        tools.push(json!({
            "name": "serial_send",
            "description": "向当前已连接的串口发送文本或 HEX 数据（仅在全局开启「允许写入与发送」时可用）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "payload": { "type": "string", "description": "发送内容（文本或 HEX 字节串）" },
                    "hex": { "type": "boolean", "description": "是否按 HEX 解析发送内容" },
                    "ending": { "type": "string", "enum": ["none", "lf", "cr", "crlf"], "description": "文本模式下的行尾符" }
                },
                "required": ["payload"]
            }
        }));
    }

    for tool in &snap.plugin_tools {
        if !tool.read_only && !config.allow_write {
            continue;
        }
        let schema = tool
            .input_schema
            .clone()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        tools.push(json!({
            "name": tool.tool_name,
            "description": tool.description,
            "inputSchema": schema
        }));
    }

    tools
}

fn call_mcp_tool(
    name: &str,
    args: &Value,
    config: &RemoteConfig,
    shared: &SharedState,
) -> (String, bool) {
    let snap = shared
        .snapshot
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    match name {
        "serial_list_ports" => (
            serde_json::to_string_pretty(&snap.ports).unwrap_or_else(|_| "[]".into()),
            false,
        ),
        "serial_status" => (
            serde_json::to_string_pretty(&json!({
                "status": snap.status,
                "connected": snap.connected,
                "port": snap.port,
                "baud": snap.baud,
                "frame": snap.frame,
                "rx_bytes": snap.rx,
                "tx_bytes": snap.tx,
                "allow_write": config.allow_write
            }))
            .unwrap_or_else(|_| "{}".into()),
            false,
        ),
        "serial_read_logs" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500) as usize;
            let direction = args
                .get("direction")
                .and_then(Value::as_str)
                .unwrap_or("all");
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let format = args
                .get("format")
                .and_then(Value::as_str)
                .unwrap_or("text");
            let filtered: Vec<&LogRecord> = snap
                .logs
                .iter()
                .filter(|r| direction == "all" || r.dir == direction)
                .filter(|r| {
                    query.is_empty()
                        || r.text.to_ascii_lowercase().contains(&query)
                        || r.hex.to_ascii_lowercase().contains(&query)
                })
                .collect();
            let start = filtered.len().saturating_sub(limit);
            let rows: Vec<Value> = filtered[start..]
                .iter()
                .map(|r| match format {
                    "hex" => json!({
                        "seq": r.seq, "dir": r.dir, "elapsed_ms": r.elapsed_ms, "bytes": r.bytes, "hex": r.hex
                    }),
                    "both" => json!({
                        "seq": r.seq, "dir": r.dir, "elapsed_ms": r.elapsed_ms, "bytes": r.bytes, "text": r.text, "hex": r.hex
                    }),
                    _ => json!({
                        "seq": r.seq, "dir": r.dir, "elapsed_ms": r.elapsed_ms, "bytes": r.bytes, "text": r.text
                    }),
                })
                .collect();
            (
                serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".into()),
                false,
            )
        }
        "history_list" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            match snap.history_dir.as_deref() {
                Some(dir) => {
                    let list = collect_history_files(dir, limit);
                    (
                        serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()),
                        false,
                    )
                }
                None => ("历史目录不可用".into(), true),
            }
        }
        "history_read" => {
            let rel = args.get("path").and_then(Value::as_str).unwrap_or("");
            let max_bytes = args
                .get("max_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(16384)
                .clamp(256, 65536) as usize;
            match snap.history_dir.as_deref() {
                Some(dir) => match read_history_file(dir, rel, max_bytes) {
                    Ok(content) => (content, false),
                    Err(err) => (err, true),
                },
                None => ("历史目录不可用".into(), true),
            }
        }
        "notify_list" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 100) as usize;
            let items: Vec<&NoticeSummary> = snap.notices.iter().take(limit).collect();
            (
                serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into()),
                false,
            )
        }
        "bookmarks_list" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let items: Vec<&BookmarkSummary> = snap.bookmarks.iter().take(limit).collect();
            (
                serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into()),
                false,
            )
        }
        "serial_send" => {
            if !config.allow_write {
                return (
                    "当前处于只读模式，请在 RustCOM 全局设置中开启「允许写入与发送」".into(),
                    true,
                );
            }
            let payload = args
                .get("payload")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let hex = args.get("hex").and_then(Value::as_bool).unwrap_or(false);
            let ending = parse_ending(args.get("ending").and_then(Value::as_str).unwrap_or("none"));
            match send_serial_command(shared, payload, hex, ending) {
                Ok(n) => (format!("已发送 {n} 字节"), false),
                Err(err) => (err, true),
            }
        }
        other => {
            let Some(tool) = snap.plugin_tools.iter().find(|t| t.tool_name == other) else {
                return (format!("未知工具：{other}"), true);
            };
            if !tool.read_only && !config.allow_write {
                return (
                    "该插件工具需要写入权限，请在 RustCOM 全局设置中开启「允许写入与发送」".into(),
                    true,
                );
            }
            let input = serde_json::to_string(args).unwrap_or_else(|_| "{}".into());
            match invoke_plugin_command(shared, tool.plugin_id.clone(), tool.command.clone(), input)
            {
                Ok(out) => (out, false),
                Err(err) => (err, true),
            }
        }
    }
}

fn collect_history_files(root: &Path, limit: usize) -> Vec<Value> {
    let mut found: Vec<(SystemTime, String, u64)> = Vec::new();
    collect_dir_recursive(root, root, 0, &mut found);
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found
        .into_iter()
        .take(limit)
        .map(|(_, rel, size)| json!({ "path": rel, "size": size }))
        .collect()
}

fn collect_dir_recursive(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<(SystemTime, String, u64)>,
) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_dir_recursive(root, &path, depth + 1, out);
        } else if meta.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                let modified = meta.modified().unwrap_or(UNIX_EPOCH);
                out.push((modified, rel_str, meta.len()));
            }
        }
    }
}

fn read_history_file(root: &Path, rel: &str, max_bytes: usize) -> Result<String, String> {
    if rel.trim().is_empty() || rel.contains("..") || rel.starts_with('/') || rel.starts_with('\\') {
        return Err("无效的历史文件路径".into());
    }
    let canon_root = root.canonicalize().map_err(|_| "历史目录不存在".to_string())?;
    let target = canon_root.join(rel);
    let canon_target = target
        .canonicalize()
        .map_err(|_| "历史文件不存在".to_string())?;
    if !canon_target.starts_with(&canon_root) || !canon_target.is_file() {
        return Err("拒绝访问历史目录之外的路径".into());
    }
    let file = fs::File::open(&canon_target).map_err(|e| format!("无法打开文件：{e}"))?;
    let mut buf = Vec::new();
    file.take(max_bytes as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取失败：{e}"))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

const WEB_MONITOR_HTML: &str = r##"<!doctype html>
<html lang="zh-CN" data-theme="dark">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>RustCOM · Web 监控</title>
<style>
:root[data-theme="dark"]{
  --bg:#0b0f14;--panel:#121720;--panel-2:#18202c;--panel-hover:#161d28;--line:#232d3b;
  --text:#e6edf5;--dim:#8b99ab;--muted:#647284;
  --green:#38a169;--green-fg:#4ade80;--green-soft:rgba(56,161,105,.16);--rx-bg:rgba(56,161,105,.04);
  --blue:#3b82f6;--blue-fg:#60a5fa;--blue-soft:rgba(59,130,246,.16);--tx-bg:rgba(59,130,246,.07);
  --amber:#f59e0b;--mark-bg:rgba(245,158,11,.28);--red:#ef4444;
}
:root[data-theme="light"]{
  --bg:#f6f8fb;--panel:#ffffff;--panel-2:#eef2f7;--panel-hover:#f1f5f9;--line:#d8e1ec;
  --text:#161e29;--dim:#5b697b;--muted:#8291a4;
  --green:#16a34a;--green-fg:#15803d;--green-soft:rgba(22,163,74,.13);--rx-bg:rgba(22,163,74,.03);
  --blue:#2563eb;--blue-fg:#1d4ed8;--blue-soft:rgba(37,99,235,.12);--tx-bg:rgba(37,99,235,.05);
  --amber:#d97706;--mark-bg:rgba(245,158,11,.32);--red:#dc2626;
}
*{box-sizing:border-box;-webkit-tap-highlight-color:transparent}
html,body{margin:0;padding:0;height:100%;background:var(--bg);color:var(--text);font:13.5px/1.45 -apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif;-webkit-text-size-adjust:100%;overflow:hidden}
.mono{font-family:"JetBrains Mono","Cascadia Mono",Consolas,"SFMono-Regular",Menlo,ui-monospace,monospace}
.app{display:flex;flex-direction:column;height:100vh;height:100dvh;padding-top:env(safe-area-inset-top,0px)}
.hidden{display:none!important}

/* Top Header */
header{display:flex;align-items:center;gap:8px;padding:7px 12px;background:var(--panel);border-bottom:1px solid var(--line);min-height:44px;flex-shrink:0}
.brand{font-weight:700;font-size:14px;display:flex;align-items:center;gap:6px;white-space:nowrap}
.dot{width:8px;height:8px;border-radius:50%;background:var(--muted);flex-shrink:0;transition:background .2s}
.dot.on{background:var(--green-fg);box-shadow:0 0 8px var(--green)}
.conn-pill{font-size:12px;padding:3px 8px;border-radius:6px;background:var(--panel-2);border:1px solid var(--line);color:var(--text);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;max-width:44vw}
.spacer{flex:1;min-width:2px}
.traffic{display:flex;align-items:center;gap:8px;font-size:11.5px;white-space:nowrap}
.rx-c{color:var(--green-fg)}
.tx-c{color:var(--blue-fg)}
.icon-btn{appearance:none;border:1px solid var(--line);background:var(--panel-2);color:var(--text);height:28px;padding:0 9px;border-radius:6px;font-size:12px;cursor:pointer;display:inline-flex;align-items:center;justify-content:center;white-space:nowrap;flex-shrink:0}
.icon-btn:active{opacity:.75}

/* Navigation Tabs */
.tabs{display:flex;align-items:stretch;gap:2px;padding:0 8px;background:var(--panel);border-bottom:1px solid var(--line);overflow-x:auto;scrollbar-width:none;flex-shrink:0}
.tabs::-webkit-scrollbar{display:none}
.tab{appearance:none;border:none;border-bottom:2px solid transparent;background:transparent;color:var(--dim);padding:8px 11px;font-size:13px;cursor:pointer;white-space:nowrap;display:inline-flex;align-items:center;gap:4px}
.tab.active{color:var(--green-fg);border-bottom-color:var(--green-fg);font-weight:600}
.badge{padding:1px 5px;border-radius:10px;background:var(--green);color:#fff;font-size:10.5px;line-height:1.25;font-weight:600}

/* Views & Controls */
.view{flex:1;display:flex;flex-direction:column;min-height:0;position:relative}
.ctrl-bar{display:flex;flex-direction:column;gap:6px;padding:7px 10px;background:var(--panel);border-bottom:1px solid var(--line);flex-shrink:0}
.ctrl-strip{display:flex;align-items:center;gap:6px;overflow-x:auto;scrollbar-width:none}
.ctrl-strip::-webkit-scrollbar{display:none}
.seg{display:inline-flex;background:var(--bg);border:1px solid var(--line);border-radius:6px;padding:1px;flex-shrink:0}
.seg button{appearance:none;border:none;background:transparent;color:var(--dim);padding:4px 9px;border-radius:5px;font-size:12px;cursor:pointer;white-space:nowrap}
.seg button.active{background:var(--green-soft);color:var(--green-fg);font-weight:600}
button.chip{appearance:none;border:1px solid var(--line);background:var(--panel-2);color:var(--dim);padding:4px 9px;border-radius:6px;font-size:12px;cursor:pointer;white-space:nowrap;flex-shrink:0}
button.chip.active{background:var(--green-soft);border-color:var(--green);color:var(--green-fg);font-weight:600}
button.primary{appearance:none;border:1px solid var(--green);background:var(--green);color:#fff;padding:6px 13px;border-radius:6px;font-size:12.5px;font-weight:600;cursor:pointer;white-space:nowrap;flex-shrink:0}
button:disabled{opacity:.45;cursor:not-allowed}

.search-row{display:flex;align-items:center;gap:6px;position:relative}
.search-wrap{flex:1;position:relative;display:flex;align-items:center}
.search-wrap input{width:100%;height:30px;background:var(--bg);color:var(--text);border:1px solid var(--line);border-radius:6px;padding:0 56px 0 10px;font-size:12.5px;outline:none}
.search-wrap input:focus{border-color:var(--green)}
.search-clear{position:absolute;right:6px;appearance:none;border:none;background:transparent;color:var(--dim);font-size:13px;padding:2px 6px;cursor:pointer}
.search-count{font-size:11px;color:var(--dim);white-space:nowrap}

/* Terminal Stream */
main.terminal{flex:1;overflow-y:auto;overflow-x:hidden;padding:4px 0;background:var(--bg);-webkit-overflow-scrolling:touch}
main.terminal.nowrap{overflow-x:auto}
.blk{border-left:2.5px solid var(--green);padding:4px 10px 4px 9px;border-bottom:1px solid rgba(128,128,128,.08);background:var(--rx-bg);cursor:pointer;transition:background .1s}
.blk.tx{border-left-color:var(--blue);background:var(--tx-bg)}
.blk:hover{background:var(--panel-hover)}
.blk.open{background:var(--panel)}

/* Desktop (>= 640px): horizontal table-like row */
.blk-Grid{display:grid;grid-template-columns:auto 26px minmax(0,1fr) auto;gap:0 8px;align-items:baseline}
.b-time{color:var(--dim);font-size:11.5px;white-space:nowrap;user-select:none}
.b-dir{font-size:11px;font-weight:700;color:var(--green-fg);user-select:none}
.blk.tx .b-dir{color:var(--blue-fg)}
.b-lines{min-width:0;font-size:12.5px;line-height:1.48;color:var(--text)}
.b-line{white-space:pre-wrap;word-break:break-all;min-height:1.4em}
.nowrap .b-line{white-space:pre;word-break:normal}
.b-line.empty-line{color:var(--muted);font-style:italic}
.b-bytes{color:var(--muted);font-size:11px;white-space:nowrap;user-select:none}
.notime .b-time{display:none}
.notime .blk-Grid{grid-template-columns:26px minmax(0,1fr) auto}

/* Inline Expanded Hex & Actions Drawer */
.b-detail{margin-top:6px;padding:7px 9px;border-radius:6px;background:var(--bg);border:1px solid var(--line);cursor:default}
.b-detail-bar{display:flex;align-items:center;gap:6px;margin-bottom:5px;flex-wrap:wrap}
.b-detail-title{font-size:11px;color:var(--dim);margin-right:auto}
.b-hex{font-size:11.5px;line-height:1.55;color:var(--dim);white-space:pre-wrap;word-break:break-all;user-select:text}

mark{background:var(--mark-bg);color:inherit;border-radius:2px;padding:0 1px}

/* Floating Jump-to-Bottom Pill */
.jump-btn{position:absolute;right:14px;bottom:58px;z-index:8;appearance:none;border:1px solid var(--green);background:var(--panel);color:var(--green-fg);padding:6px 12px;border-radius:999px;font-size:12px;font-weight:600;box-shadow:0 4px 14px rgba(0,0,0,.35);cursor:pointer}

/* Footer Send Bar */
footer{padding:8px 10px calc(8px + env(safe-area-inset-bottom,0px));background:var(--panel);border-top:1px solid var(--line);display:flex;gap:6px;align-items:center;flex-shrink:0}
footer select,footer input{height:34px;background:var(--bg);color:var(--text);border:1px solid var(--line);border-radius:6px;padding:0 8px;font-size:13px;outline:none}
footer input:focus,footer select:focus{border-color:var(--green)}
footer .tx-input{flex:1;min-width:0}
.ro-note{color:var(--dim);font-size:12px;line-height:1.35}

/* Secondary Tab Lists */
.list-pane{flex:1;overflow-y:auto;padding:10px;display:flex;flex-direction:column;gap:8px;-webkit-overflow-scrolling:touch}
.card{padding:10px 12px;border-radius:8px;background:var(--panel);border:1px solid var(--line);display:flex;flex-direction:column;gap:5px}
.card.unread{border-left:3px solid var(--green-fg)}
.card.active-port{border-color:var(--green)}
.card.clickable{cursor:pointer}
.card.clickable:active,.card.clickable:hover{background:var(--panel-2)}
.card-title{font-weight:600;font-size:13px;display:flex;justify-content:space-between;gap:8px;align-items:center}
.card-meta{font-size:11px;color:var(--dim)}
.card-tag{font-size:10.5px;padding:1px 6px;border-radius:4px;background:var(--panel-2);border:1px solid var(--line);color:var(--dim);white-space:nowrap}
.card-tag.on{background:var(--green-soft);border-color:var(--green);color:var(--green-fg)}
.card-body{font-size:12px;color:var(--text);white-space:pre-wrap;word-break:break-word}
.empty{color:var(--dim);text-align:center;padding:44px 16px;font-size:13px}

.file-view{flex:1;display:flex;flex-direction:column;min-height:0}
.file-bar{display:flex;align-items:center;gap:8px;padding:7px 10px;background:var(--panel);border-bottom:1px solid var(--line)}
.file-name{flex:1;font-size:12px;color:var(--dim);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.file-content{flex:1;overflow:auto;margin:0;padding:10px 12px;font-size:12px;line-height:1.5;white-space:pre-wrap;word-break:break-all;background:var(--bg);-webkit-overflow-scrolling:touch}
.tool-args{width:100%;min-height:60px;background:var(--bg);color:var(--text);border:1px solid var(--line);border-radius:6px;padding:6px 8px;font-size:12.5px;resize:vertical}
.tool-out{margin:4px 0 0;padding:8px;border-radius:6px;background:var(--bg);border:1px solid var(--line);font-size:12px;line-height:1.45;white-space:pre-wrap;word-break:break-all;max-height:220px;overflow:auto}

/* Auth Gate & Toast */
.gate{position:fixed;inset:0;background:var(--bg);display:flex;align-items:center;justify-content:center;padding:20px;z-index:30}
.gate-box{width:100%;max-width:360px;background:var(--panel);border:1px solid var(--line);border-radius:12px;padding:20px;display:flex;flex-direction:column;gap:12px}
.gate-box h2{margin:0;font-size:16px}
.gate-box p{margin:0;color:var(--dim);font-size:12.5px}
.gate-box input{height:38px;background:var(--bg);color:var(--text);border:1px solid var(--line);border-radius:7px;padding:0 10px;font-size:16px;outline:none}
.gate-box input:focus{border-color:var(--green)}
.err{color:var(--red);font-size:12px;min-height:16px}
.toast{position:fixed;left:50%;bottom:calc(68px + env(safe-area-inset-bottom,0px));transform:translateX(-50%);background:var(--panel-2);color:var(--text);border:1px solid var(--line);padding:6px 14px;border-radius:999px;font-size:12px;box-shadow:0 4px 16px rgba(0,0,0,.35);z-index:40;pointer-events:none;opacity:0;transition:opacity .18s}
.toast.show{opacity:1}

/* Mobile Layout (< 640px): stack micro-meta above 100% full-width log lines! */
@media (max-width:639px){
  header{padding:6px 10px;gap:6px}
  .brand span.brand-text{display:none}
  .conn-pill{max-width:50vw;font-size:11.5px;padding:3px 7px}
  .traffic{font-size:11px;gap:6px}
  .blk{padding:5px 8px 5px 8px}
  .blk-Grid{display:flex;flex-direction:column;gap:2px}
  .b-head-m{display:flex;align-items:center;gap:6px;font-size:10.5px;line-height:1.2}
  .notime .b-time{display:none}
  .b-lines{width:100%;font-size:12px;line-height:1.45}
  .search-wrap input,footer input,footer select,.tool-args{font-size:16px}
  .search-wrap input{height:34px}
}
@media (min-width:640px){
  .b-head-m{display:contents}
}
</style>
</head>
<body>
<div id="gate" class="gate hidden">
  <div class="gate-box">
    <h2>RustCOM Web 监控</h2>
    <p>请输入在 RustCOM 全局设置「服务」中配置的 Web 访问密码。</p>
    <input id="tokenInput" type="password" placeholder="输入访问密码" autocomplete="off">
    <div id="gateErr" class="err"></div>
    <button id="loginBtn" class="primary" style="height:38px">验证并进入</button>
  </div>
</div>

<div id="toast" class="toast"></div>

<div class="app">
  <header>
    <div class="brand"><span id="connDot" class="dot"></span><span class="brand-text">RustCOM</span></div>
    <span id="connPill" class="conn-pill mono">未连接</span>
    <div class="spacer"></div>
    <div class="traffic mono">
      <span id="rxStat" class="rx-c">↓ 0 B</span>
      <span id="txStat" class="tx-c">↑ 0 B</span>
    </div>
    <button id="themeBtn" class="icon-btn" title="切换明暗主题">主题</button>
    <button id="logoutBtn" class="icon-btn hidden">退出</button>
  </header>

  <nav class="tabs">
    <button class="tab active" data-tab="serial">串口</button>
    <button class="tab" data-tab="history">历史</button>
    <button class="tab" data-tab="notices">通知<span id="noticeBadge" class="badge hidden">0</span></button>
    <button class="tab" data-tab="bookmarks">书签</button>
    <button class="tab" data-tab="ports">设备</button>
    <button id="pluginTabBtn" class="tab hidden" data-tab="plugins">插件</button>
  </nav>

  <section id="view-serial" class="view">
    <div class="ctrl-bar">
      <div class="ctrl-strip">
        <div class="seg">
          <button id="dirAll" class="active">全部</button>
          <button id="dirRx">RX</button>
          <button id="dirTx">TX</button>
        </div>
        <div class="seg">
          <button id="fmtText" class="active">文本</button>
          <button id="fmtHex">HEX</button>
        </div>
        <button id="wrapBtn" class="chip active">换行</button>
        <button id="timeBtn" class="chip active">时间</button>
        <button id="followBtn" class="chip active">跟随</button>
        <button id="clearBtn" class="chip">清屏</button>
      </div>
      <div class="search-row">
        <div class="search-wrap">
          <input id="searchInput" type="search" placeholder="筛选日志内容" autocomplete="off">
          <button id="searchClearBtn" class="search-clear hidden" title="清除筛选">✕</button>
        </div>
        <span id="searchCount" class="search-count mono hidden"></span>
      </div>
    </div>

    <main id="logList" class="terminal mono"><div id="emptyHint" class="empty">暂无串口日志数据</div></main>
    <button id="jumpBtn" class="jump-btn hidden">↓ 最新日志</button>

    <footer id="sendBar" class="hidden">
      <button id="txHexBtn" class="chip" style="height:34px">HEX</button>
      <select id="endingSel" class="mono">
        <option value="none">无行尾</option>
        <option value="lf">LF</option>
        <option value="cr">CR</option>
        <option value="crlf">CRLF</option>
      </select>
      <input id="txInput" class="tx-input mono" placeholder="输入发送内容">
      <button id="sendBtn" class="primary" style="height:34px">发送</button>
    </footer>
    <footer id="roBar"><span class="ro-note">只读监控模式（可在全局设置「服务」中开启写入与发送）</span></footer>
  </section>

  <section id="view-history" class="view hidden">
    <div id="historyListWrap" class="view">
      <div class="ctrl-bar" style="flex-direction:row;align-items:center">
        <span class="card-meta">串口与插件归档日志</span>
        <div class="spacer"></div>
        <button id="historyRefreshBtn" class="chip">刷新</button>
      </div>
      <div id="historyList" class="list-pane"><div class="empty">暂无历史文件</div></div>
    </div>
    <div id="historyViewer" class="file-view hidden">
      <div class="file-bar">
        <button id="historyBackBtn" class="chip">← 返回</button>
        <span id="historyFileName" class="file-name mono"></span>
        <button id="historyCopyBtn" class="chip">复制</button>
      </div>
      <pre id="historyContent" class="file-content mono"></pre>
    </div>
  </section>

  <section id="view-notices" class="view hidden">
    <div class="ctrl-bar" style="flex-direction:row;align-items:center">
      <span class="card-meta">通知与异常告警</span>
      <div class="spacer"></div>
      <button id="noticesRefreshBtn" class="chip">刷新</button>
    </div>
    <div id="noticesList" class="list-pane"><div class="empty">暂无通知</div></div>
  </section>

  <section id="view-bookmarks" class="view hidden">
    <div class="ctrl-bar" style="flex-direction:row;align-items:center">
      <span class="card-meta">已保存的串口与插件书签</span>
      <div class="spacer"></div>
      <button id="bookmarksRefreshBtn" class="chip">刷新</button>
    </div>
    <div id="bookmarksList" class="list-pane"><div class="empty">暂无书签</div></div>
  </section>

  <section id="view-ports" class="view hidden">
    <div class="ctrl-bar" style="flex-direction:row;align-items:center">
      <span class="card-meta">当前可见串口设备</span>
    </div>
    <div id="portsList" class="list-pane"><div class="empty">暂无串口设备</div></div>
  </section>

  <section id="view-plugins" class="view hidden">
    <div class="ctrl-bar" style="flex-direction:row;align-items:center">
      <span class="card-meta">已启用插件提供的工具</span>
      <div class="spacer"></div>
      <button id="pluginsRefreshBtn" class="chip">刷新</button>
    </div>
    <div id="pluginsList" class="list-pane"><div class="empty">暂无插件工具</div></div>
  </section>
</div>

<script>
const MAX_BLOCKS = 600;
const isMobile = () => window.innerWidth < 640;
const state = {
  tab: 'serial',
  dir: 'all',
  hex: false,
  wrap: true,
  showTime: true,
  follow: true,
  txHex: false,
  lastSeq: 0,
  clearedAtSeq: 0,
  unseenCount: 0,
  logs: [],
  bySeq: new Map(),
  openSeqs: new Set(),
  ports: [],
  activePort: '',
  connected: false,
  authed: false,
  themeOverride: null
};
const $ = id => document.getElementById(id);

let toastTimer = null;
function toast(msg){
  const el = $('toast');
  el.textContent = msg;
  el.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove('show'), 1600);
}

async function copyText(str){
  try{
    if(navigator.clipboard && window.isSecureContext){
      await navigator.clipboard.writeText(str);
      toast('已复制到剪贴板');
      return;
    }
  }catch(_){}
  const ta = document.createElement('textarea');
  ta.value = str;
  ta.setAttribute('readonly', '');
  ta.style.position = 'fixed';
  ta.style.top = '-9999px';
  document.body.appendChild(ta);
  ta.select();
  ta.setSelectionRange(0, str.length);
  try{
    document.execCommand('copy');
    toast('已复制到剪贴板');
  }catch(_){
    toast('复制失败，请长按手动选择复制');
  }
  document.body.removeChild(ta);
}

function fmtBytes(n){
  if(n < 1024) return n + ' B';
  if(n < 1048576) return (n/1024).toFixed(1) + ' K';
  return (n/1048576).toFixed(2) + ' M';
}
function hexColor(u32){
  return '#' + (u32 >>> 0).toString(16).padStart(6, '0').slice(-6);
}
function showGate(msg){
  state.authed = false;
  $('gate').classList.remove('hidden');
  $('gateErr').textContent = msg || '';
}
function hideGate(){
  state.authed = true;
  $('gate').classList.add('hidden');
  $('gateErr').textContent = '';
}
function switchTab(tab){
  state.tab = tab;
  document.querySelectorAll('.tab').forEach(b => b.classList.toggle('active', b.dataset.tab === tab));
  document.querySelectorAll('.view').forEach(v => {
    if(v.id && v.id.startsWith('view-')) v.classList.toggle('hidden', v.id !== 'view-' + tab);
  });
  if(tab === 'serial' && state.follow) scrollToBottom();
  if(tab === 'history') loadHistory();
  if(tab === 'notices') loadNotices();
  if(tab === 'bookmarks') loadBookmarks();
  if(tab === 'ports') renderPorts();
  if(tab === 'plugins') loadPlugins();
}

function matchesFilter(r, q){
  if(r.rev <= state.clearedAtSeq) return false;
  if(state.dir !== 'all' && r.dir !== state.dir) return false;
  if(!q) return true;
  return (r.text && r.text.toLowerCase().includes(q)) || (r.hex && r.hex.toLowerCase().includes(q));
}

function appendHighlightedText(container, text, needleLower){
  if(!needleLower){
    container.appendChild(document.createTextNode(text));
    return;
  }
  const lower = text.toLowerCase();
  let pos = 0;
  while(pos < text.length){
    const idx = lower.indexOf(needleLower, pos);
    if(idx === -1){
      container.appendChild(document.createTextNode(text.slice(pos)));
      break;
    }
    if(idx > pos) container.appendChild(document.createTextNode(text.slice(pos, idx)));
    const m = document.createElement('mark');
    m.textContent = text.slice(idx, idx + needleLower.length);
    container.appendChild(m);
    pos = idx + needleLower.length;
  }
}

function buildStyledLine(lineObj, needleLower){
  const div = document.createElement('div');
  const txt = lineObj.text || '';
  if(!txt){
    div.className = 'b-line empty-line';
    div.textContent = '（空行）';
    return div;
  }
  div.className = 'b-line';
  const spans = Array.isArray(lineObj.spans) ? lineObj.spans : [];
  if(spans.length === 0 || needleLower){
    appendHighlightedText(div, txt, needleLower);
    return div;
  }
  let cursor = 0;
  for(const sp of spans){
    const s = Math.max(cursor, sp.s || 0);
    const e = Math.min(txt.length, sp.e || 0);
    if(s > cursor) div.appendChild(document.createTextNode(txt.slice(cursor, s)));
    if(e > s){
      const el = document.createElement('span');
      if(typeof sp.fg === 'number') el.style.color = hexColor(sp.fg);
      if(typeof sp.bg === 'number'){
        el.style.backgroundColor = hexColor(sp.bg);
        el.style.borderRadius = '2px';
        el.style.padding = '0 2px';
      }
      if(sp.b) el.style.fontWeight = '700';
      el.textContent = txt.slice(s, e);
      div.appendChild(el);
      cursor = e;
    }
  }
  if(cursor < txt.length) div.appendChild(document.createTextNode(txt.slice(cursor)));
  return div;
}

function buildBlockNode(r, q){
  const isOpen = state.openSeqs.has(r.seq);
  const blk = document.createElement('div');
  blk.className = 'blk' + (r.dir === 'tx' ? ' tx' : '') + (isOpen ? ' open' : '');
  blk.dataset.seq = String(r.seq);

  const grid = document.createElement('div');
  grid.className = 'blk-Grid';

  const headM = document.createElement('div');
  headM.className = 'b-head-m';

  const tm = document.createElement('span');
  tm.className = 'b-time';
  tm.textContent = r.time || '';

  const dir = document.createElement('span');
  dir.className = 'b-dir';
  dir.textContent = r.dir === 'tx' ? 'TX' : 'RX';

  const bytesEl = document.createElement('span');
  bytesEl.className = 'b-bytes';
  bytesEl.textContent = r.bytes + ' B';

  const linesWrap = document.createElement('div');
  linesWrap.className = 'b-lines';

  if(state.hex){
    const d = document.createElement('div');
    d.className = 'b-line';
    appendHighlightedText(d, r.hex || '', q);
    linesWrap.appendChild(d);
  }else if(Array.isArray(r.lines) && r.lines.length > 0){
    for(const ln of r.lines){
      linesWrap.appendChild(buildStyledLine(ln, q));
    }
  }else{
    for(const rawLn of (r.text || '').split('\n')){
      linesWrap.appendChild(buildStyledLine({ text: rawLn, spans: [] }, q));
    }
  }

  headM.appendChild(tm);
  headM.appendChild(dir);
  if(isMobile()) headM.appendChild(bytesEl);
  grid.appendChild(headM);
  grid.appendChild(linesWrap);
  if(!isMobile()) grid.appendChild(bytesEl);
  blk.appendChild(grid);

  if(isOpen){
    const det = document.createElement('div');
    det.className = 'b-detail';
    det.onclick = e => e.stopPropagation();

    const bar = document.createElement('div');
    bar.className = 'b-detail-bar';
    const title = document.createElement('span');
    title.className = 'b-detail-title';
    title.textContent = 'HEX 明细 · ' + r.bytes + ' 字节';
    const cpTxt = document.createElement('button');
    cpTxt.className = 'chip';
    cpTxt.textContent = '复制文本';
    cpTxt.onclick = () => copyText(r.text || '');
    const cpHex = document.createElement('button');
    cpHex.className = 'chip';
    cpHex.textContent = '复制 HEX';
    cpHex.onclick = () => copyText(r.hex || '');

    bar.appendChild(title);
    bar.appendChild(cpTxt);
    bar.appendChild(cpHex);

    const hexBody = document.createElement('div');
    hexBody.className = 'b-hex';
    hexBody.textContent = r.hex || '';

    det.appendChild(bar);
    det.appendChild(hexBody);
    blk.appendChild(det);
  }

  blk.onclick = () => {
    const sel = window.getSelection && window.getSelection().toString();
    if(sel && sel.length > 0) return;
    if(state.openSeqs.has(r.seq)) state.openSeqs.delete(r.seq);
    else state.openSeqs.add(r.seq);
    const qNow = $('searchInput').value.trim().toLowerCase();
    const replacement = buildBlockNode(r, qNow);
    blk.replaceWith(replacement);
  };

  return blk;
}

function updateSearchStats(visibleCount){
  const q = $('searchInput').value.trim();
  $('searchClearBtn').classList.toggle('hidden', q.length === 0);
  const cnt = $('searchCount');
  if(q.length > 0){
    cnt.textContent = visibleCount + ' 条';
    cnt.classList.remove('hidden');
  }else{
    cnt.classList.add('hidden');
  }
}

function scrollToBottom(){
  const list = $('logList');
  list.scrollTop = list.scrollHeight;
  state.unseenCount = 0;
  $('jumpBtn').classList.add('hidden');
}

function updateJumpBtn(){
  const btn = $('jumpBtn');
  if(state.follow){
    btn.classList.add('hidden');
    return;
  }
  btn.textContent = state.unseenCount > 0 ? ('↓ 最新日志 (' + state.unseenCount + ')') : '↓ 回到底部';
  btn.classList.remove('hidden');
}

function fullRenderLogs(){
  const list = $('logList');
  const q = $('searchInput').value.trim().toLowerCase();
  const rows = state.logs.filter(r => matchesFilter(r, q));
  updateSearchStats(rows.length);
  list.innerHTML = '';
  if(rows.length === 0){
    const empty = document.createElement('div');
    empty.id = 'emptyHint';
    empty.className = 'empty';
    empty.textContent = q ? '没有匹配的日志记录' : '暂无串口日志数据';
    list.appendChild(empty);
    return;
  }
  const frag = document.createDocumentFragment();
  for(const r of rows){
    frag.appendChild(buildBlockNode(r, q));
  }
  list.appendChild(frag);
  if(state.follow) scrollToBottom();
}

function ingestNewLogs(batch, firstServerSeq){
  const list = $('logList');
  const q = $('searchInput').value.trim().toLowerCase();
  let addedVisible = 0;

  if(typeof firstServerSeq === 'number' && firstServerSeq > 0){
    while(state.logs.length > 0 && state.logs[0].seq < firstServerSeq){
      const old = state.logs.shift();
      state.bySeq.delete(old.seq);
      const node = list.querySelector('.blk[data-seq="' + old.seq + '"]');
      if(node) node.remove();
    }
  }

  for(const r of batch){
    const existed = state.bySeq.has(r.seq);
    state.bySeq.set(r.seq, r);
    if(existed){
      const idx = state.logs.findIndex(x => x.seq === r.seq);
      if(idx !== -1) state.logs[idx] = r;
      const existingNode = list.querySelector('.blk[data-seq="' + r.seq + '"]');
      if(matchesFilter(r, q)){
        const nextNode = buildBlockNode(r, q);
        if(existingNode) existingNode.replaceWith(nextNode);
        else{
          const empty = $('emptyHint');
          if(empty) empty.remove();
          list.appendChild(nextNode);
          addedVisible++;
        }
      }else if(existingNode){
        existingNode.remove();
      }
    }else{
      state.logs.push(r);
      if(matchesFilter(r, q)){
        const empty = $('emptyHint');
        if(empty) empty.remove();
        list.appendChild(buildBlockNode(r, q));
        addedVisible++;
      }
    }
  }

  while(state.logs.length > MAX_BLOCKS){
    const removed = state.logs.shift();
    state.bySeq.delete(removed.seq);
    state.openSeqs.delete(removed.seq);
    const node = list.querySelector('.blk[data-seq="' + removed.seq + '"]');
    if(node) node.remove();
  }

  if(q.length > 0){
    const count = state.logs.filter(r => matchesFilter(r, q)).length;
    updateSearchStats(count);
  }

  if(state.follow){
    if(addedVisible > 0 || batch.length > 0) scrollToBottom();
  }else if(addedVisible > 0){
    state.unseenCount += addedVisible;
    updateJumpBtn();
  }
}

function renderPorts(){
  const el = $('portsList');
  if(!state.ports || state.ports.length === 0){
    el.innerHTML = '<div class="empty">暂无串口设备</div>';
    return;
  }
  const frag = document.createDocumentFragment();
  for(const p of state.ports){
    const isCur = state.connected && state.activePort === p.name;
    const c = document.createElement('div');
    c.className = 'card' + (isCur ? ' active-port' : '');
    const t = document.createElement('div');
    t.className = 'card-title';
    const nameEl = document.createElement('span');
    nameEl.className = 'mono';
    nameEl.textContent = p.name;
    const tag = document.createElement('span');
    tag.className = 'card-tag' + (isCur ? ' on' : '');
    tag.textContent = isCur ? '当前连接' : (p.type_label || '串口');
    t.appendChild(nameEl);
    t.appendChild(tag);
    const b = document.createElement('div');
    b.className = 'card-body mono';
    b.textContent = [p.detail, p.manufacturer].filter(Boolean).join(' · ') || '—';
    c.appendChild(t);
    c.appendChild(b);
    frag.appendChild(c);
  }
  el.innerHTML = '';
  el.appendChild(frag);
}

async function loadHistory(){
  const res = await fetch('/api/history', { credentials: 'same-origin' });
  if(!res.ok) return;
  const data = await res.json();
  const el = $('historyList');
  const files = Array.isArray(data.files) ? data.files : [];
  if(files.length === 0){
    el.innerHTML = '<div class="empty">暂无历史文件</div>';
    return;
  }
  const frag = document.createDocumentFragment();
  for(const f of files){
    const c = document.createElement('div');
    c.className = 'card clickable';
    const parts = (f.path || '').split('/');
    const scope = parts[0] === 'plugins' && parts.length > 2 ? parts[1] : '串口';
    const fileName = parts[parts.length - 1] || f.path;
    const t = document.createElement('div');
    t.className = 'card-title';
    const tag = document.createElement('span');
    tag.className = 'card-tag';
    tag.textContent = scope;
    const sz = document.createElement('span');
    sz.className = 'card-meta mono';
    sz.textContent = fmtBytes(f.size || 0);
    t.appendChild(tag);
    t.appendChild(sz);
    const name = document.createElement('div');
    name.className = 'card-body mono';
    name.textContent = fileName;
    c.appendChild(t);
    c.appendChild(name);
    c.onclick = () => openHistoryFile(f.path);
    frag.appendChild(c);
  }
  el.innerHTML = '';
  el.appendChild(frag);
}
async function openHistoryFile(path){
  $('historyFileName').textContent = path;
  $('historyContent').textContent = '加载中...';
  $('historyListWrap').classList.add('hidden');
  $('historyViewer').classList.remove('hidden');
  const res = await fetch('/api/history/read?path=' + encodeURIComponent(path) + '&max_bytes=65536', { credentials: 'same-origin' });
  const data = await res.json().catch(() => ({}));
  $('historyContent').textContent = res.ok && data.ok ? (data.content || '（空文件）') : (data.error || '读取失败');
}
async function loadNotices(){
  const res = await fetch('/api/notices', { credentials: 'same-origin' });
  if(!res.ok) return;
  const data = await res.json();
  const el = $('noticesList');
  const items = Array.isArray(data.notices) ? data.notices : [];
  if(items.length === 0){
    el.innerHTML = '<div class="empty">暂无通知</div>';
    return;
  }
  const frag = document.createDocumentFragment();
  for(const n of items){
    const c = document.createElement('div');
    c.className = 'card' + (n.unread ? ' unread' : '');
    const t = document.createElement('div');
    t.className = 'card-title';
    t.textContent = n.source || '系统';
    const m = document.createElement('span');
    m.className = 'card-tag' + (n.unread ? ' on' : '');
    m.textContent = n.unread ? '未读' : '已读';
    t.appendChild(m);
    const b = document.createElement('div');
    b.className = 'card-body';
    b.textContent = n.text || '';
    c.appendChild(t);
    c.appendChild(b);
    frag.appendChild(c);
  }
  el.innerHTML = '';
  el.appendChild(frag);
}
async function loadBookmarks(){
  const res = await fetch('/api/bookmarks', { credentials: 'same-origin' });
  if(!res.ok) return;
  const data = await res.json();
  const el = $('bookmarksList');
  const items = Array.isArray(data.bookmarks) ? data.bookmarks : [];
  if(items.length === 0){
    el.innerHTML = '<div class="empty">暂无书签</div>';
    return;
  }
  const frag = document.createDocumentFragment();
  for(const bm of items){
    const c = document.createElement('div');
    c.className = 'card clickable';
    const t = document.createElement('div');
    t.className = 'card-title';
    t.textContent = bm.title || '书签';
    const m = document.createElement('span');
    m.className = 'card-tag';
    m.textContent = bm.source || '';
    t.appendChild(m);
    const b = document.createElement('div');
    b.className = 'card-body mono';
    b.textContent = bm.preview || '';
    c.appendChild(t);
    c.appendChild(b);
    c.onclick = () => copyText(bm.preview || bm.title || '');
    frag.appendChild(c);
  }
  el.innerHTML = '';
  el.appendChild(frag);
}
async function loadPlugins(){
  const res = await fetch('/api/plugins', { credentials: 'same-origin' });
  if(!res.ok) return;
  const data = await res.json();
  const tools = Array.isArray(data.tools) ? data.tools : [];
  $('pluginTabBtn').classList.toggle('hidden', tools.length === 0);
  const el = $('pluginsList');
  if(tools.length === 0){
    el.innerHTML = '<div class="empty">暂无已启用插件声明 MCP 工具</div>';
    return;
  }
  const frag = document.createDocumentFragment();
  for(const tool of tools){
    const c = document.createElement('div');
    c.className = 'card';
    const t = document.createElement('div');
    t.className = 'card-title';
    const label = document.createElement('span');
    label.className = 'mono';
    label.textContent = tool.name;
    const tag = document.createElement('span');
    tag.className = 'card-tag';
    tag.textContent = tool.read_only ? '只读' : '写入';
    t.appendChild(label);
    t.appendChild(tag);
    const desc = document.createElement('div');
    desc.className = 'card-body';
    desc.textContent = tool.description || '';
    const args = document.createElement('textarea');
    args.className = 'tool-args mono';
    args.value = '{}';
    const runBtn = document.createElement('button');
    runBtn.className = 'primary';
    runBtn.textContent = '执行';
    const out = document.createElement('pre');
    out.className = 'tool-out mono hidden';
    runBtn.onclick = async () => {
      let parsed = {};
      try{ parsed = JSON.parse(args.value || '{}'); }catch(_){ out.classList.remove('hidden'); out.textContent = '参数 JSON 格式无效'; return; }
      runBtn.disabled = true;
      out.classList.remove('hidden');
      out.textContent = '执行中...';
      const r = await fetch('/api/plugins/call', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ name: tool.name, arguments: parsed })
      });
      const d = await r.json().catch(() => ({}));
      runBtn.disabled = false;
      out.textContent = r.ok && d.ok ? (d.output || '（无输出）') : (d.error || '执行失败');
    };
    c.appendChild(t);
    c.appendChild(desc);
    c.appendChild(args);
    c.appendChild(runBtn);
    c.appendChild(out);
    frag.appendChild(c);
  }
  el.innerHTML = '';
  el.appendChild(frag);
}

async function poll(){
  try{
    const stRes = await fetch('/api/state', { credentials: 'same-origin' });
    if(stRes.status === 401){ showGate(''); return; }
    if(!stRes.ok) return;
    hideGate();
    const st = await stRes.json();
    if(!state.themeOverride && st.theme){
      document.documentElement.setAttribute('data-theme', st.theme);
    }
    state.ports = Array.isArray(st.ports) ? st.ports : [];
    state.connected = !!st.connected;
    state.activePort = st.port || '';
    $('connDot').classList.toggle('on', !!st.connected);
    $('connPill').textContent = st.connected
      ? (st.port + ' · ' + st.baud + ' ' + st.frame)
      : (st.status || '未连接');
    $('rxStat').textContent = '↓ ' + fmtBytes(st.rx || 0);
    $('txStat').textContent = '↑ ' + fmtBytes(st.tx || 0);
    $('sendBar').classList.toggle('hidden', !st.allow_write);
    $('roBar').classList.toggle('hidden', !!st.allow_write);
    $('logoutBtn').classList.toggle('hidden', !st.auth_required);
    const unread = st.notices_unread || 0;
    $('noticeBadge').textContent = String(unread);
    $('noticeBadge').classList.toggle('hidden', unread === 0);

    if(state.tab === 'serial'){
      const logRes = await fetch('/api/logs?after=' + state.lastSeq + '&limit=400', { credentials: 'same-origin' });
      if(logRes.ok){
        const data = await logRes.json();
        if(typeof data.latest_seq === 'number'){
          if(data.latest_seq < state.lastSeq){
            state.logs = [];
            state.bySeq.clear();
            state.openSeqs.clear();
            state.clearedAtSeq = 0;
            state.lastSeq = 0;
            fullRenderLogs();
          }
          state.lastSeq = data.latest_seq;
        }
        if(Array.isArray(data.logs) && data.logs.length > 0){
          ingestNewLogs(data.logs, data.first_seq);
        }
      }
    }else if(state.tab === 'ports'){
      renderPorts();
    }
  }catch(_){}
}

async function doLogin(){
  const password = $('tokenInput').value;
  if(!password){ $('gateErr').textContent = '请输入访问密码'; return; }
  const res = await fetch('/api/auth', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    credentials: 'same-origin',
    body: JSON.stringify({ password })
  });
  if(res.ok){
    $('tokenInput').value = '';
    hideGate();
    poll();
    loadPlugins();
  }else{
    $('gateErr').textContent = '密码错误，请检查后重试';
  }
}
async function doSend(){
  const payload = $('txInput').value;
  if(!payload) return;
  const res = await fetch('/api/send', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    credentials: 'same-origin',
    body: JSON.stringify({
      payload,
      hex: state.txHex,
      ending: $('endingSel').value
    })
  });
  const data = await res.json().catch(() => ({}));
  if(res.ok && data.ok){
    $('txInput').value = '';
    toast('已发送 ' + (data.bytes || 0) + ' B');
    poll();
  }else{
    toast(data.error || '发送失败');
  }
}

document.querySelectorAll('.tab').forEach(b => { b.onclick = () => switchTab(b.dataset.tab); });
$('historyRefreshBtn').onclick = loadHistory;
$('historyBackBtn').onclick = () => { $('historyViewer').classList.add('hidden'); $('historyListWrap').classList.remove('hidden'); };
$('historyCopyBtn').onclick = () => copyText($('historyContent').textContent || '');
$('noticesRefreshBtn').onclick = loadNotices;
$('bookmarksRefreshBtn').onclick = loadBookmarks;
$('pluginsRefreshBtn').onclick = loadPlugins;
$('loginBtn').onclick = doLogin;
$('tokenInput').onkeydown = e => { if(e.key === 'Enter') doLogin(); };
$('logoutBtn').onclick = async () => {
  await fetch('/api/logout', { method: 'POST', credentials: 'same-origin' });
  state.logs = []; state.bySeq.clear(); state.lastSeq = 0;
  showGate('');
};
$('themeBtn').onclick = () => {
  const cur = document.documentElement.getAttribute('data-theme') || 'dark';
  state.themeOverride = cur === 'dark' ? 'light' : 'dark';
  document.documentElement.setAttribute('data-theme', state.themeOverride);
};
for(const [id, val] of [['dirAll','all'],['dirRx','rx'],['dirTx','tx']]){
  $(id).onclick = () => {
    state.dir = val;
    for(const k of ['dirAll','dirRx','dirTx']) $(k).classList.toggle('active', k === id);
    fullRenderLogs();
  };
}
$('fmtText').onclick = () => { state.hex = false; $('fmtText').classList.add('active'); $('fmtHex').classList.remove('active'); fullRenderLogs(); };
$('fmtHex').onclick = () => { state.hex = true; $('fmtHex').classList.add('active'); $('fmtText').classList.remove('active'); fullRenderLogs(); };
$('wrapBtn').onclick = () => {
  state.wrap = !state.wrap;
  $('wrapBtn').classList.toggle('active', state.wrap);
  $('logList').classList.toggle('nowrap', !state.wrap);
};
$('timeBtn').onclick = () => {
  state.showTime = !state.showTime;
  $('timeBtn').classList.toggle('active', state.showTime);
  $('logList').classList.toggle('notime', !state.showTime);
};
function setFollow(on){
  state.follow = on;
  $('followBtn').classList.toggle('active', on);
  if(on) scrollToBottom();
  else updateJumpBtn();
}
$('followBtn').onclick = () => setFollow(!state.follow);
$('jumpBtn').onclick = () => setFollow(true);
$('logList').addEventListener('scroll', () => {
  const el = $('logList');
  const nearBottom = (el.scrollHeight - el.scrollTop - el.clientHeight) < 36;
  if(!nearBottom && state.follow){
    state.follow = false;
    $('followBtn').classList.remove('active');
    updateJumpBtn();
  }else if(nearBottom && !state.follow){
    setFollow(true);
  }
}, { passive: true });
$('clearBtn').onclick = () => {
  state.clearedAtSeq = state.lastSeq;
  state.logs = [];
  state.bySeq.clear();
  state.openSeqs.clear();
  fullRenderLogs();
};
$('searchInput').oninput = fullRenderLogs;
$('searchClearBtn').onclick = () => { $('searchInput').value = ''; fullRenderLogs(); };
$('txHexBtn').onclick = () => { state.txHex = !state.txHex; $('txHexBtn').classList.toggle('active', state.txHex); };
$('sendBtn').onclick = doSend;
$('txInput').onkeydown = e => { if(e.key === 'Enter') doSend(); };
let prevMobile = isMobile();
window.addEventListener('resize', () => {
  const cur = isMobile();
  if(cur !== prevMobile){ prevMobile = cur; fullRenderLogs(); }
});

if(location.search.includes('token=')){
  history.replaceState(null, '', '/');
}
poll().then(() => { if(state.authed) loadPlugins(); });
setInterval(poll, 500);
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn test_shared(allow_write: bool) -> (Arc<SharedState>, mpsc::Receiver<RemoteCommand>) {
        let (tx, rx) = mpsc::channel();
        let config = RemoteConfig {
            enabled: true,
            port: DEFAULT_PORT,
            allow_lan: false,
            allow_write,
            token: "0123456789abcdef0123456789abcdef".into(),
            web_password: String::new(),
        };
        let snap = RemoteSnapshot {
            status: "已连接".into(),
            connected: true,
            port: "COM3".into(),
            baud: 115200,
            frame: "8N1".into(),
            rx: 42,
            tx: 10,
            theme: "dark",
            logs: vec![LogRecord {
                seq: 1,
                rev: 1,
                dir: "rx",
                time: "000000.120".into(),
                elapsed_ms: 120,
                bytes: 5,
                text: "READY".into(),
                lines: vec![LogLine {
                    text: "READY".into(),
                    spans: Vec::new(),
                }],
                hex: "52 45 41 44 59".into(),
            }],
            plugin_tools: vec![
                PluginMcpTool {
                    tool_name: "mqtt_status".into(),
                    plugin_id: "rustcom.mqtt".into(),
                    command: "status".into(),
                    description: "[MQTT] 读取状态".into(),
                    read_only: true,
                    input_schema: None,
                },
                PluginMcpTool {
                    tool_name: "mqtt_publish".into(),
                    plugin_id: "rustcom.mqtt".into(),
                    command: "publish".into(),
                    description: "[MQTT] 发布消息".into(),
                    read_only: false,
                    input_schema: None,
                },
            ],
            ..RemoteSnapshot::default()
        };
        (
            Arc::new(SharedState {
                config: Mutex::new(config),
                snapshot: Mutex::new(snap),
                cmd_tx: tx,
            }),
            rx,
        )
    }

    fn make_req(method: &str, path: &str, token: Option<&str>, body: Value) -> HttpRequest {
        let mut headers = HashMap::new();
        if let Some(t) = token {
            headers.insert("authorization".into(), format!("Bearer {t}"));
        }
        HttpRequest {
            method: method.into(),
            path: path.into(),
            query: HashMap::new(),
            headers,
            body: serde_json::to_vec(&body).unwrap(),
        }
    }

    #[test]
    fn unauthorized_requests_are_rejected() {
        let (shared, _rx) = test_shared(false);
        let req = make_req("POST", "/mcp", None, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
        let resp = dispatch_request(&req, &shared);
        assert_eq!(resp.status, 401);
    }

    #[test]
    fn mcp_tools_list_respects_allow_write_for_core_and_plugins() {
        let (shared_ro, _rx1) = test_shared(false);
        let req = make_req(
            "POST",
            "/mcp",
            Some("0123456789abcdef0123456789abcdef"),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        );
        let resp = dispatch_request(&req, &shared_ro);
        assert_eq!(resp.status, 200);
        let val: Value = serde_json::from_slice(&resp.body).unwrap();
        let names: Vec<&str> = val["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"serial_read_logs"));
        assert!(names.contains(&"mqtt_status"));
        assert!(!names.contains(&"serial_send"));
        assert!(!names.contains(&"mqtt_publish"));

        let (shared_rw, _rx2) = test_shared(true);
        let resp_rw = dispatch_request(&req, &shared_rw);
        let val_rw: Value = serde_json::from_slice(&resp_rw.body).unwrap();
        let names_rw: Vec<&str> = val_rw["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names_rw.contains(&"serial_send"));
        assert!(names_rw.contains(&"mqtt_publish"));
    }

    #[test]
    fn mcp_read_logs_and_write_gate_work() {
        let (shared, _rx) = test_shared(false);
        let tok = Some("0123456789abcdef0123456789abcdef");
        let req = make_req(
            "POST",
            "/mcp",
            tok,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "serial_read_logs", "arguments": { "query": "ready" } }
            }),
        );
        let resp = dispatch_request(&req, &shared);
        assert_eq!(resp.status, 200);
        let val: Value = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(val["result"]["isError"], false);
        assert!(val["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("READY"));

        let send_req = make_req(
            "POST",
            "/mcp",
            tok,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "serial_send", "arguments": { "payload": "AT" } }
            }),
        );
        let send_resp = dispatch_request(&send_req, &shared);
        let send_val: Value = serde_json::from_slice(&send_resp.body).unwrap();
        assert_eq!(send_val["result"]["isError"], true);
    }

    #[test]
    fn history_read_blocks_path_traversal() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("demo.log"), "hello").unwrap();
        assert_eq!(read_history_file(dir.path(), "demo.log", 1024).unwrap(), "hello");
        assert!(read_history_file(dir.path(), "../secret.txt", 1024).is_err());
    }

    #[test]
    fn web_password_empty_allows_direct_access_while_mcp_requires_token() {
        let (shared, _rx) = test_shared(false);
        let state_req = make_req("GET", "/api/state", None, json!({}));
        assert_eq!(dispatch_request(&state_req, &shared).status, 200);
        let mcp_req = make_req(
            "POST",
            "/mcp",
            None,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        );
        assert_eq!(dispatch_request(&mcp_req, &shared).status, 401);
    }

    #[test]
    fn web_password_gates_web_api_and_sets_cookie() {
        let (shared, _rx) = test_shared(false);
        shared.config.lock().unwrap().web_password = "1234".into();
        let state_req = make_req("GET", "/api/state", None, json!({}));
        assert_eq!(dispatch_request(&state_req, &shared).status, 401);

        let bad_auth = make_req("POST", "/api/auth", None, json!({ "password": "wrong" }));
        assert_eq!(dispatch_request(&bad_auth, &shared).status, 401);

        let ok_auth = make_req("POST", "/api/auth", None, json!({ "password": "1234" }));
        let auth_resp = dispatch_request(&ok_auth, &shared);
        assert_eq!(auth_resp.status, 200);
        let set_cookie = auth_resp
            .extra_headers
            .iter()
            .find(|(k, _)| k == "Set-Cookie")
            .map(|(_, v)| v.clone())
            .unwrap();
        let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
        let mut authed_state = make_req("GET", "/api/state", None, json!({}));
        authed_state.headers.insert("cookie".into(), cookie_pair);
        assert_eq!(dispatch_request(&authed_state, &shared).status, 200);
    }

    #[test]
    fn strip_ansi_and_block_rev_polling_work() {
        assert_eq!(
            strip_ansi("\x1b[0;32mI (120) boot: ESP-IDF\x1b[0m\r"),
            "I (120) boot: ESP-IDF"
        );
        let (shared, _rx) = test_shared(false);
        // Simulate an active block (seq=1) growing with a new chunk (rev=3)
        shared.snapshot.lock().unwrap().logs[0].rev = 3;
        shared.snapshot.lock().unwrap().logs[0].text = "READY OK".into();
        let mut req = make_req("GET", "/api/logs", None, json!({}));
        req.query.insert("after".into(), "1".into());
        let resp = dispatch_request(&req, &shared);
        assert_eq!(resp.status, 200);
        let val: Value = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(val["latest_seq"], 3);
        assert_eq!(val["logs"][0]["seq"], 1);
        assert_eq!(val["logs"][0]["text"], "READY OK");
    }
}
