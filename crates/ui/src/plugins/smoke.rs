use super::*;

const CRC: &str = "rustcom.crc16";
const DEMO_EXTENSION: &str = "test.extension";

const DEMO_MANIFEST: &str = r#"{
  "schema": 1,
  "id": "test.extension",
  "name": "扩展测试",
  "tab": "扩展",
  "version": "1.0.0",
  "api_min": 8,
  "api_max": 8,
  "entry": "extension-fixture.exe",
  "capabilities": ["command", "serial.observe", "serial.exchange", "serial.control", "serial.stream", "serial.configure"],
  "serial_extensions": {
    "version": 4,
    "describe": "extension_describe",
    "preview": "extension_preview",
    "execute": "extension_execute",
    "decode": {"command": "extension_decode"},
    "detection": {
      "title": "回环测试设备",
      "rx_patterns": ["^AT$"],
      "usb": [{"vid": "1234", "pid": "5678"}]
    }
  },
  "groups": [{
    "title": "常用操作",
    "hint": "框架自带的扩展测试插件。",
    "planned": []
  }],
  "commands": [
    {"id": "status", "title": "读取状态", "serial": true, "group": "常用操作", "timeout_secs": 30},
    {"id": "restart", "title": "重启设备", "serial": true, "group": "常用操作", "timeout_secs": 30},
    {"id": "clear", "title": "清空数据", "serial": false, "group": "常用操作", "confirm": "将清空测试数据", "timeout_secs": 120},
    {"id": "write_sample", "title": "写入样例", "serial": false, "group": "常用操作", "timeout_secs": 120, "fields": [{"id": "target", "label": "目标文件", "kind": "file", "default": "", "placeholder": "选择样例文件"}]},
    {"id": "extension_describe", "title": "扩展页面描述", "serial": false, "group": "常用操作", "timeout_secs": 10},
    {"id": "extension_preview", "title": "扩展预览", "serial": false, "group": "常用操作", "timeout_secs": 10},
    {"id": "extension_execute", "title": "扩展执行", "serial": true, "group": "常用操作", "timeout_secs": 30},
    {"id": "extension_decode", "title": "扩展解析", "serial": false, "group": "常用操作", "timeout_secs": 10}
  ]
}"#;

// Minimal public fixture executable for the serial-extension smoke path. It only echoes the
// protocol messages required by the host and never touches a real serial device.
const DEMO_FIXTURE: &str = r##"
use std::io::{self, BufRead, Write};
fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("\"{key}\":");
    let rest = &line[line.find(&marker)? + marker.len()..];
    if let Some(rest) = rest.strip_prefix('"') {
        rest.find('"').map(|end| &rest[..end])
    } else {
        Some(rest.trim_start().split([',', '}']).next()?.trim())
    }
}
fn send(text: &str) {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes()).unwrap();
    out.write_all(b"\n").unwrap();
    out.flush().unwrap();
}
fn notes(events: &str) -> String {
    let mut notes = Vec::new();
    let mut rest = events;
    while let Some(pos) = rest.find("\"seq\":") {
        rest = &rest[pos + 6..];
        let seq = rest.trim_start().split([',', '}']).next().unwrap_or("0").trim();
        let Some(pos) = rest.find("\"hex\":\"") else { break };
        let tail = &rest[pos + 7..];
        let Some(end) = tail.find('"') else { break };
        let len = tail[..end].len() / 2;
        if len > 0 && notes.len() < 32 {
            notes.push(format!("{{\"first\":{seq},\"last\":{seq},\"start\":0,\"end\":{len},\"text\":\"观察\"}}"));
        }
        rest = &tail[end..];
    }
    notes.join(",")
}
fn main() {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line).unwrap() == 0 { return; }
        let kind = value(&line, "type").unwrap_or("");
        match kind {
            "hello" => {
                let api = value(&line, "api").unwrap_or("6");
                let plugin = value(&line, "plugin").unwrap_or("test.extension");
                send(&format!("{{\"type\":\"ready\",\"api\":{api},\"plugin\":\"{plugin}\"}}"));
            }
            "bind" => {}
            "events" => {
                let id = value(&line, "id").unwrap_or("1");
                let notes = notes(&line);
                send(&format!("{{\"type\":\"view\",\"id\":{id},\"panel\":{{\"title\":\"状态日志\",\"rows\":[[\"状态\",\"运行\"]],\"logs\":[\"观察中\"],\"notes\":[{notes}]}}}}"));
            }
            "invoke" => {
                let id = value(&line, "id").unwrap_or("1");
                let command = value(&line, "command").unwrap_or("");
                if command == "extension_describe" {
                    let payload = r#"{"version":1,"title":"扩展测试","description":"声明式扩展测试页面","quick_actions":[{"id":"quick_status","label":"读取状态","icon":"info"}],"requests":[{"id":"demo_request","label":"参数请求","preview":true,"submit_label":"发送","fields":[{"id":"text","label":"文本","kind":"text","default":"AT"},{"id":"enabled","label":"开关","kind":"switch","default":"false"}]}]}"#;
                    send(&format!("{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}", payload));
                } else if command == "extension_preview" {
                    let payload = r#"{"version":1,"valid":true,"title":"模拟帧","summary":"演示预览","hex":"01 03 00 00 00 01 84 0A"}"#;
                    send(&format!("{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}", payload));
                } else if command == "extension_execute" {
                    let payload = r#"{"version":1,"title":"模拟执行","summary":"[模拟] 扩展操作完成","fields":[{"name":"status","value":"运行"}],"logs":["模拟扩展执行"]}"#;
                    send(&format!("{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}", payload));
                } else if command == "extension_decode" {
                    let payload = r#"{"version":2,"applicable":true,"title":"模拟解析","summary":"DEMO","fields":[{"name":"类型","value":"演示","raw":"01","offset":0,"length":1}]}"#;
                    send(&format!("{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}", payload));
                } else if command == "status" {
                    send(&format!("{{\"type\":\"view\",\"id\":{id},\"panel\":{{\"title\":\"设备信息\",\"rows\":[[\"status\",\"运行\"],[\"来源\",\"模拟\"]],\"logs\":[\"读取状态完成\"]}}}}"));
                    send(&format!("{{\"type\":\"exchange\",\"id\":{id},\"tx\":\"01\",\"until\":\"\",\"timeout_ms\":1000}}"));
                    send(&format!("{{\"type\":\"result\",\"id\":{id},\"output\":\"[模拟] 状态已读取\"}}"));
                } else if command == "restart" {
                    send(&format!("{{\"type\":\"result\",\"id\":{id},\"output\":\"[模拟] 重启设备完成\"}}"));
                } else if command == "clear" {
                    send(&format!("{{\"type\":\"result\",\"id\":{id},\"output\":\"[模拟] 数据已清空\"}}"));
                } else if command == "write_sample" {
                    send(&format!("{{\"type\":\"result\",\"id\":{id},\"output\":\"[模拟] 样例已写入\"}}"));
                } else {
                    send(&format!("{{\"type\":\"error\",\"id\":{id},\"code\":\"unknown\",\"message\":\"unknown command\"}}"));
                }
            }
            _ => {}
        }
    }
}
"##;

fn plugin_dir(raw: std::ffi::OsString) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.exists() {
        return path;
    }
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let candidate = workspace.join(&path);
    if candidate.exists() { candidate } else { path }
}

impl Desktop {
    pub(crate) fn smoke_hotplug_options(&mut self) {
        let generation = self.terminal_session().unwrap().access().generation();
        for present in [false, true, false, true] {
            self.discovery.simulate(if present {
                &["COM2-SIM", "COM19"]
            } else {
                &["COM2-SIM"]
            });
            assert_eq!(
                self.plugin_port_options(DEMO_EXTENSION)
                    .iter()
                    .any(|p| p == "COM19"),
                present
            );
            assert!(!self.hub.is_open("COM19"));
            assert_eq!(
                self.terminal_session().unwrap().access().generation(),
                generation
            );
        }
    }

    fn install_demo_extension(host: &mut Host, root: &std::path::Path) {
        let dir = root.join("extension-fixture");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.json"), DEMO_MANIFEST).unwrap();
        // Compile the minimal fixture process so the smoke path works the same way on Windows.
        let fixture = std::env::temp_dir().join(format!(
            "rustcom-extension-fixture-{}.rs",
            std::process::id()
        ));
        std::fs::write(&fixture, DEMO_FIXTURE).unwrap();
        let exe = dir.join("extension-fixture.exe");
        let status = std::process::Command::new("rustc")
            .args(["--edition=2021", "-o"])
            .arg(&exe)
            .arg(&fixture)
            .status()
            .expect("compile extension fixture");
        let _ = std::fs::remove_file(&fixture);
        assert!(status.success(), "extension fixture compile failed");
        host.import(&dir).unwrap();
        host.set_enabled(DEMO_EXTENSION, true).unwrap();
    }

    pub(crate) fn smoke_package_paths() -> (Option<PathBuf>, Option<PathBuf>) {
        let read = |name: &str| std::env::var_os(name).map(plugin_dir);
        (
            read("RUSTCOM_TEST_PACKAGE_V1"),
            read("RUSTCOM_TEST_PACKAGE_V2"),
        )
    }

    pub(crate) fn smoke_rollback_version(&self, id: &str) -> Option<String> {
        self.plugins
            .host
            .as_ref()
            .and_then(|host| host.rollback_version(id))
    }

    pub(crate) fn smoke_start_package_inspect(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.inspect_package(path, cx);
    }

    pub(crate) fn smoke_rollback_package(
        &mut self,
        id: &str,
        current: &str,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_owned();
        let message = format!("插件已回滚 v{current} → v{target}");
        self.edit_plugins_with(cx, Some(message), move |host| {
            host.rollback(&id).map(|_| ())
        });
    }

    pub(crate) fn prepare_plugin_smoke(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("sample.bin"), [0x01u8, 0x02, 0x03]).unwrap();
        let mut host = Host::at(dir.path()).unwrap();
        assert!(host.list().is_empty());
        if let Some(path) = std::env::var_os("RUSTCOM_TEST_CRC_DIR") {
            host.import(&plugin_dir(path)).unwrap();
            assert!(!host.list()[0].enabled);
            host.set_enabled(CRC, true).unwrap();
            self.plugins.input.update(cx, |input, cx| {
                input.set_value("01 03 00 00 00 0A", window, cx)
            });
        }
        Self::install_demo_extension(&mut host, dir.path());
        self.plugins.load_epoch = self.plugins.load_epoch.wrapping_add(1);
        self.plugins.busy = false;
        self.plugins.error = None;
        self.plugins.output = None;
        self.plugins.fields.clear();
        self.plugins.pending_confirm = None;
        self.plugins.pending_package.cancel();
        self.plugins.entries = host.list();
        self.plugins.host = Some(host);
        dir
    }

    pub(crate) fn start_plugin_smoke(&mut self, cx: &mut Context<Self>) {
        assert!(self.plugins.running().is_none());
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|p| p.id == CRC && p.enabled)
            .cloned()
        else {
            return;
        };
        let tab = plugin.tab.clone().expect("CRC fixture has a tab");
        assert!(!tab.is_empty());
        assert!(
            self.enabled_plugin_tabs()
                .iter()
                .any(|(id, label)| id == CRC && label == &tab)
        );
        self.navigate(Page::Plugin(CRC.into()), cx);
        assert!(matches!(&self.page, Page::Plugin(id) if id == CRC));
        self.run_plugin(CRC, "crc16", cx);
    }

    pub(crate) fn plugin_smoke_done(&self) -> bool {
        if !self
            .plugins
            .entries
            .iter()
            .any(|p| p.id == CRC && p.enabled)
        {
            return true;
        }
        let Some(result) = self.plugins.outputs.get(CRC) else {
            return false;
        };
        assert!(result.as_ref().unwrap().contains("C5 CD"), "{result:?}");
        true
    }
}

impl Desktop {
    pub(crate) fn plugin_output_contains(&self, id: &str, needle: &str) -> bool {
        self.plugins
            .outputs
            .get(id)
            .is_some_and(|result| result.as_ref().is_ok_and(|output| output.contains(needle)))
    }

    pub(crate) fn start_extension_page_smoke(&mut self, cx: &mut Context<Self>) {
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|p| p.id == DEMO_EXTENSION && p.enabled)
            .cloned()
        else {
            return;
        };
        assert_eq!(plugin.tab.as_deref(), Some("扩展"));
        assert!(
            self.enabled_plugin_tabs()
                .iter()
                .any(|(id, label)| id == DEMO_EXTENSION && label == "扩展")
        );
        let order = crate::shell::nav_order_for(&self.plugins.entries);
        assert_eq!(order.first(), Some(&crate::shell::NavTarget::Terminal));
        let history_pos = order
            .iter()
            .position(|target| *target == crate::shell::NavTarget::History)
            .expect("history nav entry");
        let plugins_pos = order
            .iter()
            .position(|target| *target == crate::shell::NavTarget::Plugins)
            .expect("plugins nav entry");
        let demo_pos = order
            .iter()
            .position(|target| matches!(target, crate::shell::NavTarget::Plugin(id) if id == DEMO_EXTENSION))
            .expect("extension fixture nav entry");
        let enabled_tab_count = self.enabled_plugin_tabs().len();
        assert_eq!(history_pos, enabled_tab_count + 1);
        assert!(demo_pos > 0 && demo_pos < history_pos);
        assert!(history_pos < plugins_pos);

        let groups = super::group_commands(&plugin);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].title, "常用操作");
        assert!(groups[0].planned.is_empty());
        let status = plugin
            .commands
            .iter()
            .find(|command| command.id == "status")
            .expect("status command");
        assert_eq!(status.group.as_deref(), Some("常用操作"));
        assert!(status.serial);
        assert_eq!(status.timeout_secs, Some(30));
        let clear = plugin
            .commands
            .iter()
            .find(|command| command.id == "clear")
            .expect("clear command");
        assert!(
            clear
                .confirm
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
        );
        assert_eq!(clear.timeout_secs, Some(120));
        assert!(super::permission_labels(&plugin).contains(&"控制线 DTR/RTS"));

        self.navigate(Page::Plugin(DEMO_EXTENSION.into()), cx);
        assert!(matches!(&self.page, Page::Plugin(id) if id == DEMO_EXTENSION));
        assert!(
            !self
                .plugins
                .host
                .as_ref()
                .unwrap()
                .observing(DEMO_EXTENSION)
        );
        self.toggle_observer(DEMO_EXTENSION);
        assert!(self.plugins.error.is_none(), "{:?}", self.plugins.error);
        self.terminal_session()
            .unwrap()
            .write(b"BOOT: demo-device ready\n".to_vec())
            .unwrap();
    }

    pub(crate) fn extension_annotation_ready(&mut self, cx: &mut Context<Self>) -> bool {
        if !self
            .plugins
            .fields
            .keys()
            .any(|key| key.plugin == DEMO_EXTENSION && key.command == "write_sample")
        {
            return false;
        }
        let Some(seq) = self
            .events
            .iter()
            .find(|e| e.dir == Direction::Rx && self.annotation(e.seq, 0, e.bytes.len()).is_some())
            .map(|e| e.seq)
        else {
            return false;
        };
        assert!(self.plugins.tools.render(DEMO_EXTENSION).is_some());
        self.toggle_detail(seq, 0);
        self.navigate(Page::Terminal, cx);
        self.run_plugin(DEMO_EXTENSION, "status", cx);
        true
    }

    pub(crate) fn extension_smoke_done(&self) -> bool {
        let Some(result) = self.plugins.outputs.get(DEMO_EXTENSION) else {
            return false;
        };
        let output = result.as_ref().expect("extension status result");
        assert!(output.contains("[模拟] 状态已读取"), "{result:?}");
        let sections = self.plugins.tools.sections(DEMO_EXTENSION);
        let Some(info) = sections.iter().find(|section| section.title == "设备信息") else {
            return false;
        };
        assert!(
            info.rows
                .iter()
                .any(|[field, value]| field == "status" && value == "运行"),
            "{:?}",
            info.rows
        );
        assert!(self.plugins.tools.render(DEMO_EXTENSION).is_some());
        self.events
            .iter()
            .any(|e| e.owner.as_deref() == Some(DEMO_EXTENSION) && e.transaction.is_some())
    }

    pub(crate) fn start_clear_smoke(&mut self, cx: &mut Context<Self>) {
        self.navigate(Page::Plugin(DEMO_EXTENSION.into()), cx);
        assert!(matches!(&self.page, Page::Plugin(id) if id == DEMO_EXTENSION));
        self.request_plugin_command(DEMO_EXTENSION, "clear", cx);
        assert!(self.plugins.running().is_none());
        let pending = self
            .plugins
            .pending_confirm
            .as_ref()
            .expect("clear should wait for confirm");
        assert_eq!(pending.plugin, DEMO_EXTENSION);
        assert_eq!(pending.command, "clear");
        assert_eq!(pending.timeout_secs, Some(120));
        assert!(self.plugins.output.is_none());
        self.cancel_plugin_command();
        assert!(self.plugins.pending_confirm.is_none());
        assert!(self.plugins.running().is_none());
        assert!(self.plugins.output.is_none());

        self.request_plugin_command(DEMO_EXTENSION, "clear", cx);
        assert!(self.plugins.running().is_none());
        let pending = self
            .plugins
            .pending_confirm
            .as_ref()
            .expect("clear should wait for confirm again");
        assert_eq!(pending.command, "clear");
        self.confirm_plugin_command(cx);
        assert!(self.plugins.pending_confirm.is_none());
        assert_eq!(self.plugins.running(), Some(DEMO_EXTENSION));
    }

    pub(crate) fn start_write_smoke(&mut self, sample: &str, cx: &mut Context<Self>) {
        self.request_plugin_command(DEMO_EXTENSION, "write_sample", cx);
        assert!(self.plugins.pending_confirm.is_none());
        assert!(self.plugins.running().is_none());
        assert!(self.plugins.output.is_none());
        assert!(
            self.plugins
                .error
                .as_deref()
                .is_some_and(|error| error.contains("目标文件")),
            "{:?}",
            self.plugins.error
        );

        self.set_plugin_field_path(DEMO_EXTENSION, "write_sample", "target", sample);
        self.request_plugin_command(DEMO_EXTENSION, "write_sample", cx);
        assert!(self.plugins.error.is_none(), "{:?}", self.plugins.error);
        assert_eq!(self.plugins.running(), Some(DEMO_EXTENSION));
    }

    pub(crate) fn disable_smoke_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.edit_plugins(cx, move |host| host.set_enabled(&id, false));
    }

    pub(crate) fn remove_smoke_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.edit_plugins(cx, move |host| host.remove(&id));
    }

    pub(crate) fn check_extension_disconnected(&self) {
        assert!(self.plugins.tools.render(DEMO_EXTENSION).is_none());
        assert!(
            !self
                .plugins
                .output
                .as_ref()
                .is_some_and(|(id, _)| id == DEMO_EXTENSION)
        );
        assert!(
            !self
                .plugins
                .host
                .as_ref()
                .unwrap()
                .observing(DEMO_EXTENSION)
        );
        assert!(self.plugins.pending_confirm.is_none());
        if let Some(state) =
            self.plugins
                .fields
                .get(&FieldKey::new(DEMO_EXTENSION, "write_sample", "target"))
        {
            assert!(
                state.value.trim().is_empty(),
                "disconnect should reset field values, got {:?}",
                state.value
            );
        }
    }
}
