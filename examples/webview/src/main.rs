//! Minimal Windows WebView2 embedded_window plugin template for RustCOM.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rustcom_plugin_api::{
    MAX_LINE, Request, Response, UiHostAction, UiHostState, UiThemeMode, UiTone,
};
use std::{
    io::{self, BufRead, BufReader, BufWriter, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tao::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::WindowBuilder,
};
use wry::WebViewBuilder;

const PLUGIN_ID: &str = "example.webview";
const API: u32 = 8;

const HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<style>
  :root { --bg:#111418; --text:#e6edf3; --dim:#8b949e; --accent:#69c26b; --line:#28303c; }
  [data-theme="light"] { --bg:#f6f8fa; --text:#1f2328; --dim:#656d76; --accent:#1a7f37; --line:#d8dee6; }
  html, body { margin:0; height:100%; background:var(--bg); color:var(--text);
    font-family:"Microsoft YaHei UI",system-ui,sans-serif; display:flex; align-items:center; justify-content:center; }
  .box { text-align:center; padding:24px 32px; border:1px solid var(--line); border-radius:10px; }
  h2 { margin:0 0 8px; font-size:18px; color:var(--accent); }
  p { margin:0 0 16px; font-size:13px; color:var(--dim); }
  button { padding:6px 14px; border-radius:6px; border:1px solid var(--line); background:transparent; color:var(--text); cursor:pointer; }
</style>
</head>
<body oncontextmenu="return false;">
  <div class="box">
    <h2>RustCOM WebView2 插件模板</h2>
    <p id="status">等待宿主状态同步…</p>
    <button onclick="sendNotice()">测试宿主通知</button>
  </div>
  <script>
    const post = (m) => window.ipc && window.ipc.postMessage(JSON.stringify(m));
    window.addEventListener("mousedown", () => post({ type: "focus" }), true);
    window.__applyHostState = (s) => {
      document.documentElement.setAttribute("data-theme", s.theme === "light" ? "light" : "dark");
      document.getElementById("status").textContent = "已连接宿主 · 主题：" + s.theme;
    };
    function sendNotice() { post({ type: "notify", message: "来自 WebView2 示例的通知" }); }
  </script>
</body>
</html>"#;

struct Writer {
    out: Mutex<BufWriter<io::Stdout>>,
    next_req: AtomicU64,
}

impl Writer {
    fn new() -> Self {
        Self {
            out: Mutex::new(BufWriter::new(io::stdout())),
            next_req: AtomicU64::new(1),
        }
    }

    fn send(&self, resp: &Response) -> Result<(), String> {
        let line = serde_json::to_string(resp).map_err(|e| e.to_string())?;
        if line.len() + 1 > MAX_LINE {
            return Err("response exceeds MAX_LINE".into());
        }
        let mut guard = self.out.lock().map_err(|_| "stdout lock poisoned")?;
        guard.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        guard.write_all(b"\n").map_err(|e| e.to_string())?;
        guard.flush().map_err(|e| e.to_string())
    }

    fn host_action(&self, action: UiHostAction) {
        let request = self.next_req.fetch_add(1, Ordering::Relaxed);
        let _ = self.send(&Response::UiHostAction { request, action });
    }
}

enum UserEvent {
    Init { id: u64 },
    HostState(UiHostState),
    Rect { x: i32, y: i32, w: u32, h: u32 },
    Visible(bool),
    Focus(bool),
    Quit,
}

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum JsMsg {
    Focus,
    Notify { message: String },
}

fn protocol_thread(writer: Arc<Writer>, proxy: EventLoopProxy<UserEvent>) {
    let mut reader = BufReader::new(io::stdin().lock());
    let mut line = String::new();
    let mut ready = false;
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let Ok(req) = serde_json::from_str::<Request>(line.trim()) else {
            break;
        };
        line.clear();
        match req {
            Request::Hello { api, plugin } if !ready && plugin == PLUGIN_ID => {
                ready = true;
                let _ = writer.send(&Response::Ready {
                    api: api.min(API),
                    plugin,
                });
            }
            Request::UiWindowInit { id, .. } if ready => {
                let _ = proxy.send_event(UserEvent::Init { id });
            }
            Request::UiHostState { state, .. } if ready => {
                let _ = proxy.send_event(UserEvent::HostState(state));
            }
            Request::UiRect { x, y, width, height, .. } if ready => {
                let _ = proxy.send_event(UserEvent::Rect {
                    x,
                    y,
                    w: width.max(1) as u32,
                    h: height.max(1) as u32,
                });
            }
            Request::UiVisible { visible, .. } if ready => {
                let _ = proxy.send_event(UserEvent::Visible(visible));
            }
            Request::UiFocus { focused, .. } if ready => {
                let _ = proxy.send_event(UserEvent::Focus(focused));
            }
            _ => {}
        }
    }
    let _ = proxy.send_event(UserEvent::Quit);
}

fn run_stdio() -> Result<(), String> {
    let writer = Writer::new();
    for line in io::stdin().lock().lines() {
        let raw = line.map_err(|e| e.to_string())?;
        if raw.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Request>(&raw).map_err(|e| e.to_string())? {
            Request::Hello { api, plugin } if plugin == PLUGIN_ID => {
                writer.send(&Response::Ready {
                    api: api.min(API),
                    plugin,
                })?;
            }
            Request::Invoke { id, command, .. } => {
                if command == "status" {
                    writer.send(&Response::Result {
                        id,
                        output: "ok".into(),
                    })?;
                } else {
                    writer.send(&Response::Error {
                        id,
                        code: "unknown_command".into(),
                        message: command,
                    })?;
                }
                break;
            }
            _ => {}
        }
    }
    Ok(())
}

fn run_embedded(preview: bool) -> Result<(), String> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let writer = Arc::new(Writer::new());
    if !preview {
        let pw = writer.clone();
        std::thread::spawn(move || protocol_thread(pw, proxy));
    }

    let window = WindowBuilder::new()
        .with_title("WebView 示例插件")
        .with_decorations(preview)
        .with_visible(preview)
        .with_inner_size(LogicalSize::new(640.0, 420.0))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;

    let handle = match window.window_handle().ok().map(|h| h.as_raw()) {
        Some(RawWindowHandle::Win32(h)) => h.hwnd.get() as u64,
        _ => 0,
    };

    let ipc_writer = writer.clone();
    let webview = WebViewBuilder::new()
        .with_html(HTML)
        .with_ipc_handler(move |req| {
            if let Ok(msg) = serde_json::from_str::<JsMsg>(req.body()) {
                match msg {
                    JsMsg::Focus => ipc_writer.host_action(UiHostAction::Focus),
                    JsMsg::Notify { message } => ipc_writer.host_action(UiHostAction::Notify {
                        message,
                        tone: UiTone::Info,
                        speak: None,
                    }),
                }
            }
        })
        .build(&window)
        .map_err(|e| e.to_string())?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::Init { id }) => {
                let _ = writer.send(&Response::UiWindow { id, handle });
                let _ = writer.send(&Response::Result { id, output: "ok".into() });
            }
            Event::UserEvent(UserEvent::HostState(state)) => {
                let theme = match state.theme {
                    UiThemeMode::Light => "light",
                    UiThemeMode::Dark => "dark",
                };
                let payload = serde_json::json!({ "theme": theme, "settings": state.settings });
                let _ = webview.evaluate_script(&format!(
                    "window.__applyHostState && window.__applyHostState({payload});"
                ));
            }
            Event::UserEvent(UserEvent::Rect { x, y, w, h }) => {
                window.set_outer_position(PhysicalPosition::new(x, y));
                window.set_inner_size(PhysicalSize::new(w, h));
            }
            Event::UserEvent(UserEvent::Visible(vis)) => window.set_visible(vis),
            Event::UserEvent(UserEvent::Focus(false)) => {
                let _ = webview.evaluate_script("document.activeElement?.blur();");
            }
            Event::UserEvent(UserEvent::Quit) => *control_flow = ControlFlow::Exit,
            _ => {}
        }
    });
}

fn main() {
    let preview = std::env::args().any(|a| a == "--preview");
    let res = if preview
        || std::env::var("RUSTCOM_PLUGIN_UI_MODE").ok().as_deref() == Some("embedded_window")
    {
        run_embedded(preview)
    } else {
        run_stdio()
    };
    if let Err(err) = res {
        eprintln!("{PLUGIN_ID}: {err}");
        std::process::exit(1);
    }
}
