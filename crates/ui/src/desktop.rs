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

const TX_PLACEHOLDER_TEXT: &str = "输入发送内容，Enter 发送，Shift+Enter 换行";
const TX_PLACEHOLDER_HEX: &str = "输入 HEX 字节，例如 01 03 00 00，Enter 发送";

impl Desktop {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (preferences, warning) = preferences::Store::load();
        let initial = preferences.saved.clone();
        let placeholder = if initial.tx_hex {
            TX_PLACEHOLDER_HEX
        } else {
            TX_PLACEHOLDER_TEXT
        };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(placeholder)
                .submit_on_enter(true)
        });
        let mut updates = updates::Center::default();
        updates.automatic = initial.auto_updates;
        let initial_filter = initial.port_filter;
        cx.on_release(|this, _| this.flush_preferences()).detach();
        cx.on_app_quit(|this, _| {
            this.remote_service.stop();
            this.stop_recording();
            this.flush_preferences();
            async {}
        })
        .detach();
        let filter_include = cx.new(|cx| {
            InputState::new(window, cx).placeholder("包含正则（可留空）")
        });
        let filter_exclude = cx.new(|cx| {
            InputState::new(window, cx).placeholder("排除正则（可留空）")
        });
        let custom_baud_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入波特率（50 ~ 4000000）")
        });
        let settings_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索设置项")
        });
        let mut remote_config = initial.remote;
        remote_config.sanitize();
        if remote_config.enabled {
            remote_config.ensure_token();
        }
        let remote_port_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("监听端口（1024 ~ 65535）")
        });
        remote_port_input.update(cx, |inp, cx| {
            inp.set_value(remote_config.port.to_string(), window, cx)
        });
        let remote_web_password_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("留空表示免密访问")
        });
        remote_web_password_input.update(cx, |inp, cx| {
            inp.set_value(remote_config.web_password.clone(), window, cx)
        });
        let mut remote_service = remote::RemoteService::new(remote_config.clone());
        if remote_config.enabled {
            remote_service.apply_config(&remote_config);
        }
        filter_include.update(cx, |input, cx| {
            input.set_value(initial_filter.include.clone(), window, cx)
        });
        filter_exclude.update(cx, |input, cx| {
            input.set_value(initial_filter.exclude.clone(), window, cx)
        });
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter {
                    shift: false, ..
                } if this.page == Page::Terminal => {
                    this.send_from_ui(window, cx);
                    cx.notify();
                }
                InputEvent::Change if this.page == Page::Terminal => {
                    if this.tx_hex {
                        this.normalize_hex_input(window, cx);
                    }
                    cx.notify();
                }
                _ => {}
            },
        )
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
        cx.subscribe_in(
            &custom_baud_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    let select = this.custom_baud_modal;
                    let raw = this.custom_baud_input.read(cx).value().to_string();
                    match this.add_custom_baud(&raw, select) {
                        Ok(_) => {
                            this.custom_baud_error = None;
                            this.custom_baud_modal = false;
                            this.custom_baud_input
                                .update(cx, |inp, cx| inp.set_value("", window, cx));
                        }
                        Err(err) => this.custom_baud_error = Some(err),
                    }
                    cx.notify();
                }
                InputEvent::Change => {
                    this.custom_baud_error = None;
                }
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &remote_port_input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => {
                    let raw = this.remote_port_input.read(cx).value().to_string();
                    this.apply_remote_port(&raw);
                    cx.notify();
                }
                InputEvent::Change => {
                    this.remote_port_error = None;
                }
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &remote_web_password_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let raw = this.remote_web_password_input.read(cx).value().to_string();
                    this.apply_remote_web_password(&raw);
                    cx.notify();
                }
            },
        )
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
        let (colors, mut message) = colors::Colors::load();
        if let Some(warning) = warning {
            if !message.is_empty() {
                message.push(' ');
            }
            message.push_str(&warning);
        }
        let mut app = Self {
            colors,
            highlight_profiles: profiles::Profiles::new(window, cx),
            find: search::Find::new(window, cx),
            editor: rule_editor::RuleEditor::new(window, cx),
            page: Page::Terminal,
            inspector: inspector::Inspector::new(window, cx),
            nav_hidden: false,
            always_on_top: false,
            plugins: plugins::PluginPage::new(window, cx),
            device: Default::default(),
            updates,
            settings_tab: SettingsTab::Filter,
            preferences,
            record_default: initial.record_default,
            appearance: initial.appearance,
            config: initial.config,
            profiles: initial.profiles,
            discovery: Default::default(),
            hub: uart::SessionHub::new(),
            terminal_port: None,
            terminal_connected_once: false,
            retry: None,
            pending: 0,
            owner: None,
            stats: Default::default(),
            status: Status::Closed,
            panel: SerialPanel::Expanded,
            closing: false,
            input,
            filter_include,
            filter_exclude,
            port_filter: initial_filter,
            events: VecDeque::new(),
            blocks: Default::default(),
            minimap: Default::default(),
            block_scroll: ListState::new(0, ListAlignment::Top, px(400.)),
            idle_ms: initial.idle_ms,
            time_mode: initial.time_mode,
            keep_log_on_connect: initial.keep_log_on_connect,
            seq_offset: 0,
            cursor: 0,
            skipped: 0,
            rx: 0,
            tx: 0,
            paused: false,
            follow: true,
            binary: initial.binary,
            tx_hex: initial.tx_hex,
            ending: initial.ending,
            tx_height: px(initial.tx_height),
            tx_resize_origin: None,
            rx_font_size: initial.rx_font_size,
            mono_font: {
                let all_fonts = cx.text_system().all_font_names();
                let preferred = initial.mono_font.trim();
                if !preferred.is_empty()
                    && all_fonts
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(preferred))
                {
                    all_fonts
                        .iter()
                        .find(|n| n.eq_ignore_ascii_case(preferred))
                        .cloned()
                        .unwrap_or_else(|| DEFAULT_MONO_FONT.to_string())
                } else {
                    MONO_FONT_CANDIDATES
                        .iter()
                        .find_map(|cand| {
                            all_fonts
                                .iter()
                                .find(|n| n.eq_ignore_ascii_case(cand))
                                .cloned()
                        })
                        .unwrap_or_else(|| DEFAULT_MONO_FONT.to_string())
                }
            },
            available_mono_fonts: {
                let all_fonts = cx.text_system().all_font_names();
                let mut found: Vec<String> = Vec::new();
                for cand in MONO_FONT_CANDIDATES {
                    if let Some(name) = all_fonts.iter().find(|n| n.eq_ignore_ascii_case(cand))
                        && !found.iter().any(|existing| existing.eq_ignore_ascii_case(name))
                    {
                        found.push(name.clone());
                    }
                }
                if found.is_empty() {
                    found.push(DEFAULT_MONO_FONT.to_string());
                }
                found
            },
            zoom_bubble: None,
            zoom_bubble_seq: 0,
            plugin_nav_order: initial.plugin_nav_order,
            icon_only_menu: initial.icon_only_menu,
            custom_bauds: initial.custom_bauds,
            custom_baud_input,
            custom_baud_modal: false,
            custom_baud_error: None,
            plugin_settings: initial.plugin_settings,
            settings_search,
            remote_config,
            remote_service,
            remote_port_input,
            remote_port_error: None,
            remote_web_password_input,
            remote_last_sync: Instant::now() - Duration::from_secs(1),
            dtr: false,
            rts: false,
            hex_scroll: ListState::new(0, ListAlignment::Top, px(400.)),
            message,
            recording: Default::default(),
            logfs: Default::default(),
            archive: Default::default(),
            export_menu: false,
            text_rows: Default::default(),
            hex_rows: Default::default(),
        };
        cx.on_release(|s, _| {
            s.remote_service.stop();
            s.stop_recording();
            s.logfs.stop_all();
        })
        .detach();
        app.scan_ports(true, cx);
        app.open_plugins(cx);
        app.sync_plugin_settings();
        app
    }
    pub(super) fn status_label(&self) -> &'static str {
        status_text(&self.status, self.closing, self.retry.is_some())
    }
    pub(super) fn all_bauds(&self) -> Vec<u32> {
        let mut list: Vec<u32> = BAUD.to_vec();
        list.extend_from_slice(&self.custom_bauds);
        if (50..=4_000_000).contains(&self.config.baud) && !list.contains(&self.config.baud) {
            list.push(self.config.baud);
        }
        list.sort_unstable();
        list.dedup();
        list
    }
    pub(super) fn add_custom_baud(
        &mut self,
        raw: &str,
        select_for_serial: bool,
    ) -> Result<u32, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("请输入波特率数值".into());
        }
        let val: u32 = trimmed
            .parse()
            .map_err(|_| "请输入有效的正整数波特率".to_string())?;
        if !(50..=4_000_000).contains(&val) {
            return Err("波特率须在 50 ~ 4000000 之间".into());
        }
        if !BAUD.contains(&val) && !self.custom_bauds.contains(&val) {
            if self.custom_bauds.len() >= 32 {
                return Err("自定义波特率最多保存 32 个".into());
            }
            self.custom_bauds.push(val);
            self.custom_bauds.sort_unstable();
            self.custom_bauds.dedup();
            self.flush_preferences();
        }
        if select_for_serial {
            if !self.active() {
                self.config.baud = val;
                self.save_local();
                self.message.clear();
            } else {
                self.message = format!("已添加 {val} baud，断开连接后可选用");
            }
        }
        Ok(val)
    }
    pub(super) fn remove_custom_baud(&mut self, baud: u32) {
        self.custom_bauds.retain(|&b| b != baud);
        self.flush_preferences();
    }
    pub(super) fn plugin_setting_value(
        &self,
        plugin_id: &str,
        spec: &rustcom_plugin_host::SettingSpec,
    ) -> String {
        self.plugin_settings
            .get(plugin_id)
            .and_then(|m| m.get(&spec.id))
            .cloned()
            .unwrap_or_else(|| spec.default.clone())
    }
    pub(super) fn resolved_plugin_settings(
        &self,
        plugin: &rustcom_plugin_host::Plugin,
    ) -> std::collections::BTreeMap<String, String> {
        let mut out = std::collections::BTreeMap::new();
        for spec in &plugin.settings {
            out.insert(spec.id.clone(), self.plugin_setting_value(&plugin.id, spec));
        }
        out
    }
    pub(super) fn sync_plugin_settings(&mut self) {
        if let Some(host) = self.plugins.host.as_mut() {
            host.set_plugin_settings(self.plugin_settings.clone());
        }
        self.refresh_embedded_states(&[]);
    }
    pub(super) fn set_plugin_setting(&mut self, plugin_id: &str, setting_id: &str, value: String) {
        self.plugin_settings
            .entry(plugin_id.to_owned())
            .or_default()
            .insert(setting_id.to_owned(), value);
        self.sync_plugin_settings();
        self.flush_preferences();
    }
    pub(super) fn reset_plugin_settings(&mut self, plugin_id: &str) {
        self.plugin_settings.remove(plugin_id);
        self.sync_plugin_settings();
        self.flush_preferences();
    }
    pub(super) fn terminal_session(&self) -> Option<&Session> {
        self.terminal_port
            .as_deref()
            .and_then(|port| self.hub.session(port))
    }
    fn release_terminal_port(&mut self) {
        self.end_record_session();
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
        self.minimap.rebuild(self.blocks.blocks());
        self.block_scroll.reset(self.blocks.blocks().len());
        self.hex_scroll.reset(self.blocks.blocks().len());
        self.clear_decodes();
    }
    pub(super) fn ingest_block(&mut self, event: &Event) {
        let old_len = self.blocks.blocks().len();
        let change = self.blocks.push(event, self.idle_ms);
        self.minimap.update(change, self.blocks.blocks());
        match change {
            PushResult::Joined => {
                let len = self.blocks.blocks().len();
                self.block_scroll.remeasure_items(len - 1..len);
                self.hex_scroll.remeasure_items(len - 1..len);
            }
            PushResult::Appended => {
                self.block_scroll.splice(old_len..old_len, 1);
                self.hex_scroll.splice(old_len..old_len, 1);
            }
            PushResult::Evicted => {
                self.block_scroll.splice(0..1, 0);
                self.block_scroll.splice(old_len - 1..old_len - 1, 1);
                self.hex_scroll.splice(0..1, 0);
                self.hex_scroll.splice(old_len - 1..old_len - 1, 1);
                let first = self.blocks.blocks()[0].seq;
                self.text_rows.discard_before(first);
                self.hex_rows.discard_before(first);
            }
            PushResult::Unchanged => {}
        }
    }
    /// Find the display block that starts at or contains the raw event `seq`.
    pub(super) fn find_block_index(&self, seq: u64) -> Option<usize> {
        let blocks = self.blocks.blocks();
        match blocks.binary_search_by_key(&seq, |b| b.seq) {
            Ok(index) => Some(index),
            Err(insert) => insert
                .checked_sub(1)
                .and_then(|index| blocks.get(index))
                .filter(|block| block.contains_seq(seq))
                .map(|_| insert - 1),
        }
    }
    pub(super) fn toggle_detail(&mut self, seq: u64, line: usize) -> bool {
        // Resolve by sequence again because live reception may have evicted earlier rows.
        let Some(index) = self.find_block_index(seq) else {
            return false;
        };
        let key_seq = self.blocks.blocks()[index].seq;
        let (rows, scroll) = if self.binary {
            (&mut self.hex_rows, &self.hex_scroll)
        } else {
            (&mut self.text_rows, &self.block_scroll)
        };
        let opened = if !rows.0.insert((key_seq, line)) {
            rows.0.remove(&(key_seq, line));
            false
        } else {
            true
        };
        scroll.remeasure_items(index..index + 1);
        if !self.binary
            && let Ok(i) = self.find.rows.binary_search(&(key_seq, line))
        {
            self.find.scroll.remeasure_items(i..i + 1);
        }
        opened
    }

    pub(super) fn clear_log(&mut self) {
        self.seq_offset = 0;
        self.events.clear();
        self.colors.reset();
        self.find.reset();
        self.blocks = Default::default();
        self.minimap = Default::default();
        self.block_scroll.reset(0);
        self.hex_scroll.reset(0);
        self.text_rows.0.clear();
        self.hex_rows.0.clear();
        self.clear_decodes();
    }
    pub(super) fn sync_device_state(&mut self, cx: &mut Context<Self>) {
        let busy = self.plugins.busy;
        let epoch = self.plugins.load_epoch;
        let mut changed = self.device.sync_catalog(&self.plugins.entries, busy, epoch);
        let port = self.terminal_port.clone();
        let connection = if self.closing {
            None
        } else {
            port.as_deref().and_then(|port| {
                let access = self.hub.session(port)?.access();
                access
                    .connected()
                    .then(|| (port.to_owned(), access.generation()))
            })
        };
        changed |= self.device.sync_connection(
            connection
                .as_ref()
                .map(|(port, generation)| (port.as_str(), *generation)),
        );
        if connection.is_some() && !busy {
            let usb = if port.as_deref() == Some(uart::DEMO) {
                None
            } else {
                port.as_deref()
                    .and_then(|port| {
                        self.discovery
                            .ports
                            .iter()
                            .find(|info| uart::same_port(&info.name, port))
                    })
                    .and_then(|info| match info.kind {
                        uart::PortKind::Usb { vid, pid } => Some((vid, pid)),
                        _ => None,
                    })
            };
            changed |= self.device.observe_usb(usb);
        }
        let detected = self.device.take_newly_detected();
        changed |= self.activate_detected_extensions(&detected);
        if changed {
            cx.notify();
        }
    }
    pub(super) fn tick(&mut self, cx: &mut Context<Self>) {
        if self.preferences.due()
            && let Err(error) = self.save_preferences()
        {
            self.message = format!("无法保存偏好设置：{error}");
            cx.notify();
        }
        self.scan_ports(false, cx);
        if self.recording.running() {
            self.drain_recording();
            if !self.recording.running() {
                cx.notify();
            }
        }
        self.tick_feedback(cx);
        self.sync_device_state(cx);
        self.tick_remote(cx);
        if self.terminal_port.is_none() {
            if self.stats != uart::SessionStats::default() {
                self.stats = Default::default();
                cx.notify();
            }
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
            self.end_record_session();
            self.terminal_port = None;
            self.status = Status::Closed;
            self.closing = false;
            self.retry = None;
            self.pending = 0;
            self.owner = None;
            self.dtr = false;
            self.rts = false;
            self.stats = Default::default();
            self.update_plugins(cx);
            cx.notify();
            return;
        };
        let stats = session.stats();
        if self.stats != stats {
            self.stats = stats;
            cx.notify();
        }
        let pending = session.pending();
        let owner = session.owner();
        if (self.pending, &self.owner) != (pending, &owner) {
            self.pending = pending;
            self.owner = owner;
            cx.notify();
        }
        let mut b = session.read(if self.paused { u64::MAX } else { self.cursor });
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
        self.sync_device_state(cx);
        let mut device_changed = false;
        if !self.paused {
            self.cursor = b.next;
            self.skipped += b.skipped;
            if !b.events.is_empty() {
                if self.seq_offset > 0 {
                    for ev in &mut b.events {
                        ev.seq = ev.seq.saturating_add(self.seq_offset);
                    }
                }
                if b.skipped > 0 {
                    self.device.window_gap();
                }
                let mut detected = Vec::new();
                for event in &b.events {
                    if event.dir == Direction::Rx && self.device.observe_rx(&event.bytes, true) {
                        device_changed = true;
                        detected.extend(self.device.take_newly_detected());
                    }
                }
                if self.activate_detected_extensions(&detected) {
                    device_changed = true;
                }
                if let Some(removed) = self.archive.buffer_live(&b.events) {
                    self.skipped += removed as u64;
                } else {
                    if b.skipped == 0 {
                        for event in &b.events {
                            self.ingest_block(event);
                        }
                    }
                    self.events.extend(b.events);
                    let removed = self.events.len().saturating_sub(uart::LIMIT);
                    self.events.drain(..removed);
                    self.skipped += removed as u64;
                    if b.skipped > 0 {
                        self.rebuild_blocks();
                        self.text_rows.0.clear();
                        self.hex_rows.0.clear();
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
        }
        self.connection_feedback(&previous);
        if self.handle_connection(Instant::now()) {
            cx.notify();
        }
        if self.refresh_colors() || changed || device_changed {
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
        if self.archive.replaying() {
            return;
        }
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
        let record_from = self
            .hub
            .session(&config.port)
            .map_or(0, |s| s.read(u64::MAX).next);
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
                self.begin_record_session(record_from);
                self.terminal_connected_once = false;
                self.pending = 0;
                self.owner = None;
                self.status = Status::Opening;
                self.inspector.capture += 1;
                self.inspector.port = config.port;
                self.cursor = 0;
                if self.keep_log_on_connect {
                    self.seq_offset = self
                        .events
                        .back()
                        .map_or(self.seq_offset, |e| e.seq.saturating_add(1));
                } else {
                    self.clear_log();
                    self.rx = 0;
                    self.tx = 0;
                    self.skipped = 0;
                }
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
    #[cfg(test)]
    pub(super) fn send(&mut self, cx: &mut Context<Self>) {
        self.send_with(None, cx);
    }

    pub(super) fn send_from_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_with(Some(window), cx);
    }

    pub(super) fn set_tx_hex(&mut self, hex: bool, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.tx_hex != hex;
        self.tx_hex = hex;
        if hex {
            self.ending = 0;
        }
        if !changed {
            return;
        }
        let placeholder = if hex {
            TX_PLACEHOLDER_HEX
        } else {
            TX_PLACEHOLDER_TEXT
        };
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            if hex {
                let value = input.value();
                let selection = input.selected_range();
                if let Some((formatted, range)) =
                    crate::terminal::normalized_hex_edit(&value, selection)
                {
                    input.set_value(formatted, window, cx);
                    input.set_selected_range(range, cx);
                }
            }
        });
    }

    fn normalize_hex_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (value, selection) = {
            let input = self.input.read(cx);
            (input.value(), input.selected_range())
        };
        if let Some((formatted, range)) =
            crate::terminal::normalized_hex_edit(&value, selection)
        {
            self.input.update(cx, |input, cx| {
                input.set_value(formatted, window, cx);
                input.set_selected_range(range, cx);
            });
        }
    }

    fn send_with(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.archive.replaying() {
            return;
        }
        let value = self.input.read(cx).value();
        let result = uart::encode(&value, self.tx_hex, END[self.ending].1)
            .and_then(|data| self.transmit_bytes(data));
        match result {
            Ok(()) => {
                self.message.clear();
                if let Some(window) = window {
                    self.input
                        .update(cx, |input, cx| input.set_value("", window, cx));
                }
            }
            Err(error) => self.message = error,
        }
    }

    /// Transport seam for TX. Only the active serial session is wired today;
    /// TCP/UDP transports can dispatch the same encoded bytes here later.
    fn transmit_bytes(&mut self, data: Vec<u8>) -> Result<(), String> {
        self.terminal_session()
            .ok_or("请先连接串口")?
            .write(data)?;
        if let Some(session) = self.terminal_session() {
            self.pending = session.pending();
        }
        Ok(())
    }

    pub(super) fn set_remote_enabled(&mut self, enabled: bool) {
        self.remote_config.enabled = enabled;
        if enabled {
            self.remote_config.ensure_token();
        }
        self.remote_service.apply_config(&self.remote_config);
        self.remote_last_sync = Instant::now() - Duration::from_secs(1);
        self.flush_preferences();
    }

    pub(super) fn set_remote_allow_lan(&mut self, allow_lan: bool) {
        self.remote_config.allow_lan = allow_lan;
        self.remote_service.apply_config(&self.remote_config);
        self.flush_preferences();
    }

    pub(super) fn set_remote_allow_write(&mut self, allow_write: bool) {
        self.remote_config.allow_write = allow_write;
        self.remote_service.apply_config(&self.remote_config);
        self.flush_preferences();
    }

    pub(super) fn apply_remote_port(&mut self, raw: &str) {
        let trimmed = raw.trim();
        let Ok(port) = trimmed.parse::<u16>() else {
            self.remote_port_error = Some("请输入 1024 ~ 65535 之间的有效端口号".into());
            return;
        };
        if port < 1024 {
            self.remote_port_error = Some("端口号不得小于 1024".into());
            return;
        }
        self.remote_port_error = None;
        self.remote_config.port = port;
        self.remote_service.apply_config(&self.remote_config);
        self.flush_preferences();
    }

    pub(super) fn regenerate_remote_token(&mut self) {
        self.remote_config.token = remote::generate_token();
        self.remote_service.apply_config(&self.remote_config);
        self.flush_preferences();
    }

    pub(super) fn apply_remote_web_password(&mut self, raw: &str) {
        let mut clean: String = raw.chars().filter(|c| !c.is_control()).collect();
        if clean.len() > 64 {
            clean.truncate(64);
        }
        self.remote_config.web_password = clean;
        self.remote_service.apply_config(&self.remote_config);
        self.message = if self.remote_config.web_password.is_empty() {
            "Web 监控已设为免密访问".into()
        } else {
            "已保存 Web 访问密码".into()
        };
        self.flush_preferences();
    }

    fn tick_remote(&mut self, cx: &mut Context<Self>) {
        let mut notify = false;
        while let Some(cmd) = self.remote_service.try_recv_command() {
            match cmd {
                remote::RemoteCommand::SendSerial {
                    payload,
                    hex,
                    ending,
                    reply,
                } => {
                    if !self.remote_config.allow_write {
                        let _ = reply.send(Err("当前为只读模式，禁止发送串口数据".into()));
                        continue;
                    }
                    if self.archive.replaying() {
                        let _ = reply.send(Err("当前处于历史回放模式，无法发送数据".into()));
                        continue;
                    }
                    let ending_str = END.get(ending).map(|e| e.1).unwrap_or("");
                    let outcome = uart::encode(&payload, hex, ending_str).and_then(|data| {
                        let len = data.len();
                        self.transmit_bytes(data).map(|()| len)
                    });
                    if outcome.is_ok() {
                        notify = true;
                    }
                    let _ = reply.send(outcome);
                }
                remote::RemoteCommand::InvokePlugin {
                    plugin_id,
                    command,
                    input,
                    reply,
                } => {
                    if let Some(host) = self.plugins.host.as_mut() {
                        host.invoke_mcp_async(&plugin_id, &command, &input, reply);
                    } else {
                        let _ = reply.send(Err("插件宿主未就绪".into()));
                    }
                }
            }
        }
        if notify {
            cx.notify();
        }
        if !self.remote_service.is_running() {
            return;
        }
        if self.remote_last_sync.elapsed() < Duration::from_millis(200) {
            return;
        }
        self.remote_last_sync = Instant::now();
        let frame = format!(
            "{}{}{}",
            match self.config.bits {
                DataBits::Five => '5',
                DataBits::Six => '6',
                DataBits::Seven => '7',
                DataBits::Eight => '8',
            },
            match self.config.parity {
                Parity::None => 'N',
                Parity::Odd => 'O',
                Parity::Even => 'E',
            },
            match self.config.stop {
                StopBits::One => '1',
                StopBits::Two => '2',
            },
        );
        let ports: Vec<remote::PortSummary> = self
            .filtered_ports()
            .unwrap_or_default()
            .into_iter()
            .map(|p| remote::PortSummary {
                name: p.name.clone(),
                detail: p.detail(),
                type_label: p.type_label().to_string(),
                manufacturer: p.manufacturer,
            })
            .collect();
        let blocks = self.blocks.blocks();
        let start = blocks.len().saturating_sub(600);
        let logs: Vec<remote::LogRecord> = blocks
            .range(start..)
            .map(|b| {
                let mut lines = Vec::new();
                for (i, raw_line) in b
                    .text
                    .split('\n')
                    .take(uart::MAX_VISIBLE_LINES)
                    .enumerate()
                {
                    if let Some(painted) = self.colors.line(b, i) {
                        let line_text = painted.text.clone();
                        let mut spans = Vec::new();
                        for sp in painted.display_spans(None).iter() {
                            let st = sp.style;
                            let fg = st.fg.or(st.bg).map(|_| {
                                let c = appearance::foreground(st.fg, st.bg);
                                (((c.r * 255.0).round() as u32) << 16)
                                    | (((c.g * 255.0).round() as u32) << 8)
                                    | ((c.b * 255.0).round() as u32)
                            });
                            if fg.is_none() && st.bg.is_none() && !st.bold {
                                continue;
                            }
                            let s_byte = sp.range.start.min(line_text.len());
                            let e_byte = sp.range.end.min(line_text.len());
                            if s_byte < e_byte
                                && line_text.is_char_boundary(s_byte)
                                && line_text.is_char_boundary(e_byte)
                            {
                                let s = line_text[..s_byte].encode_utf16().count();
                                let e = s + line_text[s_byte..e_byte].encode_utf16().count();
                                spans.push(remote::LogSpan {
                                    s,
                                    e,
                                    fg,
                                    bg: st.bg,
                                    b: st.bold,
                                });
                            }
                        }
                        lines.push(remote::LogLine {
                            text: line_text,
                            spans,
                        });
                    } else {
                        lines.push(remote::LogLine {
                            text: remote::strip_ansi(raw_line),
                            spans: Vec::new(),
                        });
                    }
                }
                if b.line_count() > uart::MAX_VISIBLE_LINES {
                    lines.push(remote::LogLine {
                        text: format!(
                            "… 其余 {} 行已折叠，展开查看完整 HEX",
                            b.line_count() - uart::MAX_VISIBLE_LINES
                        ),
                        spans: Vec::new(),
                    });
                }
                let joined = lines
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                remote::LogRecord {
                    seq: b.seq,
                    rev: b.last_seq(),
                    dir: match b.dir {
                        Direction::Rx => "rx",
                        Direction::Tx => "tx",
                    },
                    time: self.log_time_text(b.elapsed, b.timestamp),
                    elapsed_ms: b.elapsed.as_millis() as u64,
                    bytes: b.bytes.len(),
                    text: joined,
                    lines,
                    hex: hex(&b.bytes),
                }
            })
            .collect();
        let theme = match self.appearance {
            appearance::Mode::Dark => "dark",
            appearance::Mode::Light => "light",
        };
        let plugin_tools = remote::build_plugin_mcp_tools(&self.plugins.entries);
        self.remote_service.update_snapshot(remote::RemoteSnapshot {
            status: self.status_label().to_string(),
            connected: self.status == Status::Connected && !self.closing,
            port: self.config.port.clone(),
            baud: self.config.baud,
            frame,
            rx: self.rx,
            tx: self.tx,
            theme,
            ports,
            logs,
            notices: self.inspector.notice_summaries(),
            bookmarks: self.inspector.bookmark_summaries(),
            history_dir: self.recording.dir.clone(),
            plugin_tools,
        });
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
