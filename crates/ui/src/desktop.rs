use super::*;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Retry {
    pub(super) attempts: u32,
    due: Option<Instant>,
}
pub(super) fn status_text(status: &Status, closing: bool, retrying: bool) -> &'static str {
    match status {
        _ if closing => "断开中",
        _ if retrying => "自动重连中",
        Status::Opening => "连接中",
        Status::Closed => "未连接",
        Status::Connected => "已连接",
        Status::Failed(_) => "连接异常",
    }
}

impl Retry {
    fn ready(&mut self, now: Instant) -> bool {
        let delay = Duration::from_millis(500 << self.attempts.min(3));
        let due = self.due.get_or_insert(now + delay);
        if now < *due {
            return false;
        }
        self.attempts = self.attempts.saturating_add(1);
        self.due = None;
        true
    }
}

impl Desktop {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入要发送的数据，按 Enter 发送"));
        let initial_filter = uart::PortFilter::default();
        let filter_include = cx.new(|cx| {
            InputState::new(window, cx).placeholder("包含正则，可留空，例如 WCH|CH34[03]")
        });
        let filter_exclude = cx.new(|cx| {
            InputState::new(window, cx).placeholder("排除正则，可留空，例如 蓝牙|BTHENUM")
        });
        filter_exclude.update(cx, |input, cx| {
            input.set_value(initial_filter.exclude.clone(), window, cx)
        });
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && this.page == Page::Terminal {
                this.send(cx);
                cx.notify()
            }
        })
        .detach();
        cx.subscribe(&filter_include, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.port_filter.include = this.filter_include.read(cx).value().to_string();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&filter_exclude, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.port_filter.exclude = this.filter_exclude.read(cx).value().to_string();
                cx.notify();
            }
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                if weak.update(cx, |s, cx| s.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (colors, message) = colors::Colors::load();
        let mut app = Self {
            colors,
            highlight_profiles: profiles::Profiles::new(window, cx),
            find: search::Find::new(window, cx),
            editor: rule_editor::RuleEditor::new(window, cx),
            page: Page::Terminal,
            inspector: inspector::Inspector::new(window, cx),
            plugins: plugins::PluginPage::new(window, cx),
            settings_tab: SettingsTab::Filter,
            config: Config::default(),
            profiles: HashMap::new(),
            discovery: Default::default(),
            hub: uart::SessionHub::new(),
            terminal_port: None,
            terminal_connected_once: false,
            retry: None,
            pending: 0,
            owner: None,
            status: Status::Closed,
            panel: SerialPanel::Expanded,
            closing: false,
            input,
            filter_include,
            filter_exclude,
            port_filter: initial_filter,
            events: VecDeque::new(),
            blocks: Default::default(),
            block_scroll: ListState::new(0, ListAlignment::Top, px(400.)),
            idle_ms: 50,
            cursor: 0,
            skipped: 0,
            rx: 0,
            tx: 0,
            paused: false,
            follow: true,
            binary: false,
            tx_hex: false,
            ending: 0,
            dtr: false,
            rts: false,
            hex_scroll: ListState::new(0, ListAlignment::Top, px(400.)),
            message,
            history: VecDeque::new(),
            text_rows: Default::default(),
            hex_rows: Default::default(),
        };
        app.scan_ports(true, cx);
        app.open_plugins(cx);
        app
    }
    pub(super) fn status_label(&self) -> &'static str {
        status_text(&self.status, self.closing, self.retry.is_some())
    }
    pub(super) fn terminal_session(&self) -> Option<&Session> {
        self.terminal_port
            .as_deref()
            .and_then(|port| self.hub.session(port))
    }
    fn release_terminal_port(&mut self) {
        if let Some(port) = self.terminal_port.take() {
            if let Some(session) = self.hub.session(&port) {
                session.cancel_pending();
            }
            self.hub.release(&port, &uart::PortConsumer::Terminal);
            self.pending = 0;
            self.owner = None;
        }
    }
    pub(super) fn save_local(&mut self) {
        self.profiles
            .insert(self.config.port.clone(), self.config.clone());
    }
    pub(super) fn filtered_ports(&self) -> Result<Vec<uart::PortInfo>, String> {
        let matcher = self.port_filter.compile()?;
        let mut result: Vec<_> = self
            .discovery
            .ports
            .iter()
            .filter(|port| matcher.matches(port))
            .cloned()
            .collect();
        let demo = uart::PortInfo::demo();
        if matcher.matches(&demo) {
            result.push(demo);
        }
        Ok(result)
    }
    pub(super) fn set_filter(
        &mut self,
        include: String,
        exclude: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.port_filter = uart::PortFilter {
            include: include.clone(),
            exclude: exclude.clone(),
        };
        self.filter_include
            .update(cx, |input, cx| input.set_value(include, window, cx));
        self.filter_exclude
            .update(cx, |input, cx| input.set_value(exclude, window, cx));
    }
    pub(super) fn rebuild_blocks(&mut self) {
        self.colors.reset();
        self.find.reset();
        self.blocks = Default::default();
        for event in &self.events {
            self.blocks.push(event, self.idle_ms);
        }
        self.block_scroll.reset(self.blocks.blocks().len());
    }
    pub(super) fn ingest_block(&mut self, event: &Event) {
        let old_len = self.blocks.blocks().len();
        match self.blocks.push(event, self.idle_ms) {
            PushResult::Joined => {
                let len = self.blocks.blocks().len();
                self.block_scroll.remeasure_items(len - 1..len);
            }
            PushResult::Appended => {
                self.block_scroll.splice(old_len..old_len, 1);
            }
            PushResult::Evicted => {
                self.block_scroll.splice(0..1, 0);
                self.block_scroll.splice(old_len - 1..old_len - 1, 1);
                self.text_rows.discard_before(self.blocks.blocks()[0].seq);
            }
            PushResult::Unchanged => {}
        }
    }
    pub(super) fn toggle_detail(&mut self, seq: u64, line: usize) {
        // Resolve by sequence again because live reception may have evicted earlier rows.
        let (index, rows, scroll) = if self.binary {
            (
                self.events.binary_search_by_key(&seq, |e| e.seq),
                &mut self.hex_rows,
                &self.hex_scroll,
            )
        } else {
            (
                self.blocks.blocks().binary_search_by_key(&seq, |b| b.seq),
                &mut self.text_rows,
                &self.block_scroll,
            )
        };
        let Ok(index) = index else { return };
        if !rows.0.insert((seq, line)) {
            rows.0.remove(&(seq, line));
        }
        scroll.remeasure_items(index..index + 1);
        if !self.binary
            && let Ok(i) = self.find.rows.binary_search(&(seq, line))
        {
            self.find.scroll.remeasure_items(i..i + 1);
        }
    }

    pub(super) fn clear_log(&mut self) {
        self.events.clear();
        self.colors.reset();
        self.find.reset();
        self.blocks = Default::default();
        self.block_scroll.reset(0);
        self.hex_scroll.reset(0);
        self.text_rows.0.clear();
        self.hex_rows.0.clear();
    }
    pub(super) fn tick(&mut self, cx: &mut Context<Self>) {
        self.scan_ports(false, cx);
        self.tick_feedback(cx);
        if self.terminal_port.is_none() {
            if self.closing {
                let previous = std::mem::replace(&mut self.status, Status::Closed);
                self.panel.on_status(&previous, &self.status, true);
                self.retry = None;
                self.dtr = false;
                self.rts = false;
                self.connection_feedback(&previous);
                self.closing = false;
                cx.notify();
            }
            if self.refresh_colors() {
                cx.notify();
            }
            self.update_plugins(cx);
            return;
        }
        let port = self.terminal_port.clone().unwrap();
        let Some(session) = self.hub.session(&port) else {
            self.terminal_port = None;
            self.status = Status::Closed;
            self.closing = false;
            self.retry = None;
            self.pending = 0;
            self.owner = None;
            self.dtr = false;
            self.rts = false;
            self.update_plugins(cx);
            return;
        };
        let pending = session.pending();
        let owner = session.owner();
        if (self.pending, &self.owner) != (pending, &owner) {
            self.pending = pending;
            self.owner = owner;
            cx.notify();
        }
        let b = session.read(if self.paused { u64::MAX } else { self.cursor });
        let control = if b.status == Status::Connected && !self.closing {
            Some(session.control())
        } else {
            None
        };
        if session.connected_once() {
            self.terminal_connected_once = true;
        }
        let changed =
            self.status != b.status || self.rx != b.rx || self.tx != b.tx || !b.events.is_empty();
        self.panel.on_status(&self.status, &b.status, self.closing);
        let previous = std::mem::replace(&mut self.status, b.status);
        self.rx = b.rx;
        self.tx = b.tx;
        if let Some(lines) = control {
            self.dtr = lines.dtr;
            self.rts = lines.rts;
        } else {
            self.dtr = false;
            self.rts = false;
        }
        self.update_plugins(cx);
        if !self.paused {
            self.cursor = b.next;
            self.skipped += b.skipped;
            if !b.events.is_empty() {
                if b.skipped == 0 {
                    for event in &b.events {
                        self.ingest_block(event);
                    }
                }
                let old = self.events.len();
                self.events.extend(b.events);
                let removed = self.events.len().saturating_sub(uart::LIMIT);
                self.events.drain(..removed);
                self.skipped += removed as u64;
                let kept = old.saturating_sub(removed);
                if kept < old {
                    self.hex_scroll.splice(0..old - kept, 0);
                    self.hex_rows.discard_before(self.events[0].seq);
                }
                self.hex_scroll.splice(kept..kept, self.events.len() - kept);
                if b.skipped > 0 {
                    self.rebuild_blocks();
                    self.text_rows.0.clear();
                }
                if self.follow {
                    if self.binary {
                        self.hex_scroll.scroll_to_end();
                    } else {
                        self.text_scroll().scroll_to_end();
                    }
                }
            }
        }
        self.connection_feedback(&previous);
        if self.handle_connection(Instant::now()) {
            cx.notify();
        }
        if self.refresh_colors() || changed {
            cx.notify()
        }
    }
    fn handle_connection(&mut self, now: Instant) -> bool {
        if self.closing {
            return false;
        }
        let Some(port) = self.terminal_port.clone() else {
            return false;
        };
        let Some(session) = self.hub.session(&port) else {
            return false;
        };
        if self.status == Status::Connected && self.retry.take().is_some() {
            return true;
        }
        let connected_once = session.connected_once();
        if !matches!(self.status, Status::Failed(_))
            || session.access().is_demo()
            || (self.retry.is_none() && !connected_once)
        {
            return false;
        }
        let retry = self.retry.get_or_insert_with(Retry::default);
        if !retry.ready(now) {
            return false;
        }
        match self.hub.reconnect(&port) {
            Ok(_) => self.status = Status::Opening,
            Err(e) => self.status = Status::Failed(e.to_string()),
        }
        true
    }
    pub(super) fn active(&self) -> bool {
        self.retry.is_some() || matches!(self.status, Status::Connected | Status::Opening)
    }
    pub(super) fn toggle(&mut self) {
        self.message.clear();
        let retrying = self.retry.take().is_some();
        if retrying {
            self.finish_outage("已取消重连");
        }
        if retrying && matches!(self.status, Status::Failed(_)) {
            self.release_terminal_port();
            self.status = Status::Closed;
            self.retry = None;
            self.closing = false;
            self.dtr = false;
            self.rts = false;
            self.bind_plugins();
            return;
        }
        if self.active() {
            self.retry = None;
            self.closing = true;
            self.dtr = false;
            self.rts = false;
            self.release_terminal_port();
            self.bind_plugins();
            return;
        }
        // A failed session without pending retry (for example a failed first
        // open or a shared port left failed by a plugin) is detached before an
        // explicit connect attempt so a private port starts a fresh session.
        if self.terminal_port.is_some() {
            self.release_terminal_port();
            self.status = Status::Closed;
            self.retry = None;
            self.terminal_connected_once = false;
            self.dtr = false;
            self.rts = false;
        }
        let mut config = self.config.clone();
        match self
            .hub
            .acquire(config.clone(), uart::PortConsumer::Terminal)
        {
            Ok(_) => {
                if let Some(active_config) = self.hub.config(&config.port) {
                    config = active_config.clone();
                }
                let failed = self
                    .hub
                    .session(&config.port)
                    .is_some_and(|session| matches!(session.read(0).status, Status::Failed(_)));
                if failed && let Err(error) = self.hub.reconnect(&config.port) {
                    self.hub
                        .release(&config.port, &uart::PortConsumer::Terminal);
                    self.message = error;
                    self.bind_plugins();
                    return;
                }
                self.config = config.clone();
                self.terminal_port = Some(config.port.clone());
                self.terminal_connected_once = false;
                self.pending = 0;
                self.owner = None;
                self.status = Status::Opening;
                self.inspector.capture += 1;
                self.inspector.port = config.port;
                self.cursor = 0;
                self.clear_log();
                self.rx = 0;
                self.tx = 0;
                self.skipped = 0;
                self.paused = false;
                self.follow = true;
                self.dtr = false;
                self.rts = false;
                self.bind_plugins();
            }
            Err(e) => self.message = e,
        }
    }
    pub(super) fn set_control(&mut self, line: uart::ControlLine, high: bool) {
        let result = if self.status == Status::Connected && !self.closing {
            self.terminal_session()
                .map(|session| session.set_control(line, high))
                .unwrap_or_else(|| Err("请先连接串口".to_string()))
        } else {
            Err("请先连接串口".to_string())
        };
        match result {
            Ok(lines) => {
                self.dtr = lines.dtr;
                self.rts = lines.rts;
                self.message.clear();
            }
            Err(e) => self.message = e,
        }
    }
    pub(super) fn cancel_pending(&mut self) {
        if let Some(session) = self.terminal_session() {
            let count = session.cancel_pending();
            self.pending = session.pending();
            self.message = format!("已取消 {count} 条人工待发数据");
        }
    }
    pub(super) fn send(&mut self, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        let result = uart::encode(&value, self.tx_hex, END[self.ending].1).and_then(|data| {
            self.terminal_session()
                .ok_or("请先连接串口")?
                .write(data.clone())?;
            if let Some(session) = self.terminal_session() {
                self.pending = session.pending();
            }
            if self.history.front() != Some(&data) {
                self.history.push_front(data);
                self.history.truncate(100)
            }
            Ok(())
        });
        self.message = result.err().unwrap_or_default()
    }
    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        if self.events.is_empty() {
            self.message = "当前没有可导出的数据".into();
            return;
        }
        let dialog = cx.prompt_for_new_path(
            &std::env::current_dir().unwrap_or_default(),
            Some("rustcom.csv"),
        );
        let events = self.events.clone();
        cx.spawn(async move |weak, cx| {
            let msg = match dialog.await {
                Ok(Ok(Some(path))) => {
                    let label = path.display().to_string();
                    match cx
                        .background_executor()
                        .spawn(async move { export(path, events) })
                        .await
                    {
                        Ok(()) => format!("已保存 {label}"),
                        Err(e) => e.to_string(),
                    }
                }
                Ok(Ok(None)) => return,
                _ => "打开保存窗口失败".into(),
            };
            let _ = weak.update(cx, |s, cx| {
                s.message = msg;
                cx.notify()
            });
        })
        .detach()
    }
}

#[cfg(test)]
mod retry_tests {
    use super::Retry;
    use std::time::{Duration, Instant};

    #[test]
    fn repeated_failure_backs_off_and_caps_delay() {
        let mut now = Instant::now();
        let mut retry = Retry::default();
        for millis in [500, 1000, 2000, 4000, 4000] {
            assert!(!retry.ready(now));
            now += Duration::from_millis(millis);
            assert!(!retry.ready(now - Duration::from_millis(1)));
            assert!(retry.ready(now));
        }
    }
}
