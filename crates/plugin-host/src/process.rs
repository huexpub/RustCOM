use crate::jobs::Task;
use crate::registry::{Entry, error};
use rustcom_plugin_api::{
    MAX_CONFIG_CHANGES, MAX_EXCHANGE_MS, MAX_EXCHANGES, MAX_INPUT, MAX_LINE, MAX_READ,
    MAX_STREAM_OPS, Panel, Request, Response, UiHostAction, UiHostState, UiValidationContext,
    WireEvent,
};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::oneshot,
};
use tokio::{sync::mpsc, time::timeout};

async fn send(pipe: &mut ChildStdin, msg: &Request) -> Result<(), String> {
    let mut line = serde_json::to_vec(msg).map_err(error)?;
    line.push(b'\n');
    if line.len() > MAX_LINE {
        return Err("请求过长".into());
    }
    pipe.write_all(&line).await.map_err(error)?;
    pipe.flush().await.map_err(error)
}
async fn receive(pipe: &mut (impl AsyncBufRead + Unpin)) -> Result<Response, String> {
    let mut bytes = Vec::new();
    pipe.take(MAX_LINE as u64)
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(error)?;
    if bytes.last() != Some(&b'\n') {
        return Err("插件提前退出或消息过长".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("插件响应无效 · {e}"))
}
pub(super) async fn execute(
    entry: Entry,
    task: Task,
    panels: mpsc::Sender<Panel>,
    mut stop: oneshot::Receiver<()>,
    log: PathBuf,
    settings_json: Option<String>,
    app_dir: PathBuf,
) -> Result<String, String> {
    let path = entry.verify()?;
    if !matches!(stop.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
        return Err("已取消".into());
    }
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    cmd.env("RUSTCOM_APP_DATA_DIR", &app_dir);
    cmd.env(
        "RUSTCOM_PLUGIN_DATA_DIR",
        app_dir.join("plugin-data").join(&entry.manifest.id),
    );
    if let Some(json) = settings_json {
        cmd.env("RUSTCOM_PLUGIN_SETTINGS", json);
    }
    let mut child = cmd
        .current_dir(&entry.source)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动插件 · {e}"))?;
    // A one-file launcher can spawn a worker that inherits the protocol pipes.
    #[cfg(windows)]
    let process_tree = process_tree::Job::attach(&child).map_err(error)?;
    let mut stderr = child.stderr.take().ok_or("缺少诊断管道")?;
    // Drain concurrently even after the log cap, so diagnostics cannot block stdout.
    let mut diagnostics = Vec::new();
    let drain = async {
        let mut chunk = [0; 4096];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            diagnostics.extend_from_slice(&chunk[..n.min(MAX_LINE - diagnostics.len())]);
        }
    };
    let deadline = match &task {
        Task::Observe { .. } => None,
        Task::Command { timeout_secs, .. } => Some(*timeout_secs),
    };
    let run = async {
        let ipc = communicate(&mut child, &entry, task, panels);
        if let Some(secs) = deadline {
            timeout(Duration::from_secs(secs), ipc)
                .await
                .map_err(|_| format!("插件调用超时（{secs} 秒）"))?
        } else {
            ipc.await
        }
    };
    let result = {
        tokio::pin!(run, drain);
        tokio::select! {
            biased;
            _ = &mut stop => Err("已取消插件调用".into()),
            _ = &mut drain => tokio::select!{_=&mut stop=>Err("已取消插件调用".into()),r=&mut run=>r},
            r = &mut run => {
                let _ = timeout(Duration::from_millis(150), &mut drain).await;
                r
            },
        }
    };
    #[cfg(windows)]
    drop(process_tree);
    if result.is_err() {
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    if !diagnostics.is_empty() {
        let _ = std::fs::write(log, diagnostics);
    }
    result
}

type Reader = BufReader<tokio::process::ChildStdout>;
async fn communicate(
    child: &mut Child,
    entry: &Entry,
    task: Task,
    panels: mpsc::Sender<Panel>,
) -> Result<String, String> {
    let mut tx = child.stdin.take().ok_or("缺少插件输入管道")?;
    let mut rx = BufReader::new(child.stdout.take().ok_or("缺少插件输出管道")?);
    let api = entry.manifest.protocol();
    let plugin = &entry.manifest.id;
    let usb_jtag = api >= 3 && task.usb_jtag();
    // One-file Python executables unpack before reading hello. The total command
    // deadline still applies, including any explicitly shorter manifest timeout.
    let startup_secs = if api >= 6 { 30 } else { 5 };
    timeout(Duration::from_secs(startup_secs),async {
        send(&mut tx,&Request::Hello{api,plugin:plugin.clone()}).await?;
        if !matches!(receive(&mut rx).await?,Response::Ready{api:a,plugin:p} if a==api && p==*plugin){return Err("插件身份或版本握手失败".to_string());}
        if let Some((generation,demo))=task.binding(){send(&mut tx,&Request::Bind{generation,demo,usb_jtag}).await?;}
        Ok(())
    }).await.map_err(|_|"插件握手超时")??;
    let (request, mut binding) = match task {
        Task::Observe { subscription, .. } => return observe(subscription, tx, rx, panels).await,
        Task::Command {
            request, binding, ..
        } => (request, binding),
    };
    let Request::Invoke { id, .. } = request else {
        return Err("无效请求".into());
    };
    send(&mut tx, &request).await?;
    // v1 tools can wait for EOF before producing their one response.
    let stream = api >= 5 && entry.manifest.allows("serial.stream");
    let max_ops = if stream {
        MAX_STREAM_OPS
    } else {
        MAX_EXCHANGES
    };
    let mut writer = binding.as_ref().map(|_| tx);
    let mut ops = 0;
    let mut views = 0;
    let mut line_changes = 0;
    let mut config_changes = 0;
    let result = loop {
        match receive(&mut rx).await? {
            Response::Result { id: n, output } if n == id => break Ok(output),
            Response::Error {
                id: n,
                code,
                message,
            } if n == id => break Err(format!("{code} · {message}")),
            Response::View { id: n, panel } if n == id && binding.is_some() && views < 8 => {
                panel.validate()?;
                if !panel.notes.is_empty() {
                    return Err("命令不能标注未订阅的数据".into());
                }
                panels.try_send(panel).map_err(error)?;
                views += 1;
            }
            Response::Configure { id: n, baud, purge } if n == id && ops < max_ops => {
                if api < 6
                    || !stream
                    || !entry.manifest.allows("serial.control")
                    || !entry.manifest.allows("serial.configure")
                {
                    return Err("serial.configure permission denied".into());
                }
                let (_, _, transaction) = binding.as_mut().ok_or("serial transaction required")?;
                let pipe = writer.as_mut().ok_or("serial pipe required")?;
                if baud.is_some() || purge {
                    if config_changes >= MAX_CONFIG_CHANGES {
                        return Err("serial.configure change limit exceeded".into());
                    }
                    config_changes += 1;
                }
                ops += 1;
                if let Some(baud) = baud {
                    transaction.set_baud_rate(baud)?;
                }
                if purge {
                    transaction.reset_input_buffer()?;
                }
                let waiting = transaction.in_waiting()?;
                send(pipe, &Request::Configured { id, waiting }).await?;
            }
            Response::Lines { id: n, dtr, rts } if n == id && line_changes < 32 => {
                if !entry.manifest.allows("serial.control") {
                    return Err("插件未获控制线权限".into());
                }
                let pipe = writer.as_mut().ok_or("命令未获串口事务授权")?;
                let (_, _, transaction) = binding.as_mut().ok_or("命令未获串口事务授权")?;
                let state = transaction.set_lines(dtr, rts)?;
                line_changes += 1;
                send(
                    pipe,
                    &Request::LineState {
                        id,
                        dtr: state.dtr,
                        rts: state.rts,
                    },
                )
                .await?;
            }
            Response::Exchange {
                id: n,
                tx,
                until,
                timeout_ms,
            } if n == id && ops < max_ops => {
                let (_, _, transaction) = binding.as_mut().ok_or("命令未获串口事务授权")?;
                let pipe = writer.as_mut().ok_or("缺少事务管道")?;
                if !(1..=MAX_EXCHANGE_MS).contains(&timeout_ms)
                    || tx.len() > 8192
                    || until.len() > 8192
                {
                    return Err("不支持的串口请求长度或超时".into());
                }
                ops += 1;
                let data = transaction
                    .exchange(
                        hex::decode(tx).map_err(error)?,
                        hex::decode(until).map_err(error)?,
                        Duration::from_millis(timeout_ms),
                    )
                    .await?;
                send(
                    pipe,
                    &Request::Received {
                        id,
                        hex: hex::encode(data),
                    },
                )
                .await?;
            }
            Response::Read {
                id: n,
                max_bytes,
                timeout_ms,
                quiet_ms,
            } if n == id && ops < max_ops => {
                if !stream {
                    return Err("插件未获串口流式读取权限".into());
                }
                let (_, _, transaction) = binding.as_mut().ok_or("命令未获串口事务授权")?;
                let pipe = writer.as_mut().ok_or("缺少事务管道")?;
                if !(1..=MAX_READ).contains(&max_bytes)
                    || !(1..=MAX_EXCHANGE_MS).contains(&timeout_ms)
                {
                    return Err("不支持的流式读取长度或超时".into());
                }
                ops += 1;
                let data = if let Some(quiet_ms) = quiet_ms {
                    if !(1..=MAX_EXCHANGE_MS).contains(&quiet_ms) {
                        return Err("不支持的安静窗口时长".into());
                    }
                    transaction
                        .read_quiet(
                            max_bytes,
                            Duration::from_millis(timeout_ms),
                            Duration::from_millis(quiet_ms),
                        )
                        .await?
                } else {
                    transaction
                        .read(max_bytes, Duration::from_millis(timeout_ms))
                        .await?
                };
                send(
                    pipe,
                    &Request::Received {
                        id,
                        hex: hex::encode(data.unwrap_or_default()),
                    },
                )
                .await?;
            }
            _ => return Err("插件响应 ID 或类型不匹配，或超过调用上限".into()),
        }
    };
    drop(writer);
    if !rx.fill_buf().await.map_err(error)?.is_empty() {
        return Err("插件返回多余消息".into());
    }
    let status = child.wait().await.map_err(error)?;
    if !status.success() {
        return Err(format!("插件异常退出 · {status}"));
    }
    if result.is_ok()
        && let Some((_, _, transaction)) = binding
    {
        transaction.finish();
    }
    result
}

async fn observe(
    mut sub: rustcom_core::Subscription,
    mut tx: ChildStdin,
    mut rx: Reader,
    panels: mpsc::Sender<Panel>,
) -> Result<String, String> {
    // Remember only delivered offsets. A plugin cannot annotate future or skipped data.
    let mut lengths = std::collections::VecDeque::new();
    let mut id = 0;
    loop {
        let batch = sub.read(64)?;
        if batch.events.is_empty() {
            tokio::select! {
                _=tokio::time::sleep(Duration::from_millis(12))=>continue,
                data=rx.fill_buf()=>return Err(if data.map_err(error)?.is_empty(){"观察进程已退出"}else{"观察进程返回未请求的消息"}.into()),
            }
        }
        let mut skipped = batch.skipped;
        if skipped != 0 {
            lengths.clear();
        }
        let mut source = batch.events.into_iter().peekable();
        while source.peek().is_some() {
            let mut events = vec![];
            let mut size = 0;
            // At most 24 KiB raw + 64 event headers per JSON line.
            while let Some(e) = source.peek() {
                if size + e.bytes.len() > 24 * 1024 {
                    break;
                }
                size += e.bytes.len();
                events.push(WireEvent {
                    seq: e.seq,
                    us: e.elapsed.as_micros() as u64,
                    rx: e.dir == rustcom_core::Direction::Rx,
                    hex: hex::encode(&e.bytes),
                });
                lengths.push_back((e.seq, e.bytes.len()));
                if lengths.len() > rustcom_core::LIMIT {
                    lengths.pop_front();
                }
                source.next();
            }
            if events.is_empty() {
                return Err("串口事件过大".into());
            }
            id += 1;
            let reply = timeout(Duration::from_secs(3), async {
                send(
                    &mut tx,
                    &Request::Events {
                        id,
                        skipped,
                        events,
                    },
                )
                .await?;
                receive(&mut rx).await
            })
            .await
            .map_err(|_| "观察插件响应超时")??;
            let Response::View { id: n, mut panel } = reply else {
                return Err("只读观察进程只能返回面板".into());
            };
            if id != n {
                return Err("观察响应 ID 不匹配".into());
            }
            panel.validate()?;
            let base = lengths[0].0;
            let len = |seq: u64| {
                seq.checked_sub(base)
                    .and_then(|i| lengths.get(i as usize))
                    .map_or(0, |e| e.1)
            };
            if panel
                .notes
                .iter()
                .any(|note| note.start >= len(note.first) || note.end > len(note.last))
            {
                return Err("标注超出已订阅的字节范围".into());
            }
            if skipped > 0 {
                panel.logs.truncate(31);
                panel
                    .logs
                    .insert(0, format!("接收缺口 · 已跳过 {skipped} 条事件"));
                skipped = 0;
            }
            // Backpressure affects this cursor alone. The next read reports any lag.
            if !panel.rows.is_empty()
                || !panel.logs.is_empty()
                || !panel.notes.is_empty()
                || !panel.title.is_empty()
            {
                panels.send(panel).await.map_err(error)?;
            }
        }
    }
}

pub(super) enum UiEventRequest {
    Event {
        component: String,
        event: String,
        value: String,
    },
    Rect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    Visible {
        visible: bool,
    },
    CommandResult {
        request: u64,
        ok: bool,
        output: String,
    },
    HostState {
        state: UiHostState,
    },
    HostResult {
        request: u64,
        ok: bool,
        message: String,
    },
    Panel {
        panel: Panel,
    },
    Search {
        request: u64,
        query: String,
        regex: bool,
        case_sensitive: bool,
        direction: Option<bool>,
    },
    Navigate {
        target: String,
    },
    Focus {
        focused: bool,
    },
}

fn ui_registration_allowed(entry: &Entry, registration: &str) -> bool {
    entry
        .manifest
        .contributes
        .as_ref()
        .is_some_and(|contributions| {
            contributions
                .registration_ids()
                .any(|id| id == registration)
        })
        || (entry.manifest.ui.is_some() && registration == "main")
}

async fn ui_reply(
    rx: &mut Reader,
    id: u64,
    entry: &Entry,
    updates: &std::sync::mpsc::Sender<crate::RuntimeUiEvent>,
) -> Result<(), String> {
    let mut sent = 0usize;
    loop {
        match receive(rx).await? {
            Response::UiUpdate {
                id: reply_id,
                registration,
                schema,
            } if reply_id == id => {
                if sent >= 8 {
                    return Err("单次 UI 事件最多返回 8 个页面更新".into());
                }
                if !ui_registration_allowed(entry, &registration) {
                    return Err(format!("运行时 UI 注册了未声明的页面 {registration}"));
                }
                schema.validate(UiValidationContext {
                    commands: &entry.manifest.commands,
                    runtime: entry.manifest.allows("ui.runtime"),
                })?;
                sent += 1;
                let _ = updates.send(crate::RuntimeUiEvent::Schema {
                    plugin: entry.manifest.id.clone(),
                    registration,
                    schema,
                });
            }
            Response::Result { id: reply_id, .. } if reply_id == id => return Ok(()),
            Response::Error {
                id: reply_id,
                code,
                message,
            } if reply_id == id => return Err(format!("{code} · {message}")),
            _ => return Err("运行时 UI 响应 ID 或类型不匹配".into()),
        }
    }
}

/// Persistent UI-only process. It owns declarative page state and receives component events;
/// serial commands remain separate host-authorized invocations.
pub(super) async fn ui_session(
    entry: Entry,
    mut requests: mpsc::UnboundedReceiver<UiEventRequest>,
    updates: std::sync::mpsc::Sender<crate::RuntimeUiEvent>,
    mut stop: oneshot::Receiver<()>,
    settings_json: Option<String>,
    app_dir: PathBuf,
) -> Result<(), String> {
    let path = entry.verify()?;
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    cmd.env("RUSTCOM_APP_DATA_DIR", &app_dir);
    cmd.env(
        "RUSTCOM_PLUGIN_DATA_DIR",
        app_dir.join("plugin-data").join(&entry.manifest.id),
    );
    if let Some(json) = settings_json {
        cmd.env("RUSTCOM_PLUGIN_SETTINGS", json);
    }
    let mut child = cmd
        .current_dir(&entry.source)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动插件 UI 进程 · {e}"))?;
    #[cfg(windows)]
    let process_tree = process_tree::Job::attach(&child).map_err(error)?;
    let mut stderr = child.stderr.take().ok_or("缺少诊断管道")?;
    tokio::spawn(async move {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
        }
    });
    let mut tx = child.stdin.take().ok_or("缺少插件输入管道")?;
    let mut rx = BufReader::new(child.stdout.take().ok_or("缺少插件输出管道")?);
    let api = entry.manifest.protocol();
    let plugin = entry.manifest.id.clone();
    let init_entry = entry.clone();
    let init_updates = updates.clone();
    let init = async move {
        send(
            &mut tx,
            &Request::Hello {
                api,
                plugin: plugin.clone(),
            },
        )
        .await?;
        match receive(&mut rx).await? {
            Response::Ready {
                api: ready_api,
                plugin: ready_plugin,
            } if ready_api == api && ready_plugin == plugin => {}
            _ => return Err::<(ChildStdin, Reader), String>("插件 UI 握手失败".into()),
        }
        send(
            &mut tx,
            &Request::UiInit {
                id: 1,
                session: 1,
            },
        )
        .await?;
        ui_reply(&mut rx, 1, &init_entry, &init_updates).await?;
        Ok::<(ChildStdin, Reader), String>((tx, rx))
    };
    let (mut tx, mut rx) = match tokio::select! {
        biased;
        _ = &mut stop => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Ok(());
        }
        result = tokio::time::timeout(Duration::from_secs(10), init) => {
            match result {
                Ok(result) => result,
                Err(_) => Err("插件 UI 初始化超时".into()),
            }
        }
    } {
        Ok(pair) => pair,
        Err(message) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            let _ = updates.send(crate::RuntimeUiEvent::Error {
                plugin: entry.manifest.id.clone(),
                message,
            });
            #[cfg(windows)]
            drop(process_tree);
            return Ok(());
        }
    };
    let mut next_id = 2u64;
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                #[cfg(windows)]
                drop(process_tree);
                return Ok(());
            }
            request = requests.recv() => {
                let Some(request) = request else {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    #[cfg(windows)]
                    drop(process_tree);
                    return Ok(());
                };
                let UiEventRequest::Event {
                    component,
                    event,
                    value,
                } = request
                else {
                    continue;
                };
                let id = next_id;
                next_id = next_id.wrapping_add(1).max(1);
                let reply = async {
                    send(
                        &mut tx,
                        &Request::UiEvent {
                            id,
                            component,
                            event,
                            value,
                        },
                    )
                    .await?;
                    tokio::time::timeout(
                        Duration::from_secs(5),
                        ui_reply(&mut rx, id, &entry, &updates),
                    )
                    .await
                    .map_err(|_| "插件 UI 事件响应超时".to_string())?
                }
                .await;
                if let Err(message) = reply {
                    let _ = updates.send(crate::RuntimeUiEvent::Error {
                        plugin: entry.manifest.id.clone(),
                        message: message.clone(),
                    });
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    #[cfg(windows)]
                    drop(process_tree);
                    return Ok(());
                }
            }
        }
    }
}

async fn embedded_init_reply(
    rx: &mut Reader,
    id: u64,
    entry: &Entry,
    updates: &std::sync::mpsc::Sender<crate::RuntimeUiEvent>,
) -> Result<(), String> {
    loop {
        match receive(rx).await? {
            Response::UiWindow {
                id: reply_id,
                handle,
            } if reply_id == id => {
                if handle == 0 {
                    return Err("插件返回了无效的窗口句柄".into());
                }
                let _ = updates.send(crate::RuntimeUiEvent::Window {
                    plugin: entry.manifest.id.clone(),
                    handle,
                });
            }
            Response::UiCommand {
                request,
                command,
                input,
            } => {
                if !entry
                    .manifest
                    .commands
                    .iter()
                    .any(|declared| declared.id == command)
                    || input.len() > MAX_INPUT
                {
                    return Err("嵌入式 UI 请求了未声明的命令或输入过长".into());
                }
                let _ = updates.send(crate::RuntimeUiEvent::Command {
                    plugin: entry.manifest.id.clone(),
                    request,
                    command,
                    input,
                });
            }
            Response::UiUpdate {
                id: reply_id,
                registration,
                schema,
            } if reply_id == id => {
                if !ui_registration_allowed(entry, &registration) {
                    return Err(format!("运行时 UI 注册了未声明的页面 {registration}"));
                }
                schema.validate(UiValidationContext {
                    commands: &entry.manifest.commands,
                    runtime: entry.manifest.allows("ui.runtime"),
                })?;
                let _ = updates.send(crate::RuntimeUiEvent::Schema {
                    plugin: entry.manifest.id.clone(),
                    registration,
                    schema,
                });
            }
            Response::Result { id: reply_id, .. } if reply_id == id => return Ok(()),
            Response::Error {
                id: reply_id,
                code,
                message,
            } if reply_id == id => return Err(format!("{code} · {message}")),
            Response::UiHostAction {
                request,
                action,
            } => embedded_host_action(&entry.manifest.id, request, action, updates)?,
            other => return Err(format!("嵌入式 UI 初始化响应无效：{other:?}")),
        }
    }
}

fn embedded_port_name_valid(port: &str) -> bool {
    !port.is_empty() && port.len() <= 512 && !port.chars().any(char::is_control)
}

fn embedded_host_action(
    plugin: &str,
    request: u64,
    action: UiHostAction,
    updates: &std::sync::mpsc::Sender<crate::RuntimeUiEvent>,
) -> Result<(), String> {
    match &action {
        UiHostAction::SelectPort { port: Some(port) } if !embedded_port_name_valid(port) => {
            return Err("嵌入式 UI 请求了无效的串口名称".into());
        }
        UiHostAction::ConfigurePort { port, baud, .. } => {
            if !embedded_port_name_valid(port) {
                return Err("嵌入式 UI 请求了无效的串口名称".into());
            }
            if !(50..=4_000_000).contains(baud) {
                return Err("嵌入式 UI 请求了无效的波特率".into());
            }
        }
        UiHostAction::Bookmark {
            target,
            title,
            preview,
            meta,
        } => {
            if target.trim().is_empty()
                || target.len() > 256
                || title.trim().is_empty()
                || title.len() > 256
                || preview.len() > 512
                || meta.len() > 256
            {
                return Err("嵌入式 UI 请求了无效的书签内容".into());
            }
        }
        UiHostAction::LogStart { session, ext } => {
            if session.trim().is_empty()
                || session.len() > 64
                || session.chars().any(char::is_control)
            {
                return Err("嵌入式 UI 请求了无效的日志会话名称".into());
            }
            if let Some(ext) = ext.as_deref()
                && !matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "log" | "jsonl" | "txt" | "csv"
                )
            {
                return Err("嵌入式 UI 请求了不支持的日志文件后缀".into());
            }
        }
        UiHostAction::LogWrite { session, content } => {
            if session.trim().is_empty()
                || session.len() > 64
                || session.chars().any(char::is_control)
                || content.len() > 32 * 1024
            {
                return Err("嵌入式 UI 提交了无效或过长的日志内容".into());
            }
        }
        UiHostAction::LogStop { session } => {
            if session.trim().is_empty()
                || session.len() > 64
                || session.chars().any(char::is_control)
            {
                return Err("嵌入式 UI 请求了无效的日志会话名称".into());
            }
        }
        _ => {}
    }
    let _ = updates.send(crate::RuntimeUiEvent::HostAction {
        plugin: plugin.to_owned(),
        request,
        action,
    });
    Ok(())
}

fn fit_panel(id: u64, mut panel: Panel) -> Panel {
    loop {
        let fits = serde_json::to_vec(&Request::UiPanel {
            id,
            panel: panel.clone(),
        })
        .map(|bytes| bytes.len() + 1 <= MAX_LINE)
        .unwrap_or(true);
        if fits {
            return panel;
        }
        if !panel.notes.is_empty() {
            panel.notes.clear();
        } else if !panel.logs.is_empty() {
            panel.logs.remove(0);
        } else if !panel.rows.is_empty() {
            panel.rows.pop();
        } else {
            return panel;
        }
    }
}

fn embedded_response(
    response: Response,
    entry: &Entry,
    updates: &std::sync::mpsc::Sender<crate::RuntimeUiEvent>,
) -> Result<(), String> {
    match response {
        Response::UiWindow { handle, .. } => {
            if handle == 0 {
                return Err("插件返回了无效的窗口句柄".into());
            }
            let _ = updates.send(crate::RuntimeUiEvent::Window {
                plugin: entry.manifest.id.clone(),
                handle,
            });
            Ok(())
        }
        Response::UiCommand {
            request,
            command,
            input,
        } => {
            if !entry
                .manifest
                .commands
                .iter()
                .any(|declared| declared.id == command)
                || input.len() > MAX_INPUT
            {
                return Err("嵌入式 UI 请求了未声明的命令或输入过长".into());
            }
            let _ = updates.send(crate::RuntimeUiEvent::Command {
                plugin: entry.manifest.id.clone(),
                request,
                command,
                input,
            });
            Ok(())
        }
        Response::UiUpdate {
            id: _,
            registration,
            schema,
        } => {
            if !ui_registration_allowed(entry, &registration) {
                return Err(format!("运行时 UI 注册了未声明的页面 {registration}"));
            }
            schema.validate(UiValidationContext {
                commands: &entry.manifest.commands,
                runtime: entry.manifest.allows("ui.runtime"),
            })?;
            let _ = updates.send(crate::RuntimeUiEvent::Schema {
                plugin: entry.manifest.id.clone(),
                registration,
                schema,
            });
            Ok(())
        }
        Response::Result { .. } => Ok(()),
        Response::Error {
            id: _,
            code,
            message,
        } => {
            let _ = updates.send(crate::RuntimeUiEvent::Error {
                plugin: entry.manifest.id.clone(),
                message: format!("{code} · {message}"),
            });
            Ok(())
        }
        Response::UiHostAction {
            request,
            action,
        } => embedded_host_action(&entry.manifest.id, request, action, updates),
        Response::UiSearchResult {
            request,
            total,
            mut hits,
            error,
        } => {
            hits.truncate(100);
            let _ = updates.send(crate::RuntimeUiEvent::SearchResult {
                plugin: entry.manifest.id.clone(),
                request,
                total,
                hits,
                error,
            });
            Ok(())
        }
        other => Err(format!("嵌入式 UI 返回了意外响应：{other:?}")),
    }
}

/// Persistent plugin-owned UI window session. The plugin creates its own
/// rendering tree/window; the host only exchanges native handle, geometry,
/// visibility and command requests over the existing JSON Lines pipe.
pub(super) async fn embedded_ui_session(
    entry: Entry,
    mut requests: mpsc::UnboundedReceiver<UiEventRequest>,
    updates: std::sync::mpsc::Sender<crate::RuntimeUiEvent>,
    mut stop: oneshot::Receiver<()>,
    settings_json: Option<String>,
    app_dir: PathBuf,
) -> Result<(), String> {
    let path = entry.verify()?;
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    cmd.env("RUSTCOM_PLUGIN_UI_MODE", "embedded_window");
    cmd.env("RUSTCOM_APP_DATA_DIR", &app_dir);
    cmd.env(
        "RUSTCOM_PLUGIN_DATA_DIR",
        app_dir.join("plugin-data").join(&entry.manifest.id),
    );
    if let Some(json) = settings_json {
        cmd.env("RUSTCOM_PLUGIN_SETTINGS", json);
    }
    let mut child = cmd
        .current_dir(&entry.source)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动插件嵌入式 UI 进程 · {e}"))?;
    #[cfg(windows)]
    let process_tree = process_tree::Job::attach(&child).map_err(error)?;
    let mut stderr = child.stderr.take().ok_or("缺少诊断管道")?;
    tokio::spawn(async move {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
        }
    });
    let mut tx = child.stdin.take().ok_or("缺少插件输入管道")?;
    let mut rx = BufReader::new(child.stdout.take().ok_or("缺少插件输出管道")?);
    let api = entry.manifest.protocol();
    let plugin = entry.manifest.id.clone();
    let init_entry = entry.clone();
    let init_updates = updates.clone();
    let init = async move {
        send(
            &mut tx,
            &Request::Hello {
                api,
                plugin: plugin.clone(),
            },
        )
        .await?;
        match receive(&mut rx).await? {
            Response::Ready {
                api: ready_api,
                plugin: ready_plugin,
            } if ready_api == api && ready_plugin == plugin => {}
            _ => return Err::<(ChildStdin, Reader), String>("插件嵌入式 UI 握手失败".into()),
        }
        send(
            &mut tx,
            &Request::UiWindowInit {
                id: 1,
                session: 1,
            },
        )
        .await?;
        embedded_init_reply(&mut rx, 1, &init_entry, &init_updates).await?;
        Ok::<(ChildStdin, Reader), String>((tx, rx))
    };
    let (mut tx, mut rx) = match tokio::select! {
        biased;
        _ = &mut stop => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Ok(());
        }
        result = tokio::time::timeout(Duration::from_secs(15), init) => match result {
            Ok(result) => result,
            Err(_) => Err("插件嵌入式 UI 初始化超时".into()),
        },
    } {
        Ok(pair) => pair,
        Err(message) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            let _ = updates.send(crate::RuntimeUiEvent::Error {
                plugin: entry.manifest.id.clone(),
                message,
            });
            #[cfg(windows)]
            drop(process_tree);
            return Ok(());
        }
    };

    let (response_tx, mut response_rx) =
        mpsc::unbounded_channel::<Result<Response, String>>();
    tokio::spawn(async move {
        loop {
            let result = receive(&mut rx).await;
            let failed = result.is_err();
            if response_tx.send(result).is_err() || failed {
                break;
            }
        }
    });

    let mut next_id = 2u64;
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                #[cfg(windows)]
                drop(process_tree);
                return Ok(());
            }
            request = requests.recv() => {
                let Some(request) = request else {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    #[cfg(windows)]
                    drop(process_tree);
                    return Ok(());
                };
                let id = next_id;
                next_id = next_id.wrapping_add(1).max(1);
                let message = match request {
                    UiEventRequest::Event { component, event, value } => Request::UiEvent {
                        id,
                        component,
                        event,
                        value,
                    },
                    UiEventRequest::Rect { x, y, width, height } => Request::UiRect {
                        id,
                        x,
                        y,
                        width: width.max(1),
                        height: height.max(1),
                    },
                    UiEventRequest::Visible { visible } => Request::UiVisible { id, visible },
                    UiEventRequest::CommandResult { request, ok, output } => {
                        Request::UiCommandResult {
                            id,
                            request,
                            ok,
                            output,
                        }
                    }
                    UiEventRequest::HostState { state } => Request::UiHostState { id, state },
                    UiEventRequest::HostResult {
                        request,
                        ok,
                        message,
                    } => Request::UiHostResult {
                        id,
                        request,
                        ok,
                        message,
                    },
                    UiEventRequest::Panel { panel } => Request::UiPanel {
                        id,
                        panel: fit_panel(id, panel),
                    },
                    UiEventRequest::Search {
                        request,
                        query,
                        regex,
                        case_sensitive,
                        direction,
                    } => Request::UiSearch {
                        id,
                        request,
                        query,
                        regex,
                        case_sensitive,
                        direction,
                    },
                    UiEventRequest::Navigate { target } => Request::UiNavigate { id, target },
                    UiEventRequest::Focus { focused } => Request::UiFocus { id, focused },
                };
                if let Err(message) = send(&mut tx, &message).await {
                    let _ = updates.send(crate::RuntimeUiEvent::Error {
                        plugin: entry.manifest.id.clone(),
                        message: message.clone(),
                    });
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    #[cfg(windows)]
                    drop(process_tree);
                    return Err(message);
                }
            }
            response = response_rx.recv() => {
                match response {
                    Some(Ok(response)) => {
                        if let Err(message) = embedded_response(response, &entry, &updates) {
                            let _ = updates.send(crate::RuntimeUiEvent::Error {
                                plugin: entry.manifest.id.clone(),
                                message: message.clone(),
                            });
                            let _ = child.start_kill();
                            let _ = child.wait().await;
                            #[cfg(windows)]
                            drop(process_tree);
                            return Err(message);
                        }
                    }
                    Some(Err(message)) => {
                        let _ = updates.send(crate::RuntimeUiEvent::Error {
                            plugin: entry.manifest.id.clone(),
                            message: message.clone(),
                        });
                        let _ = child.start_kill();
                        let _ = child.wait().await;
                        #[cfg(windows)]
                        drop(process_tree);
                        return Err(message);
                    }
                    None => {
                        let message = "插件嵌入式 UI 进程已退出".to_string();
                        let _ = updates.send(crate::RuntimeUiEvent::Error {
                            plugin: entry.manifest.id.clone(),
                            message: message.clone(),
                        });
                        let _ = child.start_kill();
                        let _ = child.wait().await;
                        #[cfg(windows)]
                        drop(process_tree);
                        return Err(message);
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod process_tree {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::ptr::{null, null_mut};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: RawHandle, name: *const u16) -> RawHandle;
        fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
        fn TerminateJobObject(job: RawHandle, code: u32) -> i32;
    }

    pub(super) struct Job(OwnedHandle);

    impl Job {
        pub(super) fn attach(child: &tokio::process::Child) -> io::Result<Self> {
            let process = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("missing child handle"))?;
            // SAFETY: null selects default security and an unnamed, non-inheritable job.
            let raw = unsafe { CreateJobObjectW(null_mut(), null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: CreateJobObjectW returned a new owned handle. Both handles
            // stay live through assignment, and only the job is owned here.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
            if unsafe { AssignProcessToJobObject(handle.as_raw_handle(), process) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: this private job remains open until after drop returns.
            unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
        }
    }
}
