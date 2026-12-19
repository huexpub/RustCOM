use super::*;
use rustcom_plugin_host::{
    Command, Field, FieldKind, Group, PackagePreview, PermissionChanges, Plugin,
};
use std::collections::BTreeMap;

fn field(id: &str, label: &str, kind: FieldKind, default: &str, placeholder: &str) -> Field {
    Field {
        id: id.into(),
        label: label.into(),
        kind,
        default: default.into(),
        placeholder: placeholder.into(),
    }
}

fn command(id: &str, title: &str, serial: bool) -> Command {
    Command {
        id: id.into(),
        title: title.into(),
        serial,
        demo_only: false,
        group: None,
        fields: vec![],
        confirm: None,
        timeout_secs: None,
    }
}

fn plugin(
    id: &str,
    name: &str,
    enabled: bool,
    groups: Vec<Group>,
    commands: Vec<Command>,
    capabilities: &[&str],
) -> Plugin {
    Plugin {
        serial_extensions: None,
        id: id.into(),
        name: name.into(),
        version: "1.0.0".into(),
        source: "test".into(),
        enabled,
        commands,
        capabilities: capabilities.iter().map(|c| (*c).into()).collect(),
        tab: name.into(),
        groups,
    }
}

#[core::prelude::v1::test]
fn panel_connection_transitions() {
    use SerialPanel::*;
    let mut panel = Expanded;
    let failed = Status::Failed("offline".into());
    panel.on_status(&Status::Closed, &Status::Opening, false);
    assert_eq!(panel, Expanded);
    panel.on_status(&Status::Opening, &failed, false);
    assert_eq!(panel, Expanded);
    panel.on_status(&Status::Opening, &Status::Connected, true);
    assert_eq!(panel, Expanded);
    panel.on_status(&Status::Opening, &Status::Connected, false);
    assert_eq!(panel, AutoCollapsed);
    panel.on_status(&Status::Connected, &failed, false);
    assert_eq!(panel, Expanded);
    panel.toggle();
    panel.on_status(&Status::Opening, &Status::Connected, false);
    panel.on_status(&Status::Connected, &Status::Closed, true);
    assert_eq!(panel, ManualCollapsed);
    panel.toggle();
    assert_eq!(panel, Expanded);
}

#[core::prelude::v1::test]
fn build_command_input_serializes_fields_and_rejects_empty_values() {
    let mut cmd = command("write_region", "写入指定区", true);
    cmd.fields = vec![
        field("offset", "起始地址", FieldKind::Hex, "0x10000", ""),
        field("file", "目标文件", FieldKind::File, "", "选择文件"),
        field("note", "备注", FieldKind::Text, "a b", ""),
    ];
    let mut values = BTreeMap::new();
    values.insert("offset".into(), "  0x20000  ".into());
    values.insert("file".into(), "  C:\\tmp\\my data.bin  ".into());
    values.insert("note".into(), "  keep  inner  spaces ".into());
    let input = crate::plugins::build_command_input(&cmd, &values, "unused").unwrap();
    let json: serde_json::Value = serde_json::from_str(&input).unwrap();
    assert_eq!(json["offset"], "0x20000");
    assert_eq!(json["file"], "C:\\tmp\\my data.bin");
    assert_eq!(json["note"], "keep  inner  spaces");
    assert_eq!(json.as_object().unwrap().len(), 3);
    assert!(
        json.as_object()
            .unwrap()
            .values()
            .all(serde_json::Value::is_string)
    );

    let mut missing = BTreeMap::new();
    missing.insert("offset".into(), "0x20000".into());
    missing.insert("note".into(), "x".into());
    let error = crate::plugins::build_command_input(&cmd, &missing, "").unwrap_err();
    assert!(error.contains("目标文件"), "{error}");

    let mut empty_file = missing.clone();
    empty_file.insert("file".into(), "   ".into());
    let error = crate::plugins::build_command_input(&cmd, &empty_file, "").unwrap_err();
    assert!(error.contains("目标文件"), "{error}");

    let mut complete = empty_file;
    complete.insert("file".into(), "  C:\\payload.bin  ".into());
    let json: serde_json::Value =
        serde_json::from_str(&crate::plugins::build_command_input(&cmd, &complete, "").unwrap())
            .unwrap();
    assert_eq!(json["file"], "C:\\payload.bin");

    let legacy = command("crc16", "计算 CRC-16", false);
    assert_eq!(
        crate::plugins::build_command_input(&legacy, &BTreeMap::new(), "01 03 00 00 00 0A")
            .unwrap(),
        "01 03 00 00 00 0A"
    );
    let serial = command("status", "读取状态", true);
    assert_eq!(
        crate::plugins::build_command_input(&serial, &BTreeMap::new(), "ignored").unwrap(),
        ""
    );
}

#[core::prelude::v1::test]
fn prepare_command_request_requires_confirm_and_validates() {
    let mut cmd = command("clear_device", "清空设备数据", true);
    cmd.confirm = Some("将清空设备数据".into());
    cmd.timeout_secs = Some(300);
    let device = plugin(
        "test.device",
        "设备工具",
        true,
        vec![],
        vec![cmd.clone()],
        &["command", "serial.exchange", "serial.flash"],
    );
    match crate::plugins::prepare_command_request(&device, &cmd, &BTreeMap::new(), "").unwrap() {
        crate::plugins::PreparedRequest::Confirm(pending) => {
            assert_eq!(pending.plugin, "test.device");
            assert_eq!(pending.command, "clear_device");
            assert_eq!(pending.input, "");
            assert_eq!(pending.confirm, "将清空设备数据");
            assert_eq!(pending.timeout_secs, Some(300));
            assert!(pending.serial);
        }
        crate::plugins::PreparedRequest::Run { .. } => panic!("expected confirmation request"),
    }
    let mut no_confirm = cmd.clone();
    no_confirm.confirm = None;
    no_confirm.timeout_secs = None;
    match crate::plugins::prepare_command_request(&device, &no_confirm, &BTreeMap::new(), "")
        .unwrap()
    {
        crate::plugins::PreparedRequest::Run {
            plugin,
            command,
            input,
        } => {
            assert_eq!(plugin, "test.device");
            assert_eq!(command, "clear_device");
            assert_eq!(input, "");
        }
        crate::plugins::PreparedRequest::Confirm(_) => panic!("expected direct run"),
    }
    let mut needs_file = cmd.clone();
    needs_file.fields = vec![field("file", "目标文件", FieldKind::File, "", "")];
    let error = crate::plugins::prepare_command_request(&device, &needs_file, &BTreeMap::new(), "")
        .unwrap_err();
    assert!(error.contains("目标文件"), "{error}");
    assert_eq!(
        crate::plugins::command_timeout_hint(&cmd).as_deref(),
        Some("最长 300 秒")
    );
    assert_eq!(crate::plugins::command_timeout_hint(&no_confirm), None);
}

#[core::prelude::v1::test]
fn group_commands_preserve_order_fallback_and_planned() {
    let groups = vec![
        Group {
            title: "常用操作".into(),
            hint: "提示一".into(),
            planned: vec!["读取版本".into(), "读取寄存器状态".into()],
        },
        Group {
            title: "写入设备".into(),
            hint: "提示二".into(),
            planned: vec!["多文件批量写入".into()],
        },
    ];
    let mut first = command("a", "A", true);
    first.group = Some("常用操作".into());
    let mut second = command("b", "B", true);
    second.group = Some("写入设备".into());
    let third = command("c", "C", true);
    let mut fourth = command("d", "D", true);
    fourth.group = Some("常用操作".into());
    let device = plugin(
        "test.device",
        "设备工具",
        true,
        groups,
        vec![first, second, third, fourth],
        &["command", "serial.exchange"],
    );
    let grouped = crate::plugins::group_commands(&device);
    assert_eq!(grouped.len(), 3);
    assert_eq!(grouped[0].title, "常用操作");
    assert_eq!(grouped[0].hint, "提示一");
    assert_eq!(
        grouped[0].planned,
        vec!["读取版本".to_string(), "读取寄存器状态".to_string()]
    );
    assert_eq!(
        grouped[0]
            .commands
            .iter()
            .map(|command| command.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "d"]
    );
    assert!(!grouped[0].fallback);
    assert_eq!(grouped[1].title, "写入设备");
    assert_eq!(
        grouped[1]
            .commands
            .iter()
            .map(|command| command.id.as_str())
            .collect::<Vec<_>>(),
        vec!["b"]
    );
    assert_eq!(grouped[2].title, "其他操作");
    assert!(grouped[2].fallback);
    assert!(grouped[2].planned.is_empty());
    assert_eq!(
        grouped[2]
            .commands
            .iter()
            .map(|command| command.id.as_str())
            .collect::<Vec<_>>(),
        vec!["c"]
    );

    let flat = plugin(
        "test.flat",
        "CRC-16",
        true,
        vec![],
        vec![command("crc16", "计算 CRC-16", false)],
        &["command"],
    );
    assert!(crate::plugins::group_commands(&flat).is_empty());
}

#[core::prelude::v1::test]
fn permissions_describe_flash_and_capabilities() {
    let device = plugin(
        "test.device",
        "设备工具",
        true,
        vec![],
        vec![
            command("crc", "CRC", false),
            command("flash", "Flash", true),
        ],
        &[
            "command",
            "serial.observe",
            "serial.exchange",
            "serial.control",
            "serial.flash",
            "serial.stream",
        ],
    );
    assert_eq!(
        crate::plugins::permission_labels(&device),
        vec![
            "读取提交的输入",
            "观察原始收发",
            "串口读写",
            "控制线 DTR/RTS",
            "擦写 Flash（长操作）",
            "串口流式读写（长事务）",
        ]
    );
    let minimal = plugin(
        "test.crc",
        "CRC-16",
        true,
        vec![],
        vec![command("crc16", "计算 CRC-16", false)],
        &["command"],
    );
    assert_eq!(
        crate::plugins::permission_labels(&minimal),
        vec!["读取提交的输入"]
    );
}

fn package_preview(
    current: Option<&str>,
    permissions: &[&str],
    has_offline_commands: bool,
    permission_changes: PermissionChanges,
) -> PackagePreview {
    PackagePreview {
        update_url: None,
        id: "test.pkg".into(),
        name: "Pkg Test".into(),
        version: "2.0.0".into(),
        platform: "windows-x86_64".into(),
        digest: "a".repeat(64),
        publisher_fingerprint: "b".repeat(64),
        permissions: permissions.iter().map(|c| (*c).to_owned()).collect(),
        has_offline_commands,
        current_version: current.map(str::to_owned),
        needs_permission_confirmation: current.is_none() || !permission_changes.is_empty(),
        permission_changes,
    }
}

#[core::prelude::v1::test]
fn package_preview_labels_changes_and_pending_state() {
    let fresh = package_preview(None, &["command"], true, PermissionChanges::default());
    let pending = crate::plugins::PendingPackage {
        path: "plugin.rcom-plugin".into(),
        preview: fresh.clone(),
    };
    assert_eq!(pending.confirm_label(), "确认安装");
    assert!(pending.version_summary().contains("新安装"));
    assert!(pending.version_summary().contains("v2.0.0"));
    assert_eq!(pending.permission_labels(), vec!["读取提交的输入"]);
    assert!(pending.change_lines().is_empty());
    assert!(fresh.needs_permission_confirmation);

    let minimal = package_preview(None, &[], false, PermissionChanges::default());
    assert_eq!(
        crate::plugins::preview_permission_labels(&minimal),
        vec!["无额外权限"]
    );

    let changes = PermissionChanges {
        added_capabilities: vec!["serial.exchange".into()],
        removed_capabilities: vec!["serial.observe".into()],
        added_commands: vec!["flash".into()],
        removed_commands: vec!["old_cmd".into()],
    };
    let upgrade = package_preview(
        Some("1.0.0"),
        &[
            "command",
            "serial.exchange",
            "serial.flash",
            "serial.stream",
        ],
        true,
        changes,
    );
    let pending = crate::plugins::PendingPackage {
        path: "upgrade.rcom-plugin".into(),
        preview: upgrade,
    };
    assert_eq!(pending.confirm_label(), "确认升级");
    assert!(pending.version_summary().contains("v1.0.0 → v2.0.0"));
    assert_eq!(
        pending.permission_labels(),
        vec![
            "读取提交的输入",
            "串口读写",
            "擦写 Flash（长操作）",
            "串口流式读写（长事务）",
        ]
    );
    assert_eq!(
        pending.change_lines(),
        vec![
            "新增权限  串口读写",
            "移除权限  观察原始收发",
            "新增命令  flash",
            "移除命令  old_cmd",
        ]
    );

    let unchanged = package_preview(
        Some("1.0.0"),
        &["command"],
        true,
        PermissionChanges::default(),
    );
    let pending_unchanged = crate::plugins::PendingPackage {
        path: "unchanged.rcom-plugin".into(),
        preview: unchanged,
    };
    assert_eq!(pending_unchanged.confirm_label(), "确认升级");
    assert!(pending_unchanged.change_lines().is_empty());

    let mut prompt = crate::plugins::PackagePrompt::default();
    assert!(prompt.get().is_none());
    prompt.set(pending);
    assert_eq!(prompt.get().unwrap().confirm_label(), "确认升级");
    prompt.cancel();
    assert!(prompt.get().is_none());
    prompt.set(pending_unchanged);
    let taken = prompt.take().expect("pending package");
    assert_eq!(
        taken.path,
        std::path::PathBuf::from("unchanged.rcom-plugin")
    );
    assert_eq!(taken.confirm_label(), "确认升级");
    assert!(prompt.get().is_none());
    assert!(prompt.take().is_none());
}

#[core::prelude::v1::test]
fn nav_order_places_enabled_plugin_tabs_after_terminal() {
    let disabled = plugin("test.off", "Off", false, vec![], vec![], &[]);
    let device = plugin(
        "test.device",
        "设备工具",
        true,
        vec![],
        vec![],
        &["command"],
    );
    let crc = plugin("test.crc", "CRC-16", true, vec![], vec![], &["command"]);
    let order = crate::shell::nav_order_for(&[disabled, device, crc]);
    assert_eq!(
        order,
        vec![
            crate::shell::NavTarget::Terminal,
            crate::shell::NavTarget::Plugin("test.device".into()),
            crate::shell::NavTarget::Plugin("test.crc".into()),
            crate::shell::NavTarget::History,
            crate::shell::NavTarget::Plugins,
        ]
    );
}

static SMOKE_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Desktop {
    pub(super) fn run_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        assert_eq!(self.config.port, uart::DEMO);
        assert_eq!(self.config.baud, 115200);
        assert_eq!(self.port_filter.exclude, EXCLUDE_BLUETOOTH);
        let default_visible = self.filtered_ports().unwrap();
        assert!(default_visible.iter().any(|p| p.name == uart::DEMO));
        assert!(
            default_visible
                .iter()
                .all(|p| p.kind != uart::PortKind::Bluetooth)
        );
        self.port_filter = uart::PortFilter {
            include: String::new(),
            exclude: "模拟回环".into(),
        };
        assert!(
            !self
                .filtered_ports()
                .unwrap()
                .iter()
                .any(|p| p.name == uart::DEMO)
        );
        self.port_filter = uart::PortFilter {
            include: "(".into(),
            exclude: String::new(),
        };
        assert!(self.filtered_ports().is_err());
        self.set_filter("WCH".into(), EXCLUDE_BLUETOOTH.into(), window, cx);
        assert_eq!(self.port_filter.include, "WCH");
        assert_eq!(self.filter_include.read(cx).value().as_ref(), "WCH");
        self.set_filter(String::new(), EXCLUDE_BLUETOOTH.into(), window, cx);
        self.port_filter = uart::PortFilter::default();
        self.config.baud = 9600;
        self.config.bits = DataBits::Seven;
        self.save_local();
        assert_eq!(self.profiles.get(uart::DEMO).unwrap().bits, DataBits::Seven);
        self.profiles.clear();
        self.config = Config::default();
        self.input.update(cx, |i, cx| i.set_value("AT", window, cx));
        self.smoke_rule_draft(window, cx);
        let registry = self.prepare_plugin_smoke(window, cx);
        let sample_path = registry.path().join("sample.bin").display().to_string();
        let captures = tempfile::tempdir().unwrap();
        self.recording.dir = Some(captures.path().to_owned());
        assert!(!self.record_enabled());
        self.toggle_recording();
        self.toggle();
        assert!(self.recording.running() && !self.record_default);
        cx.spawn(async move |weak, cx| {
            let _registry = registry;
            let (package_v1, package_v2) = Desktop::smoke_package_paths();
            let mut stage = 0;
            let mut checked_snapshot = false;
            let mut heights = Vec::new();
            let mut disable_target: Option<String> = None;
            let mut multiport_generation: Option<u64> = None;
            // Several independently packaged Python processes may cold-start during this run.
            for _ in 0..750 {
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                let done = weak
                    .update(cx, |s, cx| {
                        match stage {
                            0 if s.status == Status::Connected => {
                                assert_eq!(s.panel, SerialPanel::AutoCollapsed);
                                assert!(!s.dtr && !s.rts);
                                assert_eq!(
                                    s.terminal_session().unwrap().control(),
                                    uart::ControlLines::default()
                                );
                                s.set_control(uart::ControlLine::Dtr, true);
                                s.set_control(uart::ControlLine::Rts, true);
                                assert_eq!(
                                    s.terminal_session().unwrap().control(),
                                    uart::ControlLines {
                                        dtr: true,
                                        rts: true
                                    }
                                );
                                s.set_control(uart::ControlLine::Dtr, false);
                                assert_eq!(
                                    s.terminal_session().unwrap().control(),
                                    uart::ControlLines {
                                        dtr: false,
                                        rts: true
                                    }
                                );
                                assert!(!s.dtr && s.rts);
                                s.paused = true;
                                s.navigate(Page::Plugins, cx);
                                s.start_plugin_smoke(cx);
                                s.send(cx);
                            }
                            1 if s.rx == 2 && s.plugin_smoke_done() => {
                                if s.plugins
                                    .entries
                                    .iter()
                                    .any(|p| p.id == "rustcom.crc16" && p.enabled)
                                {
                                    assert!(
                                        matches!(&s.page, Page::Plugin(id) if id == "rustcom.crc16")
                                    );
                                } else {
                                    assert!(s.page == Page::Plugins);
                                }
                                assert_eq!(s.status, Status::Connected);
                                assert!(s.events.is_empty());
                                s.toggle_recording();
                                assert!(!s.recording.running());
                                let file = std::fs::read_dir(captures.path())
                                    .unwrap().next().unwrap().unwrap().path();
                                let chunk = capture::load(&file, 0).unwrap();
                                assert_eq!(chunk.events.len(), 2);
                                assert_eq!(&*chunk.events[1].bytes, b"AT");
                                s.panel.toggle();
                                s.navigate(Page::History, cx);
                            }
                            2 => {
                                s.page = Page::Settings;
                                s.settings_tab = SettingsTab::Filter;
                                s.paused = false;
                            }
                            3 => {
                                s.settings_tab = SettingsTab::Display;
                            }
                            4 if s.events.len() == 2 => {
                                assert_eq!(s.panel, SerialPanel::Expanded);
                                s.navigate(Page::Terminal, cx);
                                assert_eq!(s.blocks.blocks().len(), 2);
                                s.ingest_block(&uart::Event::recorded(
                                    1000,
                                    Duration::from_millis(1),
                                    Direction::Rx,
                                    b"line1\r",
                                ));
                                s.ingest_block(&uart::Event::recorded(
                                    1001,
                                    Duration::from_millis(10),
                                    Direction::Rx,
                                    b"\r\nline2\r\r\n",
                                ));
                                assert_eq!(s.blocks.blocks().len(), 3);
                                let block = s.blocks.blocks().back().unwrap().clone();
                                assert_eq!(block.text, "line1\nline2");
                                assert_eq!(
                                    block.raw_lines().collect::<Vec<_>>(),
                                    [&b"line1\r\r\n"[..], b"line2\r\r\n"]
                                );
                                s.toggle_detail(block.seq, 0);
                                s.toggle_detail(block.seq, 1);
                                s.toggle_detail(s.blocks.blocks()[0].seq, 0);
                                s.ingest_block(&uart::Event::recorded(
                                    1002,
                                    Duration::from_millis(200),
                                    Direction::Rx,
                                    [b'A'; 407],
                                ));
                                s.toggle_detail(1002, 0);
                                s.ingest_block(&uart::Event::recorded(
                                    1003,
                                    Duration::from_millis(500),
                                    Direction::Rx,
                                    b"sample log\n".repeat(96),
                                ));
                                assert_eq!(s.map_len(), 101);
                                assert_eq!(s.time_mode, log_time::TimeMode::Elapsed);
                                assert_eq!(s.log_time_width(), px(72.));
                                assert_eq!(s.log_time_text(Duration::from_millis(45_999), std::time::UNIX_EPOCH), "000045.999");
                                s.set_time_mode(log_time::TimeMode::Wall);
                                assert!(s.log_time_width() > px(72.));
                                assert_eq!(s.log_time_width(), px(149.));
                                assert_eq!(
                                    s.log_time_text(Duration::from_millis(45_999), std::time::UNIX_EPOCH).len(),
                                    21
                                );
                                if s.plugins.entries.iter().any(|p| p.id == "test.extension" && p.enabled) {
                                    assert_eq!(s.device.associations.len(), 1);
                                    assert_eq!(s.device.associations[0].title, "回环测试设备");
                                    assert_eq!(s.device.associations[0].evidence, "RX 日志特征");
                                    assert!(s.device_badge(cx).is_some());
                                    assert!(s.device_floating(cx).is_some());
                                    s.device.toggle_hidden();
                                    assert!(s.device_floating(cx).is_none());
                                    assert!(s.device_badge(cx).is_some());
                                    s.device.toggle_hidden();
                                }
                                s.block_scroll.scroll_to(ListOffset {
                                    item_ix: 1,
                                    ..Default::default()
                                });
                            }
                            5 => {
                                assert_eq!(s.text_rows.0.len(), 4);
                                // Virtual rows need not fit simultaneously when toolbars wrap.
                                let index = heights.len() + 1;
                                if let Some(bounds) = s.block_scroll.bounds_for_item(index) {
                                    heights.push(bounds.size.height);
                                }
                                if heights.len() < 3 {
                                    s.block_scroll.scroll_to(ListOffset {
                                        item_ix: heights.len() + 1,
                                        ..Default::default()
                                    });
                                    cx.notify();
                                    return false;
                                }
                                assert!(heights[1] > heights[0] + px(90.), "{heights:?}");
                                assert!(heights[2] > heights[0] + px(120.), "{heights:?}");
                                s.toggle_detail(1000, 0);
                                assert!(s.text_rows.0.contains(&(1000, 1)));
                                assert_eq!(s.text_rows.0.len(), 3);
                                let bounds = s.block_scroll.viewport_bounds();
                                s.seek_map(bounds.top() + bounds.size.height * 0.5);
                                let pos = s.block_scroll.logical_scroll_top();
                                assert_eq!(pos.item_ix, 4);
                                assert_eq!(pos.offset_in_item, px(45. * 22.));
                                assert!(!s.follow);
                                s.set_time_mode(log_time::TimeMode::Elapsed);
                                s.smoke_highlight();
                            }
                            6 => {
                                if s.smoke_save_draft(cx) {
                                    cx.notify();
                                    return false;
                                }
                                let Some(line) = s.colors.line(&s.blocks.blocks()[2], 0) else {
                                    return false;
                                };
                                assert_eq!(line.text, "line1");
                                assert_eq!(line.spans[0].style.fg, Some(GREEN));
                                assert!(line.spans[0].style.bold);
                                if s.find.query.is_none() {
                                    s.smoke_find();
                                    s.search_for("LINE".into());
                                    cx.notify();
                                    return false;
                                }
                                if s.colors.busy() {
                                    return false;
                                }
                                assert_eq!(s.colors.index.hits, [(1000, 0, 0), (1000, 1, 0)]);
                                if !s.find.only {
                                    assert_eq!(s.sample_key(0, 1, s.map_len()), (1000, 0));
                                    s.move_hit(false);
                                    assert_eq!(s.sample_key(0, 1, s.map_len()), (1000, 1));
                                    assert_eq!(s.find.current, Some((1000, 1, 0)));
                                    s.toggle_filter();
                                    assert_eq!(s.find.rows, [(1000, 0), (1000, 1)]);
                                    assert_eq!(s.map_len(), 2);
                                    assert!(!s.follow);
                                    cx.notify();
                                    return false;
                                }
                                s.move_hit(true);
                                assert_eq!(s.find.current, Some((1000, 0, 0)));
                                assert_eq!(&*s.blocks.blocks()[2].bytes, b"line1\r\r\nline2\r\r\n");
                                s.toggle_filter();
                                s.search_for(String::new());
                                assert!(s.colors.index.hits.is_empty());
                                s.smoke_mark(cx);
                                s.toggle_detail(s.events[1].seq, 0);
                            }
                            7 if s.hex_rows.0.len() == 2
                                && s.hex_scroll.bounds_for_item(1).is_some() =>
                            {
                                assert_eq!(s.hex_rows.0.len(), 2);
                                assert!(
                                    s.hex_scroll.bounds_for_item(1).unwrap().size.height > px(55.)
                                );
                                s.smoke_notices();
                                // Cancel while a retry is still opening and the old worker is closing.
                                s.status = Status::Opening;
                                s.retry = Some(Default::default());
                                s.toggle();
                                assert!(s.closing && s.retry.is_none());
                            }
                            8 if s.status == Status::Closed => {
                                assert_eq!(s.panel, SerialPanel::Expanded);
                                assert!(!s.dtr && !s.rts);
                                assert!(s.terminal_session().is_none());
                                assert!(!s.hub.is_open(uart::DEMO));
                                assert!(!s.closing && s.retry.is_none());
                                assert!(s.device.associations.is_empty());
                                assert!(s.device_badge(cx).is_none());
                                assert!(s.device_floating(cx).is_none());
                                // Exercise the cancellation button state with a stopped worker.
                                let counts = (s.events.len(), s.rx, s.tx, s.cursor);
                                s.status = Status::Failed("offline".into());
                                s.retry = Some(Default::default());
                                assert!(s.active());
                                assert_eq!(s.status_label(), "自动重连中");
                                s.toggle();
                                s.tick(cx);
                                assert!(!s.active() && s.retry.is_none());
                                assert_eq!(s.status, Status::Closed);
                                assert_eq!(counts, (s.events.len(), s.rx, s.tx, s.cursor));
                                s.toggle();
                            }
                            9 if s.status == Status::Connected => {
                                assert!(s.text_rows.0.is_empty() && s.hex_rows.0.is_empty());
                                assert_eq!(s.panel, SerialPanel::AutoCollapsed);
                                assert!(!s.dtr && !s.rts);
                                if !checked_snapshot {
                                    s.smoke_snapshot(cx);
                                    checked_snapshot = true;
                                    if s.has_extensions() {
                                        s.smoke_open_extensions();
                                    }
                                }
                                if s.has_extensions() && !s.smoke_query_ready(cx) {
                                    return false;
                                }
                                s.start_extension_page_smoke(cx);
                            }
                            10 => {
                                if !s.extension_annotation_ready(cx) {
                                    return false;
                                }
                            }
                            11 if s.extension_smoke_done() => {
                                s.start_clear_smoke(cx);
                            }
                            12 => {
                                if !s.plugin_output_contains("test.extension", "[模拟] 数据已清空")
                                {
                                    return false;
                                }
                                assert!(s.plugins.running().is_none());
                                s.start_write_smoke(&sample_path, cx);
                            }
                            13 => {
                                if !s.plugin_output_contains("test.extension", "[模拟] 样例已写入")
                                {
                                    return false;
                                }
                                assert!(s.plugins.running().is_none());
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                let lease = s
                                    .terminal_session()
                                    .unwrap()
                                    .access()
                                    .begin("queue-test")
                                    .unwrap();
                                s.send(cx);
                                assert_eq!(s.pending, 1);
                                s.cancel_pending();
                                assert_eq!(s.pending, 0);
                                drop(lease);
                                s.toggle();
                            }
                            14 if s.status == Status::Closed => {
                                s.check_extension_disconnected();
                                assert_eq!(s.panel, SerialPanel::Expanded);
                                let target =
                                    ["test.extension", "rustcom.crc16"].into_iter().find_map(|id| {
                                        s.plugins
                                            .entries
                                            .iter()
                                            .find(|p| p.id == id && p.enabled)
                                            .map(|_| id)
                                    });
                                let Some(target) = target else {
                                    stage = 23;
                                    cx.notify();
                                    return false;
                                };
                                if target == "test.extension" {
                                    assert!(
                                        matches!(&s.page, Page::Plugin(id) if id == "test.extension")
                                    );
                                } else {
                                    s.navigate(Page::Plugin(target.into()), cx);
                                    assert!(matches!(&s.page, Page::Plugin(id) if id == target));
                                }
                                assert!(s.enabled_plugin_tabs().iter().any(|(id, _)| id == target));
                                s.disable_smoke_plugin(target, cx);
                                disable_target = Some(target.to_string());
                            }
                            15 if !s.plugins.busy => {
                                let target = disable_target.as_deref().expect("disable target");
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                assert!(
                                    s.plugins
                                        .entries
                                        .iter()
                                        .any(|p| p.id == target && !p.enabled)
                                );
                                assert!(
                                    !s.enabled_plugin_tabs().iter().any(|(id, _)| id == target)
                                );
                                if target == "test.extension"
                                    && let Some(crc) = s
                                        .plugins
                                        .entries
                                        .iter()
                                        .find(|p| p.id == "rustcom.crc16" && p.enabled)
                                {
                                    assert!(
                                        s.enabled_plugin_tabs()
                                            .iter()
                                            .any(|(id, label)| id == "rustcom.crc16"
                                                && label == &crc.tab)
                                    );
                                }
                                assert!(s.page == Page::Plugins);
                                assert!(s.plugins.tools.render(target).is_none());
                                assert!(s.plugins.fields.is_empty());
                                s.remove_smoke_plugin(target, cx);
                            }
                            16 if !s.plugins.busy => {
                                let target = disable_target.as_deref().expect("remove target");
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                assert!(!s.plugins.entries.iter().any(|p| p.id == target));
                                assert!(
                                    !s.enabled_plugin_tabs().iter().any(|(id, _)| id == target)
                                );
                                assert!(s.page == Page::Plugins);
                                assert!(s.plugins.tools.render(target).is_none());
                                assert!(s.plugins.fields.is_empty());
                                if let (Some(v1), Some(_)) = (&package_v1, &package_v2) {
                                    s.smoke_start_package_inspect(v1.clone(), cx);
                                } else {
                                    stage = 22;
                                }
                            }
                            17 if !s.plugins.busy => {
                                let v1 = package_v1.as_ref().expect("package v1");
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                let pending = s
                                    .plugins
                                    .pending_package
                                    .get()
                                    .expect("pending package preview");
                                assert_eq!(pending.preview.id, "rustcom.pkgdemo");
                                assert_eq!(pending.preview.version, "1.0.0");
                                assert_eq!(pending.preview.current_version, None);
                                assert_eq!(pending.preview.platform, "windows-x86_64");
                                assert_eq!(pending.preview.publisher_fingerprint.len(), 64);
                                assert_eq!(pending.confirm_label(), "确认安装");
                                assert_eq!(pending.permission_labels(), vec!["读取提交的输入"]);
                                assert!(pending.change_lines().is_empty());
                                s.cancel_pending_package();
                                assert!(s.plugins.pending_package.get().is_none());
                                s.smoke_start_package_inspect(v1.clone(), cx);
                            }
                            18 if !s.plugins.busy => {
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                let pending = s
                                    .plugins
                                    .pending_package
                                    .get()
                                    .expect("pending package preview");
                                assert_eq!(pending.preview.id, "rustcom.pkgdemo");
                                assert_eq!(pending.confirm_label(), "确认安装");
                                s.confirm_pending_package(cx);
                            }
                            19 if !s.plugins.busy => {
                                let v2 = package_v2.as_ref().expect("package v2");
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                let plugin = s
                                    .plugins
                                    .entries
                                    .iter()
                                    .find(|p| p.id == "rustcom.pkgdemo")
                                    .expect("installed package");
                                assert_eq!(plugin.version, "1.0.0");
                                assert!(!plugin.enabled);
                                assert!(s.plugins.pending_package.get().is_none());
                                assert!(
                                    !s.enabled_plugin_tabs()
                                        .iter()
                                        .any(|(id, _)| id == "rustcom.pkgdemo")
                                );
                                assert!(s.smoke_rollback_version("rustcom.pkgdemo").is_none());
                                s.smoke_start_package_inspect(v2.clone(), cx);
                            }
                            20 if !s.plugins.busy => {
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                let pending = s
                                    .plugins
                                    .pending_package
                                    .get()
                                    .expect("pending upgrade preview");
                                assert_eq!(pending.preview.id, "rustcom.pkgdemo");
                                assert_eq!(pending.preview.version, "2.0.0");
                                assert_eq!(
                                    pending.preview.current_version.as_deref(),
                                    Some("1.0.0")
                                );
                                assert_eq!(pending.confirm_label(), "确认升级");
                                assert_eq!(
                                    pending.preview.permission_changes.added_commands,
                                    vec!["extra".to_string()]
                                );
                                assert!(
                                    pending
                                        .change_lines()
                                        .contains(&"新增命令  extra".to_string())
                                );
                                s.confirm_pending_package(cx);
                            }
                            21 if !s.plugins.busy => {
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                let plugin = s
                                    .plugins
                                    .entries
                                    .iter()
                                    .find(|p| p.id == "rustcom.pkgdemo")
                                    .expect("upgraded package");
                                assert_eq!(plugin.version, "2.0.0");
                                assert!(!plugin.enabled);
                                assert_eq!(
                                    s.smoke_rollback_version("rustcom.pkgdemo").as_deref(),
                                    Some("1.0.0")
                                );
                                s.smoke_rollback_package("rustcom.pkgdemo", "2.0.0", "1.0.0", cx);
                            }
                            22 if !s.plugins.busy => {
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                let plugin = s
                                    .plugins
                                    .entries
                                    .iter()
                                    .find(|p| p.id == "rustcom.pkgdemo")
                                    .expect("rolled back package");
                                assert_eq!(plugin.version, "1.0.0");
                                assert!(s.smoke_rollback_version("rustcom.pkgdemo").is_none());
                                s.remove_smoke_plugin("rustcom.pkgdemo", cx);
                            }
                            23 if !s.plugins.busy => {
                                assert!(s.plugins.error.is_none(), "{:?}", s.plugins.error);
                                assert!(
                                    !s.plugins.entries.iter().any(|p| p.id == "rustcom.pkgdemo")
                                );
                                // Multi-port sharing on simulated loopback ports; no real COM
                                // device is opened. One plugin consumer keeps the port alive
                                // across terminal disconnects.
                                let cfg = Config {
                                    port: "COM2-SIM".into(),
                                    ..Default::default()
                                };
                                s.hub
                                    .acquire_loopback_as(
                                        "COM2-SIM",
                                        cfg.clone(),
                                        uart::PortConsumer::Plugin("test.external".into()),
                                    )
                                    .unwrap();
                                let snapshot = s.hub.snapshot("COM2-SIM").unwrap();
                                assert!(!snapshot.terminal);
                                assert_eq!(snapshot.plugins, vec!["test.external".to_string()]);
                                s.config = cfg;
                                s.toggle();
                                assert_eq!(s.terminal_port.as_deref(), Some("COM2-SIM"));
                                s.plugins.entries.push(plugin(
                                    "test.port",
                                    "端口测试",
                                    true,
                                    vec![],
                                    vec![command("check", "检查", true)],
                                    &["command", "serial.exchange"],
                                ));
                            }
                            24 if s.status == Status::Connected
                                && s.terminal_session().is_some() =>
                            {
                                assert_eq!(s.hub.consumers("COM2-SIM"), 2);
                                let fake = s
                                    .plugins
                                    .entries
                                    .iter()
                                    .find(|p| p.id == "test.port")
                                    .cloned()
                                    .expect("synthetic serial plugin");
                                // Pinning the terminal's port shares the same session.
                                s.select_plugin_port("test.port", Some("COM2-SIM".into()), cx);
                                let info = s.plugin_port_info(&fake);
                                assert!(!info.follow && info.leased && info.connected);
                                assert!(
                                    info.shared_note
                                        .as_deref()
                                        .is_some_and(|note| note.contains("串口页")),
                                    "{:?}",
                                    info.shared_note
                                );
                                assert_eq!(s.hub.consumers("COM2-SIM"), 3);
                                let generation =
                                    s.terminal_session().unwrap().access().generation();
                                s.smoke_hotplug_options();
                                for present in [true, false, true] {
                                    s.discovery.simulate(if present {
                                        &["COM2-SIM", "COM8"]
                                    } else {
                                        &["COM8"]
                                    });
                                    assert_eq!(s.discovery.missing("COM2-SIM"), !present);
                                    assert!(
                                        s.filtered_ports()
                                            .unwrap()
                                            .iter()
                                            .any(|p| p.name == "COM8")
                                    );
                                    assert_eq!(s.config.port, "COM2-SIM");
                                    let pinned = s.plugin_port_info(&fake);
                                    assert_eq!(pinned.selected_port.as_deref(), Some("COM2-SIM"));
                                    assert!(pinned.leased && pinned.connected);
                                    assert_eq!(s.hub.consumers("COM2-SIM"), 3);
                                    assert_eq!(
                                        s.terminal_session().unwrap().access().generation(),
                                        generation
                                    );
                                }
                                // Selecting an unopened port stays disconnected until opened.
                                s.select_plugin_port("test.port", Some(uart::DEMO.into()), cx);
                                let info = s.plugin_port_info(&fake);
                                assert!(!info.follow && !info.leased && !info.connected);
                                assert_eq!(info.port, uart::DEMO);
                                assert!(!s.hub.is_open(uart::DEMO));
                                s.open_plugin_port("test.port", cx);
                                let info = s.plugin_port_info(&fake);
                                assert!(info.leased && !info.follow);
                                assert!(s.hub.is_open(uart::DEMO));
                                assert_eq!(s.hub.consumers(uart::DEMO), 1);
                                assert_eq!(s.hub.consumers("COM2-SIM"), 2);
                                multiport_generation = s
                                    .terminal_session()
                                    .map(|session| session.access().generation());
                            }
                            25 if s.status == Status::Connected
                                && s.hub.session(uart::DEMO).is_some_and(|session| {
                                    session.read(0).status == Status::Connected
                                }) =>
                            {
                                let demo = s.hub.session(uart::DEMO).unwrap();
                                assert_ne!(
                                    demo.access().generation(),
                                    multiport_generation.expect("terminal generation")
                                );
                                let snapshot = s.hub.snapshot(uart::DEMO).unwrap();
                                assert_eq!(snapshot.plugins, vec!["test.port".to_string()]);
                                assert!(!snapshot.terminal);
                                let fake = s
                                    .plugins
                                    .entries
                                    .iter()
                                    .find(|p| p.id == "test.port")
                                    .cloned()
                                    .unwrap();
                                // Returning to Follow releases the independent port lease.
                                s.select_plugin_port("test.port", None, cx);
                                let info = s.plugin_port_info(&fake);
                                assert!(info.follow && info.connected);
                                assert!(!s.hub.is_open(uart::DEMO));
                                assert_eq!(s.hub.consumers("COM2-SIM"), 2);
                                // Disconnecting the terminal keeps the port for the other consumer.
                                s.toggle();
                                assert!(s.closing);
                                assert!(s.hub.is_open("COM2-SIM"));
                                assert!(!s.hub.snapshot("COM2-SIM").unwrap().terminal);
                                assert_eq!(s.hub.consumers("COM2-SIM"), 1);
                            }
                            26 if s.status == Status::Closed && !s.closing => {
                                assert!(s.terminal_port.is_none());
                                // Conflicting parameters are rejected, never opening COM2-SIM twice.
                                s.config.baud = 9600;
                                s.toggle();
                                assert!(s.message.contains("相同参数"), "{}", s.message);
                                assert!(!s.hub.snapshot("COM2-SIM").unwrap().terminal);
                                assert_eq!(s.hub.consumers("COM2-SIM"), 1);
                                assert!(s.terminal_port.is_none());
                                // Matching parameters reattach to the same shared session.
                                s.config.baud = 115200;
                                multiport_generation = s
                                    .hub
                                    .session("COM2-SIM")
                                    .map(|session| session.access().generation());
                                s.toggle();
                                assert_eq!(s.terminal_port.as_deref(), Some("COM2-SIM"));
                                assert_eq!(s.hub.consumers("COM2-SIM"), 2);
                            }
                            27 if s.status == Status::Connected
                                && s.terminal_session().is_some() =>
                            {
                                assert_eq!(
                                    s.terminal_session().unwrap().access().generation(),
                                    multiport_generation.expect("shared generation")
                                );
                                let fake = s
                                    .plugins
                                    .entries
                                    .iter()
                                    .find(|p| p.id == "test.port")
                                    .cloned()
                                    .unwrap();
                                s.select_plugin_port("test.port", Some("COM2-SIM".into()), cx);
                                assert_eq!(s.hub.consumers("COM2-SIM"), 3);
                                let info = s.plugin_port_info(&fake);
                                assert!(info.leased && info.connected);
                                s.select_plugin_port("test.port", None, cx);
                                assert_eq!(s.hub.consumers("COM2-SIM"), 2);
                                s.toggle();
                                assert!(s.closing && s.hub.is_open("COM2-SIM"));
                                s.hub.release(
                                    "COM2-SIM",
                                    &uart::PortConsumer::Plugin("test.external".into()),
                                );
                                assert!(!s.hub.is_open("COM2-SIM"));
                                assert!(s.terminal_session().is_none());
                            }
                            28 if s.status == Status::Closed && !s.closing => {
                                assert!(s.terminal_port.is_none());
                                assert!(!s.hub.is_open("COM2-SIM"));
                                assert!(!s.hub.is_open(uart::DEMO));
                                s.plugins.entries.retain(|p| p.id != "test.port");
                                s.config = Config::default();
                                s.page = Page::Settings;
                                s.settings_tab = SettingsTab::Appearance;
                                s.appearance = appearance::Mode::Light;
                                s.record_default = true;
                                assert!(s.record_enabled());
                                s.toggle();
                            }
                            29 if s.status == Status::Connected => {
                                assert!(s.recording.running());
                                s.settings_tab = SettingsTab::History;
                                s.appearance = appearance::Mode::Auto;
                            }
                            30 => {
                                let path = std::fs::read_dir(captures.path()).unwrap()
                                    .find_map(|entry| {
                                        let path = entry.unwrap().path();
                                        let chunk = capture::load(&path, 0).unwrap();
                                        (!chunk.events.is_empty()).then_some(path)
                                    }).unwrap();
                                s.navigate(Page::History, cx);
                                s.request_page(path, vec![0], cx);
                            }
                            31 if s.archive.replaying() => {
                                assert!(s.page == Page::Terminal);
                                assert_eq!(s.blocks.blocks().len(), 2);
                                s.export_menu = true;
                                s.send(cx);
                                assert_eq!(s.terminal_session().unwrap().pending(), 0);
                                s.terminal_session().unwrap().write(b"live".to_vec()).unwrap();
                            }
                            32 if s.rx == 4 => {
                                assert_eq!(&*s.events[1].bytes, b"AT");
                                s.return_live();
                                assert_eq!(&*s.events[1].bytes, b"live");
                                s.toggle();
                                assert!(!s.recording.running());
                                let logs = std::fs::read_dir(captures.path()).unwrap()
                                    .map(|entry| capture::load(&entry.unwrap().path(), 0).unwrap())
                                    .collect::<Vec<_>>();
                                assert_eq!(logs.len(), 2);
                                assert!(logs.iter().all(|log| log.events.len() == 2));
                                assert!(logs.iter().any(|log| &*log.events[0].bytes == b"live"));
                                s.page=Page::Settings;
                                s.settings_tab=SettingsTab::Updates;
                                if let Some(feed)=std::env::var_os("RUSTCOM_TEST_APP_FEED") {
                                    s.check_updates(Some(feed.into()),cx);
                                }
                            }
                            33 if !s.updates.busy => {
                                if std::env::var_os("RUSTCOM_TEST_APP_FEED").is_some() {s.download_update(cx);}
                            }
                            34 if !s.updates.busy => {
                                if std::env::var_os("RUSTCOM_TEST_APP_FEED").is_some() {assert!(s.update_ready());}
                                SMOKE_OK.store(true, std::sync::atomic::Ordering::SeqCst);
                                return true;
                            }
                            _ => return false,
                        }
                        stage += 1;
                        cx.notify();
                        false
                    })
                    .unwrap();
                if done {
                    break;
                }
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    }
}
#[core::prelude::v1::test]
#[ignore = "requires an interactive Windows desktop"]
fn native_smoke() {
    run();
    assert!(SMOKE_OK.load(std::sync::atomic::Ordering::SeqCst));
}
