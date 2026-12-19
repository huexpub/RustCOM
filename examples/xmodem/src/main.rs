use rustcom_plugin_api::Panel;
use rustcom_plugin_sdk::{Bind, Client, Error as SdkError, Invocation, Transport};
use rustcom_xmodem::args::{parse_fields, required};
use rustcom_xmodem::files::{prepare_receive_target, read_send_file, save_new_file};
use rustcom_xmodem::protocol::{self, Failure, Link, ReceiveSummary, SendSummary};

const ID: &str = "rustcom.xmodem";
const API: u32 = 5;
const ERROR_CODE: &str = "xmodem_error";
const PANEL_TITLE: &str = "XMODEM 传输";
const MAX_PROGRESS_VIEWS: usize = 6;
/// Receiver progress milestones in blocks (unknown total): one start view,
/// at most six progress views, one final view = 8 total (the SDK/host cap).
const RECEIVE_PROGRESS_STEPS: [usize; MAX_PROGRESS_VIEWS] = [1, 8, 64, 512, 4096, 16384];

enum Outcome {
    /// Command or peer-protocol failure: report a structured `Response::Error`.
    Command(String),
    /// Host/SDK channel failure: exit non-zero without pretending success.
    Link(String),
}

impl From<SdkError> for Outcome {
    fn from(error: SdkError) -> Self {
        Self::Link(error.to_string())
    }
}

struct ProgressReporter {
    sender: bool,
    label: String,
    total_bytes: Option<usize>,
    total_blocks: Option<usize>,
    progress_views: usize,
    last_bucket: usize,
    receive_step: usize,
}

impl ProgressReporter {
    fn sender(label: String, total_bytes: usize) -> Self {
        let total_blocks = total_bytes.div_ceil(protocol::BLOCK_DATA);
        Self {
            sender: true,
            label,
            total_bytes: Some(total_bytes),
            total_blocks: Some(total_blocks),
            progress_views: 0,
            last_bucket: 0,
            receive_step: 0,
        }
    }

    fn receiver(label: String) -> Self {
        Self {
            sender: false,
            label,
            total_bytes: None,
            total_blocks: None,
            progress_views: 0,
            last_bucket: 0,
            receive_step: 0,
        }
    }

    fn next_panel(&mut self, done_blocks: usize, total_hint: Option<usize>) -> Option<Panel> {
        if self.progress_views >= MAX_PROGRESS_VIEWS {
            return None;
        }
        if self.sender {
            let total = total_hint.or(self.total_blocks)?;
            if total == 0 || done_blocks == 0 || done_blocks >= total {
                return None;
            }
            let bucket = done_blocks * MAX_PROGRESS_VIEWS / total;
            if bucket <= self.last_bucket {
                return None;
            }
            self.last_bucket = bucket;
        } else {
            if self.receive_step >= RECEIVE_PROGRESS_STEPS.len()
                || done_blocks < RECEIVE_PROGRESS_STEPS[self.receive_step]
            {
                return None;
            }
            while self.receive_step < RECEIVE_PROGRESS_STEPS.len()
                && done_blocks >= RECEIVE_PROGRESS_STEPS[self.receive_step]
            {
                self.receive_step += 1;
            }
        }
        self.progress_views += 1;
        Some(if self.sender {
            self.sender_panel(done_blocks)
        } else {
            self.receiver_panel(done_blocks)
        })
    }

    fn sender_panel(&self, done_blocks: usize) -> Panel {
        let total_blocks = self.total_blocks.unwrap_or(0);
        let total_bytes = self.total_bytes.unwrap_or(0);
        let sent_bytes = (done_blocks * protocol::BLOCK_DATA).min(total_bytes);
        let percent = (done_blocks * 100).checked_div(total_blocks).unwrap_or(0);
        Panel {
            title: PANEL_TITLE.into(),
            rows: vec![
                ["方向".into(), "发送（本机 → 对端）".into()],
                ["文件".into(), self.label.clone()],
                ["状态".into(), "传输中".into()],
                [
                    "进度".into(),
                    format!("{done_blocks}/{total_blocks} 块（{percent}%）"),
                ],
                ["已发送".into(), format!("{sent_bytes}/{total_bytes} 字节")],
            ],
            logs: vec![],
            notes: vec![],
        }
    }

    fn receiver_panel(&self, done_blocks: usize) -> Panel {
        Panel {
            title: PANEL_TITLE.into(),
            rows: vec![
                ["方向".into(), "接收（对端 → 本机）".into()],
                ["保存文件".into(), self.label.clone()],
                ["状态".into(), "接收中".into()],
                [
                    "进度".into(),
                    format!(
                        "已接收 {done_blocks} 块 · {} 字节",
                        done_blocks.saturating_mul(protocol::BLOCK_DATA)
                    ),
                ],
            ],
            logs: vec![],
            notes: vec![],
        }
    }
}

struct HostLink<'a, T: Transport> {
    client: &'a mut Client<T>,
    reporter: ProgressReporter,
}

impl<'a, T: Transport> HostLink<'a, T> {
    fn new(client: &'a mut Client<T>, reporter: ProgressReporter) -> Self {
        Self { client, reporter }
    }
}

impl<T: Transport> Link for HostLink<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.client
            .write(bytes, protocol::WRITE_TIMEOUT_MS)
            .map_err(|error| error.to_string())
    }

    fn read(&mut self, max_bytes: usize, timeout_ms: u64) -> Result<Option<Vec<u8>>, String> {
        self.client
            .read(max_bytes, timeout_ms)
            .map_err(|error| error.to_string())
    }

    fn progress(&mut self, done_blocks: usize, total_blocks: Option<usize>) -> Result<(), String> {
        if let Some(panel) = self.reporter.next_panel(done_blocks, total_blocks) {
            self.client.view(panel).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

fn initial_panel_sender(label: &str, bytes: usize, blocks: usize) -> Panel {
    Panel {
        title: PANEL_TITLE.into(),
        rows: vec![
            ["方向".into(), "发送（本机 → 对端）".into()],
            ["文件".into(), label.into()],
            ["状态".into(), "等待接收端发送 C…".into()],
            ["待发送".into(), format!("{bytes} 字节（{blocks} 块）")],
        ],
        logs: vec![],
        notes: vec![],
    }
}

fn initial_panel_receiver(filename: &str) -> Panel {
    Panel {
        title: PANEL_TITLE.into(),
        rows: vec![
            ["方向".into(), "接收（对端 → 本机）".into()],
            ["保存文件".into(), filename.into()],
            ["状态".into(), "已发送 C，等待发送端数据…".into()],
        ],
        logs: vec![],
        notes: vec![],
    }
}

fn final_panel_sender(label: &str, summary: &SendSummary) -> Panel {
    Panel {
        title: PANEL_TITLE.into(),
        rows: vec![
            ["方向".into(), "发送（本机 → 对端）".into()],
            ["文件".into(), label.into()],
            ["状态".into(), "发送完成".into()],
            [
                "数据量".into(),
                format!("{} 字节（{} 块）", summary.bytes, summary.blocks),
            ],
            ["重试".into(), format!("{} 次", summary.retries)],
        ],
        logs: vec![format!(
            "XMODEM-CRC 发送完成 · {label} · {} 字节（{} 块）",
            summary.bytes, summary.blocks
        )],
        notes: vec![],
    }
}

fn final_panel_receiver(filename: &str, summary: &ReceiveSummary) -> Panel {
    Panel {
        title: PANEL_TITLE.into(),
        rows: vec![
            ["方向".into(), "接收（对端 → 本机）".into()],
            ["保存文件".into(), filename.into()],
            ["状态".into(), "接收完成".into()],
            [
                "数据量".into(),
                format!(
                    "{} 字节（{} 块，去除末尾 0x1A 填充 {} 字节）",
                    summary.data.len(),
                    summary.blocks,
                    summary.padding_trimmed
                ),
            ],
        ],
        logs: vec![format!(
            "XMODEM-CRC 接收完成 · {filename} · {} 字节（{} 块）",
            summary.data.len(),
            summary.blocks
        )],
        notes: vec![],
    }
}

fn execute_send<T: Transport>(
    client: &mut Client<T>,
    input: &str,
) -> Result<(Panel, String), Outcome> {
    let fields = parse_fields(input, &["file"]).map_err(Outcome::Command)?;
    let file = required(&fields, "file").map_err(Outcome::Command)?;
    let (data, label) = read_send_file(file).map_err(Outcome::Command)?;
    let blocks = data.len().div_ceil(protocol::BLOCK_DATA);
    client
        .view(initial_panel_sender(&label, data.len(), blocks))
        .map_err(Outcome::from)?;
    let reporter = ProgressReporter::sender(label.clone(), data.len());
    let result = {
        let mut link = HostLink::new(client, reporter);
        protocol::send(&mut link, &data)
    };
    let summary = match result {
        Ok(summary) => summary,
        Err(Failure::Link(message)) => return Err(Outcome::Link(message)),
        Err(Failure::Protocol(message)) => return Err(Outcome::Command(message)),
    };
    let output = format!(
        "[XMODEM] 已发送 {label} · {} 字节（{} 块）",
        summary.bytes, summary.blocks
    );
    Ok((final_panel_sender(&label, &summary), output))
}

fn execute_receive<T: Transport>(
    client: &mut Client<T>,
    input: &str,
) -> Result<(Panel, String), Outcome> {
    let fields = parse_fields(input, &["folder", "filename"]).map_err(Outcome::Command)?;
    let folder = required(&fields, "folder").map_err(Outcome::Command)?;
    let filename = required(&fields, "filename").map_err(Outcome::Command)?;
    let target = prepare_receive_target(folder, filename).map_err(Outcome::Command)?;
    client
        .view(initial_panel_receiver(&target.filename))
        .map_err(Outcome::from)?;
    let reporter = ProgressReporter::receiver(target.filename.clone());
    let result = {
        let mut link = HostLink::new(client, reporter);
        protocol::receive(&mut link)
    };
    let summary = match result {
        Ok(summary) => summary,
        Err(Failure::Link(message)) => return Err(Outcome::Link(message)),
        Err(Failure::Protocol(message)) => return Err(Outcome::Command(message)),
    };
    save_new_file(&target, &summary.data).map_err(Outcome::Command)?;
    let output = format!(
        "[XMODEM] 已接收 {} · {} 字节（{} 块，已去除末尾 0x1A 填充 {} 字节，已保存为新文件）",
        target.filename,
        summary.data.len(),
        summary.blocks,
        summary.padding_trimmed
    );
    Ok((final_panel_receiver(&target.filename, &summary), output))
}

fn execute<T: Transport>(
    client: &mut Client<T>,
    bind: &Bind,
    invocation: &Invocation,
) -> Result<(Panel, String), Outcome> {
    if bind.demo {
        return Err(Outcome::Command(
            "当前串口是模拟回环，不模拟 XMODEM 对端；请连接真实目标或使用外部模拟对端".into(),
        ));
    }
    match invocation.command.as_str() {
        "send" => execute_send(client, &invocation.input),
        "receive" => execute_receive(client, &invocation.input),
        other => Err(Outcome::Command(format!("未知命令 {other}"))),
    }
}

fn run() -> Result<(), String> {
    let mut client =
        Client::connect_stdio(ID, API).map_err(|error| format!("握手失败：{error}"))?;
    let bind = client
        .bind()
        .map_err(|error| format!("读取串口绑定失败：{error}"))?;
    let invocation = client
        .invoke()
        .map_err(|error| format!("读取调用失败：{error}"))?;
    match execute(&mut client, &bind, &invocation) {
        Ok((panel, output)) => {
            client
                .view(panel)
                .map_err(|error| format!("发送结果面板失败：{error}"))?;
            client
                .finish(output)
                .map_err(|error| format!("发送结果失败：{error}"))?;
            Ok(())
        }
        Err(Outcome::Command(message)) => {
            client
                .error(ERROR_CODE, message)
                .map_err(|error| format!("发送错误响应失败：{error}"))?;
            Ok(())
        }
        Err(Outcome::Link(message)) => Err(message),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("rustcom.xmodem: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_reporter_stays_within_eight_total_views() {
        let total_bytes = protocol::MAX_FILE_SIZE;
        let total_blocks = total_bytes.div_ceil(protocol::BLOCK_DATA);
        let mut reporter = ProgressReporter::sender("firmware.bin".into(), total_bytes);
        let mut views = 0;
        for done in 1..=total_blocks {
            if let Some(panel) = reporter.next_panel(done, Some(total_blocks)) {
                panel.validate().unwrap();
                views += 1;
            }
        }
        assert!((1..=MAX_PROGRESS_VIEWS).contains(&views), "{views}");
        assert_eq!(reporter.progress_views, views);

        let mut reporter = ProgressReporter::receiver("received.bin".into());
        let mut views = 0;
        for done in 1..=total_blocks {
            if let Some(panel) = reporter.next_panel(done, None) {
                panel.validate().unwrap();
                views += 1;
            }
        }
        assert_eq!(views, MAX_PROGRESS_VIEWS);
        assert!(views + 2 <= rustcom_plugin_sdk::MAX_VIEWS);
        assert!(reporter.next_panel(total_blocks + 1, None).is_none());
    }

    #[test]
    fn initial_and_final_panels_are_valid() {
        let send = final_panel_sender(
            "firmware.bin",
            &SendSummary {
                blocks: 3,
                bytes: 300,
                retries: 1,
            },
        );
        send.validate().unwrap();
        initial_panel_sender("firmware.bin", 300, 3)
            .validate()
            .unwrap();
        let receive = final_panel_receiver(
            "received.bin",
            &ReceiveSummary {
                blocks: 3,
                raw_bytes: 384,
                data: vec![0; 300],
                padding_trimmed: 84,
                retries: 0,
            },
        );
        receive.validate().unwrap();
        initial_panel_receiver("received.bin").validate().unwrap();
    }
}
