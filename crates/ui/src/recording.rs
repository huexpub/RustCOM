use super::*;

pub(super) struct Recording {
    pub(super) dir: Option<PathBuf>,
    choice: Option<bool>,
    writer: Option<capture::Writer>,
    cursor: u64,
}
impl Default for Recording {
    fn default() -> Self {
        Self {
            dir: preferences::root().map(|p| p.join("history")),
            choice: None,
            writer: None,
            cursor: 0,
        }
    }
}
impl Recording {
    pub(super) fn directory_label(&self) -> String {
        self.dir
            .as_ref()
            .map_or_else(|| "个人目录不可用".into(), |p| p.display().to_string())
    }
    pub(super) fn running(&self) -> bool {
        self.writer.is_some()
    }
}
impl Desktop {
    pub(super) fn record_enabled(&self) -> bool {
        self.recording.choice.unwrap_or(self.record_default)
    }
    pub(super) fn toggle_recording(&mut self) {
        if self.archive.replaying() {
            return;
        }
        let on = !self.record_enabled();
        self.recording.choice = Some(on);
        if !on {
            self.stop_recording();
        } else if let Some(session) = self.terminal_session() {
            self.begin_record_session(session.read(u64::MAX).next);
        }
    }
    pub(super) fn begin_record_session(&mut self, cursor: u64) {
        let enabled = self.record_enabled();
        self.recording.choice = Some(enabled);
        if !enabled {
            return;
        }
        self.recording.cursor = cursor;
        let result = self
            .recording
            .dir
            .as_ref()
            .ok_or_else(|| io::Error::other("个人目录不可用"))
            .and_then(|dir| capture::Writer::create(dir, &self.config.port));
        match result {
            Ok(writer) => self.recording.writer = Some(writer),
            Err(e) => self.record_error(e),
        }
    }
    fn record_error(&mut self, error: io::Error) {
        self.recording.choice = Some(false);
        self.recording.writer.take();
        self.notify_event("历史", format!("记录已停止 · {error}"), None);
    }
    // This cursor is independent of display pause, clear, replay and text grouping.
    pub(super) fn drain_recording(&mut self) {
        let Some(writer) = self.recording.writer.as_mut() else {
            return;
        };
        let Some(session) = self
            .terminal_port
            .as_deref()
            .and_then(|p| self.hub.session(p))
        else {
            return;
        };
        let batch = session.read(self.recording.cursor);
        self.recording.cursor = batch.next;
        if batch.skipped > 0 {
            self.record_error(io::Error::other(format!(
                "串口缓冲区溢出，遗漏 {} 条",
                batch.skipped
            )));
        } else if let Err(e) = writer.append(batch.events) {
            self.record_error(e);
        }
    }
    pub(super) fn stop_recording(&mut self) {
        self.drain_recording();
        if let Some(writer) = self.recording.writer.take()
            && let Err(e) = writer.finish()
        {
            self.record_error(e);
        }
    }
    pub(super) fn end_record_session(&mut self) {
        self.stop_recording();
        self.recording.choice = None;
    }
}
