mod common;

use common::TempDir;
use rustcom_plugin_api::{FieldKind, MAX_LINE, Manifest, Panel, Request, Response};
use rustcom_xmodem::protocol::{
    ACK, CANCEL, CRC_REQUEST, EOT, MAX_RETRIES, NAK, decode_frame, encode_frame,
};
use serde_json::json;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const ID: &str = "rustcom.xmodem";

fn binary_payload(len: usize) -> Vec<u8> {
    let pattern = [
        0x00, 0xFF, 0x1A, 0x01, 0x7F, 0x80, b'C', 0xAA, 0x55, 0x1A, 0x00,
    ];
    let mut data = Vec::with_capacity(len);
    for index in 0..len {
        data.push(pattern[index % pattern.len()]);
    }
    if let Some(last) = data.last_mut() {
        *last = 0x42;
    }
    assert_ne!(data.last().copied(), Some(0x1A));
    data
}

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr: Option<std::process::ChildStderr>,
}

impl Session {
    fn start(bind: Option<Request>, invoke: Request) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rustcom-xmodem"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn rustcom-xmodem");
        let stdin = child.stdin.take().expect("stdin pipe");
        let stdout = BufReader::new(child.stdout.take().expect("stdout pipe"));
        let stderr = child.stderr.take();
        let mut session = Self {
            child,
            stdin: Some(stdin),
            stdout,
            stderr,
        };
        session.send(&Request::Hello {
            api: 5,
            plugin: ID.into(),
        });
        match session.recv() {
            Some(Response::Ready { api, plugin }) => {
                assert_eq!(api, 5);
                assert_eq!(plugin, ID);
            }
            other => panic!("expected ready, got {other:?}"),
        }
        if let Some(bind) = bind {
            session.send(&bind);
        }
        session.send(&invoke);
        session
    }

    fn send(&mut self, request: &Request) {
        let mut line = serde_json::to_vec(request).expect("serialize host request");
        line.push(b'\n');
        assert!(
            line.len() <= MAX_LINE,
            "test host request exceeds line bound: {}",
            line.len()
        );
        let stdin = self.stdin.as_mut().expect("host stdin already closed");
        stdin.write_all(&line).expect("write host request");
        stdin.flush().expect("flush host request");
    }

    fn recv(&mut self) -> Option<Response> {
        let mut line = Vec::new();
        let count = self
            .stdout
            .by_ref()
            .take(MAX_LINE as u64)
            .read_until(b'\n', &mut line)
            .expect("read plugin output");
        if count == 0 {
            return None;
        }
        assert!(
            line.ends_with(b"\n"),
            "plugin line truncated or over 64 KiB: {} bytes",
            line.len()
        );
        assert!(line.len() <= MAX_LINE, "plugin line too long");
        Some(serde_json::from_slice(&line).expect("plugin emitted valid protocol JSON"))
    }

    fn close_stdin(&mut self) {
        self.stdin.take();
    }

    fn stderr_text(&mut self) -> String {
        let mut text = String::new();
        if let Some(mut stderr) = self.stderr.take() {
            let _ = stderr.read_to_string(&mut text);
        }
        text
    }
}

fn wait_plugin(session: &mut Session) -> ExitStatus {
    let start = Instant::now();
    loop {
        match session.child.try_wait().expect("wait plugin") {
            Some(status) => return status,
            None if start.elapsed() > Duration::from_secs(10) => {
                let _ = session.child.kill();
                let _ = session.child.wait();
                let stderr = session.stderr_text();
                panic!("plugin did not exit in time; stderr: {stderr}");
            }
            None => sleep(Duration::from_millis(5)),
        }
    }
}

fn assert_no_extra_stdout(session: &mut Session) {
    let extra = session.recv();
    assert!(
        extra.is_none(),
        "extra plugin output after terminal response: {extra:?}"
    );
}

fn bind_false() -> Request {
    Request::Bind {
        generation: 7,
        demo: false,
        usb_jtag: false,
    }
}

fn invoke_command(id: u64, command: &str, input: &str) -> Request {
    Request::Invoke {
        id,
        command: command.into(),
        input: input.into(),
    }
}

struct HostRun {
    views: Vec<Panel>,
    result: Option<String>,
    error: Option<(String, String)>,
}

fn push_view(views: &mut Vec<Panel>, id: u64, expected_id: u64, panel: Panel) {
    assert_eq!(id, expected_id);
    panel.validate().expect("valid panel");
    views.push(panel);
    assert!(views.len() <= 8, "command exceeded 8 views");
}

#[derive(Clone, Copy)]
enum SenderMode {
    Success,
    AlwaysNak,
}

struct SenderPeer {
    mode: SenderMode,
    started: bool,
    pending: VecDeque<u8>,
    expected_seq: u8,
    received: Vec<u8>,
    blocks: u32,
    frame_attempts: u32,
    can_seen: bool,
    eot_seen: bool,
    empty_reads: u32,
    read_limits: Vec<(usize, u64)>,
}

impl SenderPeer {
    fn new(mode: SenderMode) -> Self {
        let mut pending = VecDeque::new();
        pending.push_back(CRC_REQUEST);
        Self {
            mode,
            started: false,
            pending,
            expected_seq: 1,
            received: Vec::new(),
            blocks: 0,
            frame_attempts: 0,
            can_seen: false,
            eot_seen: false,
            empty_reads: 0,
            read_limits: Vec::new(),
        }
    }

    fn read_response(&mut self, max_bytes: usize, timeout_ms: u64) -> Vec<u8> {
        self.read_limits.push((max_bytes, timeout_ms));
        if self.pending.is_empty() {
            self.empty_reads += 1;
            return Vec::new();
        }
        let byte = self.pending.pop_front().unwrap();
        if byte == CRC_REQUEST {
            self.started = true;
        }
        vec![byte]
    }

    fn on_exchange(&mut self, data: &[u8]) {
        if data == CANCEL.as_slice() {
            self.can_seen = true;
            return;
        }
        if data.len() == 1 && data[0] == EOT {
            assert!(self.started);
            self.eot_seen = true;
            self.pending.push_back(ACK);
            return;
        }
        assert!(self.started, "sender wrote before receiving C");
        self.frame_attempts += 1;
        match self.mode {
            SenderMode::AlwaysNak => self.pending.push_back(NAK),
            SenderMode::Success => {
                let frame = decode_frame(data).expect("plugin sent a valid XMODEM-CRC frame");
                assert_eq!(
                    frame.block_number, self.expected_seq,
                    "unexpected block sequence"
                );
                self.received.extend_from_slice(&frame.data);
                self.blocks += 1;
                self.expected_seq = self.expected_seq.wrapping_add(1);
                self.pending.push_back(ACK);
            }
        }
    }

    fn trimmed_payload(&self) -> Vec<u8> {
        let mut data = self.received.clone();
        while data.last() == Some(&0x1A) {
            data.pop();
        }
        data
    }
}

fn drive_sender(session: &mut Session, mode: SenderMode) -> (HostRun, SenderPeer) {
    let id = 7;
    let mut peer = SenderPeer::new(mode);
    let mut views = Vec::new();
    loop {
        let Some(response) = session.recv() else {
            panic!("plugin exited before result/error");
        };
        match response {
            Response::View { id: n, panel } => push_view(&mut views, n, id, panel),
            Response::Read {
                id: n,
                max_bytes,
                timeout_ms,
                ..
            } => {
                assert_eq!(n, id);
                assert!(
                    (1..=4096).contains(&max_bytes),
                    "read max_bytes out of bounds: {max_bytes}"
                );
                assert!(
                    (1..=240_000).contains(&timeout_ms),
                    "read timeout_ms out of bounds: {timeout_ms}"
                );
                let bytes = peer.read_response(max_bytes, timeout_ms);
                session.send(&Request::Received {
                    id: n,
                    hex: hex::encode(bytes),
                });
            }
            Response::Exchange {
                id: n,
                tx,
                until,
                timeout_ms,
                ..
            } => {
                assert_eq!(n, id);
                assert!(
                    until.is_empty(),
                    "XMODEM frames/control must use write-only exchange"
                );
                assert!(
                    (1..=240_000).contains(&timeout_ms),
                    "exchange timeout_ms out of bounds: {timeout_ms}"
                );
                let data = hex::decode(&tx).expect("plugin exchange tx is HEX");
                peer.on_exchange(&data);
                session.send(&Request::Received {
                    id: n,
                    hex: String::new(),
                });
            }
            Response::Result { id: n, output } => {
                assert_eq!(n, id);
                assert_no_extra_stdout(session);
                let status = wait_plugin(session);
                let stderr = session.stderr_text();
                assert!(status.success(), "plugin exit {status}; stderr: {stderr}");
                return (
                    HostRun {
                        views,
                        result: Some(output),
                        error: None,
                    },
                    peer,
                );
            }
            Response::Error {
                id: n,
                code,
                message,
            } => {
                assert_eq!(n, id);
                assert_no_extra_stdout(session);
                let status = wait_plugin(session);
                let stderr = session.stderr_text();
                assert!(
                    status.success(),
                    "structured command error should exit cleanly: {status}; stderr: {stderr}"
                );
                return (
                    HostRun {
                        views,
                        result: None,
                        error: Some((code, message)),
                    },
                    peer,
                );
            }
            other => panic!("unexpected plugin response: {other:?}"),
        }
    }
}

struct ReceiverPeer {
    payload: Vec<u8>,
    total_blocks: usize,
    next_index: usize,
    pending: Vec<u8>,
    c_seen: bool,
    acks_received: u32,
    can_seen: bool,
    finished: bool,
    read_chunk: usize,
    read_requests: u32,
    read_limits: Vec<(usize, u64)>,
}

impl ReceiverPeer {
    fn new(payload: Vec<u8>, read_chunk: usize) -> Self {
        let total_blocks = payload.len().div_ceil(128);
        Self {
            payload,
            total_blocks,
            next_index: 0,
            pending: Vec::new(),
            c_seen: false,
            acks_received: 0,
            can_seen: false,
            finished: false,
            read_chunk,
            read_requests: 0,
            read_limits: Vec::new(),
        }
    }

    fn load_current(&mut self) {
        self.pending.clear();
        if self.next_index > self.total_blocks {
            return;
        }
        if self.next_index == self.total_blocks {
            self.pending.push(EOT);
            return;
        }
        let start = self.next_index * 128;
        let end = (start + 128).min(self.payload.len());
        let block_number = (self.next_index as u8).wrapping_add(1);
        let frame = encode_frame(block_number, &self.payload[start..end])
            .expect("encode peer frame")
            .to_vec();
        self.pending = frame;
    }

    fn on_exchange(&mut self, data: &[u8]) {
        if data == CANCEL.as_slice() {
            self.can_seen = true;
            self.pending.clear();
            return;
        }
        if data.len() == 1 && data[0] == CRC_REQUEST {
            if !self.c_seen {
                self.c_seen = true;
                self.load_current();
            }
            return;
        }
        if data.len() == 1 && data[0] == ACK {
            assert!(self.c_seen, "ACK before CRC request");
            self.acks_received += 1;
            if self.next_index < self.total_blocks {
                self.next_index += 1;
                self.load_current();
            } else if self.next_index == self.total_blocks {
                self.finished = true;
                self.next_index += 1;
                self.pending.clear();
            } else {
                panic!("extra ACK after EOT");
            }
            return;
        }
        if data.len() == 1 && data[0] == NAK {
            self.load_current();
            return;
        }
        panic!("unexpected receiver plugin exchange: {}", hex::encode(data));
    }

    fn read_response(&mut self, max_bytes: usize, timeout_ms: u64) -> Vec<u8> {
        self.read_requests += 1;
        self.read_limits.push((max_bytes, timeout_ms));
        if self.pending.is_empty() {
            return Vec::new();
        }
        let take = self.read_chunk.min(max_bytes).min(self.pending.len());
        self.pending.drain(..take).collect()
    }
}

fn drive_receiver(session: &mut Session, peer: ReceiverPeer, id: u64) -> (HostRun, ReceiverPeer) {
    let mut peer = peer;
    let mut views = Vec::new();
    loop {
        let Some(response) = session.recv() else {
            panic!("plugin exited before result/error");
        };
        match response {
            Response::View { id: n, panel } => push_view(&mut views, n, id, panel),
            Response::Read {
                id: n,
                max_bytes,
                timeout_ms,
                ..
            } => {
                assert_eq!(n, id);
                assert!((1..=4096).contains(&max_bytes));
                assert!((1..=240_000).contains(&timeout_ms));
                let bytes = peer.read_response(max_bytes, timeout_ms);
                session.send(&Request::Received {
                    id: n,
                    hex: hex::encode(bytes),
                });
            }
            Response::Exchange {
                id: n,
                tx,
                until,
                timeout_ms,
                ..
            } => {
                assert_eq!(n, id);
                assert!(
                    until.is_empty(),
                    "receiver commands must use write-only exchange"
                );
                assert!((1..=240_000).contains(&timeout_ms));
                let data = hex::decode(&tx).expect("plugin exchange tx is HEX");
                peer.on_exchange(&data);
                session.send(&Request::Received {
                    id: n,
                    hex: String::new(),
                });
            }
            Response::Result { id: n, output } => {
                assert_eq!(n, id);
                assert_no_extra_stdout(session);
                let status = wait_plugin(session);
                let stderr = session.stderr_text();
                assert!(status.success(), "plugin exit {status}; stderr: {stderr}");
                return (
                    HostRun {
                        views,
                        result: Some(output),
                        error: None,
                    },
                    peer,
                );
            }
            Response::Error {
                id: n,
                code,
                message,
            } => {
                assert_eq!(n, id);
                assert_no_extra_stdout(session);
                let status = wait_plugin(session);
                let stderr = session.stderr_text();
                assert!(
                    status.success(),
                    "structured command error should exit cleanly: {status}; stderr: {stderr}"
                );
                return (
                    HostRun {
                        views,
                        result: None,
                        error: Some((code, message)),
                    },
                    peer,
                );
            }
            other => panic!("unexpected plugin response: {other:?}"),
        }
    }
}

#[test]
fn manifest_matches_phase5_contract() {
    let manifest: Manifest =
        serde_json::from_str(include_str!("../plugin.json")).expect("parse plugin.json");
    manifest.validate().expect("manifest validates");
    assert_eq!(manifest.id, "rustcom.xmodem");
    assert_eq!(manifest.tab.as_deref(), Some("XMODEM"));
    assert_eq!(manifest.version, "0.1.0");
    assert_eq!(manifest.api_min, 5);
    assert_eq!(manifest.api_max, 5);
    assert_eq!(manifest.entry, "rustcom-xmodem.exe");
    assert_eq!(manifest.protocol(), 5);
    assert!(manifest.allows("command"));
    assert!(manifest.allows("serial.exchange"));
    assert!(manifest.allows("serial.stream"));
    assert!(!manifest.allows("serial.control"));
    assert_eq!(manifest.groups.len(), 1);
    let group = manifest.groups[0].title.clone();
    assert_eq!(manifest.commands.len(), 2);
    for command in &manifest.commands {
        assert!(command.serial);
        assert_eq!(command.group.as_deref(), Some(group.as_str()));
        assert!(
            command
                .confirm
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
        );
        assert!(
            command
                .timeout_secs
                .is_some_and(|timeout| (1..=900).contains(&timeout)),
            "explicit timeout_secs required: {}",
            command.id
        );
    }
    let send = manifest
        .commands
        .iter()
        .find(|command| command.id == "send")
        .expect("send command");
    assert_eq!(send.fields.len(), 1);
    assert_eq!(send.fields[0].id, "file");
    assert_eq!(send.fields[0].kind, FieldKind::File);
    let receive = manifest
        .commands
        .iter()
        .find(|command| command.id == "receive")
        .expect("receive command");
    assert_eq!(receive.fields.len(), 2);
    assert_eq!(receive.fields[0].id, "folder");
    assert_eq!(receive.fields[0].kind, FieldKind::Folder);
    assert_eq!(receive.fields[1].id, "filename");
    assert_eq!(receive.fields[1].kind, FieldKind::Text);
    assert_eq!(receive.fields[1].default, "received.bin");
}

#[test]
fn send_process_handshake_views_and_result() {
    let temp = TempDir::new("host-send");
    let payload = binary_payload(500);
    let file = temp.path().join("firmware.bin");
    fs::write(&file, &payload).unwrap();
    let input = json!({"file": file.to_string_lossy()}).to_string();
    let mut session = Session::start(Some(bind_false()), invoke_command(7, "send", &input));
    let (run, peer) = drive_sender(&mut session, SenderMode::Success);
    let output = run.result.expect("send should return result");
    assert!(run.error.is_none());
    assert!(
        (2..=8).contains(&run.views.len()),
        "expected initial + final views, got {}",
        run.views.len()
    );
    let last = run.views.last().unwrap();
    assert!(
        last.rows
            .iter()
            .any(|[_, value]| value.contains("发送完成")),
        "{:?}",
        last.rows
    );
    assert!(
        output.contains("已发送") && output.contains("firmware.bin") && output.contains("500"),
        "{output}"
    );
    assert_eq!(peer.trimmed_payload(), payload);
    assert_eq!(peer.blocks, 4);
    assert_eq!(peer.frame_attempts, 4);
    assert_eq!(peer.empty_reads, 0);
    assert!(!peer.can_seen);
    assert!(peer.eot_seen);
    assert!(peer.started);
    assert!(
        peer.read_limits
            .iter()
            .all(|&(max, timeout)| (1..=4096).contains(&max) && (1..=240_000).contains(&timeout))
    );
}

#[test]
fn send_process_retry_exhaustion_cancels_and_reports_error() {
    let temp = TempDir::new("host-send-fail");
    let payload = binary_payload(200);
    let file = temp.path().join("firmware.bin");
    fs::write(&file, &payload).unwrap();
    let input = json!({"file": file.to_string_lossy()}).to_string();
    let mut session = Session::start(Some(bind_false()), invoke_command(7, "send", &input));
    let (run, peer) = drive_sender(&mut session, SenderMode::AlwaysNak);
    assert!(
        run.result.is_none(),
        "failed transfer must not report success"
    );
    let (code, message) = run.error.expect("error response");
    assert_eq!(code, "xmodem_error");
    assert!(
        message.contains("重试") || message.contains("块"),
        "{message}"
    );
    assert!(peer.can_seen, "protocol failure must emit CAN CAN");
    assert_eq!(peer.frame_attempts, MAX_RETRIES);
    assert!(!peer.eot_seen);
    assert!(peer.received.is_empty());
    assert_eq!(
        run.views.len(),
        1,
        "only the initial panel precedes failure"
    );
}

#[test]
fn receive_process_handshake_views_result_and_file_bytes() {
    let temp = TempDir::new("host-receive");
    let payload = binary_payload(500);
    let folder = temp.path().to_string_lossy().to_string();
    let input = json!({"folder": folder, "filename": "received.bin"}).to_string();
    let mut session = Session::start(Some(bind_false()), invoke_command(9, "receive", &input));
    let peer = ReceiverPeer::new(payload.clone(), 40);
    let (run, peer) = drive_receiver(&mut session, peer, 9);
    let output = run.result.expect("receive should return result");
    assert!(run.error.is_none());
    assert!(
        (2..=8).contains(&run.views.len()),
        "expected initial + final views, got {}",
        run.views.len()
    );
    let last = run.views.last().unwrap();
    assert!(
        last.rows
            .iter()
            .any(|[_, value]| value.contains("接收完成")),
        "{:?}",
        last.rows
    );
    assert!(
        output.contains("已接收")
            && output.contains("received.bin")
            && output.contains("500")
            && output.contains("0x1A"),
        "{output}"
    );
    assert!(peer.finished);
    assert!(peer.c_seen);
    assert!(!peer.can_seen);
    assert_eq!(peer.acks_received, 4 + 1);
    assert!(peer.read_requests > 4, "chunked reads should split frames");
    assert!(
        peer.read_limits
            .iter()
            .all(|&(max, timeout)| (1..=4096).contains(&max) && (1..=240_000).contains(&timeout))
    );
    let saved = fs::read(temp.path().join("received.bin")).expect("received file exists");
    assert_eq!(saved, payload);
}

#[test]
fn receive_process_refuses_overwrite_and_traversal() {
    let temp = TempDir::new("host-receive-refuse");
    let folder = temp.path().to_string_lossy().to_string();
    let existing = temp.path().join("received.bin");
    fs::write(&existing, b"keep me").unwrap();

    // Existing target: structured error, no view, no overwrite, clean exit.
    let input = json!({"folder": folder, "filename": "received.bin"}).to_string();
    let mut session = Session::start(Some(bind_false()), invoke_command(9, "receive", &input));
    match session.recv() {
        Some(Response::Error {
            id: 9,
            code,
            message,
        }) => {
            assert_eq!(code, "xmodem_error");
            assert!(message.contains("拒绝覆盖"), "{message}");
        }
        other => panic!("expected error response, got {other:?}"),
    }
    assert_no_extra_stdout(&mut session);
    let status = wait_plugin(&mut session);
    let stderr = session.stderr_text();
    assert!(status.success(), "stderr: {stderr}");
    assert_eq!(fs::read(&existing).unwrap(), b"keep me");

    // Path traversal: rejected before any serial exchange or file creation.
    let input = json!({"folder": folder, "filename": "../escape.bin"}).to_string();
    let mut session = Session::start(Some(bind_false()), invoke_command(10, "receive", &input));
    match session.recv() {
        Some(Response::Error {
            id: 10,
            code,
            message,
        }) => {
            assert_eq!(code, "xmodem_error");
            assert!(
                message.contains("路径") || message.contains("分隔符"),
                "{message}"
            );
        }
        other => panic!("expected error response, got {other:?}"),
    }
    assert_no_extra_stdout(&mut session);
    let status = wait_plugin(&mut session);
    let stderr = session.stderr_text();
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn bind_demo_is_rejected_before_touching_serial() {
    let temp = TempDir::new("host-demo");
    let file = temp.path().join("firmware.bin");
    fs::write(&file, binary_payload(50)).unwrap();
    let input = json!({"file": file.to_string_lossy()}).to_string();
    let bind = Request::Bind {
        generation: 7,
        demo: true,
        usb_jtag: false,
    };
    let mut session = Session::start(Some(bind), invoke_command(11, "send", &input));
    match session.recv() {
        Some(Response::Error {
            id: 11,
            code,
            message,
        }) => {
            assert_eq!(code, "xmodem_error");
            assert!(message.contains("模拟回环"), "{message}");
        }
        other => panic!("expected error response, got {other:?}"),
    }
    assert_no_extra_stdout(&mut session);
    let status = wait_plugin(&mut session);
    let stderr = session.stderr_text();
    assert!(status.success(), "stderr: {stderr}");
}

#[test]
fn disconnect_cancels_process_without_terminal_success() {
    // Outbound transfer: close the host pipe after the initial view.
    let temp = TempDir::new("host-disconnect-send");
    let file = temp.path().join("firmware.bin");
    fs::write(&file, binary_payload(200)).unwrap();
    let input = json!({"file": file.to_string_lossy()}).to_string();
    let mut session = Session::start(Some(bind_false()), invoke_command(7, "send", &input));
    match session.recv() {
        Some(Response::View { id: 7, panel }) => panel.validate().unwrap(),
        other => panic!("expected initial view, got {other:?}"),
    }
    session.close_stdin();
    while let Some(response) = session.recv() {
        assert!(
            !matches!(response, Response::Result { .. } | Response::Error { .. }),
            "disconnect must not produce a terminal response: {response:?}"
        );
    }
    let status = wait_plugin(&mut session);
    let stderr = session.stderr_text();
    assert!(
        !status.success(),
        "disconnect should exit non-zero; stderr: {stderr}"
    );
    assert!(
        stderr.contains("host closed") || stderr.contains("握手"),
        "unexpected stderr: {stderr}"
    );

    // Inbound transfer: disconnect before any data leaves no residual file.
    let folder = TempDir::new("host-disconnect-receive");
    let input = json!({
        "folder": folder.path().to_string_lossy(),
        "filename": "received.bin"
    })
    .to_string();
    let mut session = Session::start(Some(bind_false()), invoke_command(9, "receive", &input));
    match session.recv() {
        Some(Response::View { id: 9, panel }) => panel.validate().unwrap(),
        other => panic!("expected initial view, got {other:?}"),
    }
    session.close_stdin();
    while let Some(response) = session.recv() {
        assert!(
            !matches!(response, Response::Result { .. } | Response::Error { .. }),
            "disconnect must not produce a terminal response: {response:?}"
        );
    }
    let status = wait_plugin(&mut session);
    let stderr = session.stderr_text();
    assert!(
        !status.success(),
        "disconnect should exit non-zero; stderr: {stderr}"
    );
    assert!(
        !folder.path().join("received.bin").exists(),
        "no partial receive file should be left behind"
    );
}
