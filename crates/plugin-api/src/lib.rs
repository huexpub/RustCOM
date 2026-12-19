//! Versioned wire types shared by the desktop host and standalone tools.
mod serial;
use serde::{Deserialize, Serialize};
pub use serial::*;
use std::collections::HashSet;

/// Protocol used by the original offline tools.
pub const API: u32 = 1;
/// Highest supported plugin protocol: v2 observe/exchange, v3 control lines, v4 grouped UI and
/// long commands, v5 streaming reads, v6 transaction configuration.
pub const SERIAL_API: u32 = 6;
pub const MAX_LINE: usize = 64 * 1024;
pub const MAX_INPUT: usize = 8192;
/// Per-invocation safeguards for long operations. Commands declare their own total deadline.
/// 16384 exchanges covers a 4 MiB image even when every ROM reply arrives with a SLIP delimiter.
pub const MAX_EXCHANGES: u32 = 16_384;
/// v5 invocations declaring `serial.stream` may issue up to 262144 exchange/read operations.
pub const MAX_STREAM_OPS: u32 = 262_144;
/// Mutating configure messages per invocation. Queries only count toward MAX_STREAM_OPS.
/// Allows seven connection attempts with five input purges each plus normal baud switches.
pub const MAX_CONFIG_CHANGES: u32 = 256;
pub const MAX_READ: usize = 4096;
pub const MAX_EXCHANGE_MS: u64 = 240_000;
pub const MAX_TIMEOUT_SECS: u64 = 900;

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    #[default]
    Text,
    Hex,
    File,
    Folder,
}

/// Declarative parameter shown on a plugin's dedicated page. Values are sent as a JSON object `input`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub kind: FieldKind,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub placeholder: String,
}

/// Ordered section on the plugin page. Planned entries are shown as disabled roadmap items.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub title: String,
    #[serde(default)]
    pub hint: String,
    #[serde(default)]
    pub planned: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub serial: bool,
    #[serde(default)]
    pub demo_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default)]
    pub fields: Vec<Field>,
    /// UI requires explicit confirmation before invoking this command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// Total invocation deadline. Defaults to 45s for v6, otherwise 12s for serial and 5s for offline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_url: Option<String>,
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_min: u32,
    pub api_max: u32,
    pub entry: String,
    pub capabilities: Vec<String>,
    pub commands: Vec<Command>,
    /// Ordered page sections. Commands with `group` must reference a declared title.
    #[serde(default)]
    pub groups: Vec<Group>,
    /// Short label for the dedicated left navigation page. Derived from the name if omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(
        default,
        deserialize_with = "serial::optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub serial_extensions: Option<SerialExtensions>,
}

fn identifier(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b".-_".contains(&c))
}
fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 64 && !s.chars().any(char::is_control)
}
fn text_ok(s: &str, max: usize) -> bool {
    s.chars().count() <= max && !s.chars().any(char::is_control)
}
impl Manifest {
    pub fn tab_label(&self) -> String {
        if let Some(tab) = &self.tab {
            return tab.clone();
        }
        let first = self
            .name
            .split(|c: char| c.is_whitespace() || c == '·' || c == '/')
            .next()
            .unwrap_or(&self.id);
        let short: String = first.chars().take(8).collect();
        if short.is_empty() {
            self.id.clone()
        } else {
            short
        }
    }
    pub fn protocol(&self) -> u32 {
        self.api_max.min(SERIAL_API)
    }
    pub fn allows(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
    pub fn validate(&self) -> Result<(), String> {
        if let Some(value) = &self.update_url {
            let url = url::Url::parse(value).map_err(|_| "更新地址无效")?;
            if value.len() > 2048
                || url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
                || value.chars().any(char::is_whitespace)
            {
                return Err("更新地址必须为不含凭据和片段的 HTTPS URL".into());
            }
        }
        if self.schema != 1 || self.api_min > self.protocol() || self.protocol() < API {
            return Err("插件清单或 API 版本不兼容".into());
        }
        if !identifier(&self.id)
            || !label(&self.name)
            || semver::Version::parse(&self.version).is_err()
            || self
                .tab
                .as_deref()
                .is_some_and(|s| !label(s) || s.trim().chars().count() > 12)
        {
            return Err("无效的插件 ID、名称、tab 或版本".into());
        }
        // v1 permits only a single package-local executable, never a shell command.
        if !identifier(&self.entry) || !self.entry.ends_with(".exe") {
            return Err("入口必须是插件目录下的 .exe 文件名（小写英文）".into());
        }
        let mut caps = HashSet::new();
        if !self.capabilities.iter().all(|c| {
            caps.insert(c)
                && match c.as_str() {
                    "command" => true,
                    "serial.observe" | "serial.exchange" => self.protocol() >= 2,
                    "serial.control" => self.protocol() >= 3,
                    "serial.flash" => self.protocol() >= 4,
                    "serial.stream" => self.protocol() >= 5,
                    "serial.configure" => {
                        self.protocol() >= 6
                            && self.allows("serial.stream")
                            && self.allows("serial.control")
                    }
                    _ => false,
                }
        }) || self.allows("command") == self.commands.is_empty()
            || (self.commands.is_empty() && !self.allows("serial.observe"))
            || self.allows("serial.exchange") != self.commands.iter().any(|c| c.serial)
            || (self.allows("serial.control") && !self.allows("serial.exchange"))
            || (self.allows("serial.flash") && !self.allows("serial.exchange"))
            || (self.allows("serial.stream") && !self.allows("serial.exchange"))
            || self.commands.iter().any(|c| c.demo_only && !c.serial)
        {
            return Err("插件能力与命令或协议版本不匹配".into());
        }
        let mut ids = HashSet::new();
        let groups_valid = self.groups.len() <= 8
            && self.groups.iter().all(|group| {
                label(&group.title)
                    && group.title.trim().chars().count() <= 32
                    && text_ok(&group.hint, 256)
                    && group.planned.len() <= 12
                    && group
                        .planned
                        .iter()
                        .all(|item| label(item) && item.trim().chars().count() <= 64)
            })
            && self
                .groups
                .iter()
                .enumerate()
                .all(|(i, a)| self.groups[..i].iter().all(|b| b.title != a.title));
        let commands_valid = self.commands.len() <= 16
            && self.commands.iter().all(|c| {
                identifier(&c.id)
                    && label(&c.title)
                    && ids.insert(&c.id)
                    && c.fields.len() <= 6
                    && c.fields.iter().all(|field| {
                        identifier(&field.id)
                            && label(&field.label)
                            && text_ok(&field.default, 512)
                            && text_ok(&field.placeholder, 512)
                    })
                    && c.fields
                        .iter()
                        .enumerate()
                        .all(|(i, f)| c.fields[..i].iter().all(|g| g.id != f.id))
                    && c.confirm
                        .as_deref()
                        .is_none_or(|s| !s.trim().is_empty() && text_ok(s, 256))
                    && c.timeout_secs
                        .is_none_or(|t| (1..=MAX_TIMEOUT_SECS).contains(&t))
                    && c.group.as_deref().is_none_or(|g| {
                        !g.trim().is_empty() && label(g) && self.groups.iter().any(|x| x.title == g)
                    })
            });
        if !groups_valid || !commands_valid {
            return Err("命令分组、输入字段或期限无效，或 ID 重复".into());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Hello {
        api: u32,
        plugin: String,
    },
    Bind {
        generation: u64,
        demo: bool,
        /// Only serialized for protocol v3+. Lets plugins choose device reset timing.
        #[serde(default, skip_serializing_if = "is_false")]
        usb_jtag: bool,
    },
    Events {
        id: u64,
        skipped: u64,
        events: Vec<WireEvent>,
    },
    /// Acknowledgement of a transaction-scoped DTR/RTS change.
    LineState {
        id: u64,
        dtr: bool,
        rts: bool,
    },
    /// v6: unread bytes after applying the requested changes.
    Configured {
        id: u64,
        waiting: usize,
    },
    Received {
        id: u64,
        hex: String,
    },
    Invoke {
        id: u64,
        command: String,
        input: String,
    },
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Ready {
        api: u32,
        plugin: String,
    },
    View {
        id: u64,
        panel: Panel,
    },
    Exchange {
        id: u64,
        tx: String,
        until: String,
        timeout_ms: u64,
    },
    /// v5: read a bounded raw chunk without a delimiter. An empty `received` reply means timeout.
    Read {
        id: u64,
        max_bytes: usize,
        timeout_ms: u64,
    },
    /// v6: apply baud first, then purge. Omit both to query unread bytes.
    Configure {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        baud: Option<u32>,
        #[serde(default)]
        purge: bool,
    },
    /// Request a DTR and/or RTS change. Requires the `serial.control` capability.
    Lines {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dtr: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rts: Option<bool>,
    },
    Result {
        id: u64,
        output: String,
    },
    Error {
        id: u64,
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireEvent {
    pub seq: u64,
    pub us: u64,
    pub rx: bool,
    pub hex: String,
}

/// Inclusive event numbers, half-open byte offsets within the endpoint events.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub first: u64,
    pub last: u64,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Panel {
    pub title: String,
    pub rows: Vec<[String; 2]>,
    pub logs: Vec<String>,
    pub notes: Vec<Note>,
}
impl Panel {
    pub fn validate(&self) -> Result<(), String> {
        if self.title.len() > 256
            || self.rows.len() > 32
            || self.logs.len() > 32
            || self.notes.len() > 64
            || self
                .rows
                .iter()
                .flatten()
                .chain(&self.logs)
                .any(|s| s.len() > 512)
            || self.notes.iter().any(|n| {
                n.text.len() > 512
                    || n.first > n.last
                    || (n.first == n.last && n.start >= n.end)
                    || n.start >= 4096
                    || n.end == 0
                    || n.end > 4096
            })
        {
            return Err("插件面板内容或字节范围无效".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(api: (u32, u32), capabilities: &[&str], serial_command: bool) -> Manifest {
        Manifest {
            update_url: None,
            schema: 1,
            id: "test.mod".into(),
            name: "Test".into(),
            version: "1.0.0".into(),
            api_min: api.0,
            api_max: api.1,
            entry: "test.exe".into(),
            capabilities: capabilities.iter().map(|s| s.to_string()).collect(),
            commands: vec![Command {
                id: "check".into(),
                title: "Check".into(),
                serial: serial_command,
                demo_only: false,
                group: None,
                fields: vec![],
                confirm: None,
                timeout_secs: None,
            }],
            groups: vec![],
            serial_extensions: None,
            tab: Some("测试".into()),
        }
    }

    #[test]
    fn v3_control_capability_is_manifest_checked() {
        assert!(
            manifest(
                (3, 3),
                &["command", "serial.exchange", "serial.control"],
                true
            )
            .validate()
            .is_ok()
        );
        assert!(
            manifest((2, 2), &["command", "serial.control"], true)
                .validate()
                .is_err()
        );
        assert!(
            manifest((3, 3), &["command", "serial.control"], false)
                .validate()
                .is_err()
        );
        assert!(manifest((1, 1), &["command"], false).validate().is_ok());
    }

    #[test]
    fn v4_grouped_ui_fields_timeout_and_flash_capability_are_validated() {
        let mut m = manifest(
            (4, 4),
            &["command", "serial.exchange", "serial.flash"],
            true,
        );
        m.groups = vec![Group {
            title: "常用操作".into(),
            hint: "提示与规划项".into(),
            planned: vec!["读取版本".into()],
        }];
        m.commands[0].group = Some("常用操作".into());
        m.commands[0].fields = vec![Field {
            id: "address".into(),
            label: "地址".into(),
            kind: FieldKind::Hex,
            default: "0x10000".into(),
            placeholder: "0x10000".into(),
        }];
        m.commands[0].confirm = Some("将写入设备".into());
        m.commands[0].timeout_secs = Some(600);
        assert!(m.validate().is_ok());
        let mut wrong = m.clone();
        wrong.commands[0].group = Some("未声明分组".into());
        assert!(wrong.validate().is_err());
        let mut wrong = m.clone();
        wrong.commands[0].timeout_secs = Some(901);
        assert!(wrong.validate().is_err());
        let mut wrong = m.clone();
        wrong.commands.push(m.commands[0].clone());
        assert!(wrong.validate().is_err());
        let wrong = manifest(
            (3, 3),
            &["command", "serial.exchange", "serial.flash"],
            true,
        );
        assert!(wrong.validate().is_err());
        let wrong = manifest((4, 4), &["command", "serial.flash"], false);
        assert!(wrong.validate().is_err());
    }

    #[test]
    fn configure_requires_v6_stream_and_control() {
        let caps = [
            "command",
            "serial.exchange",
            "serial.control",
            "serial.stream",
            "serial.configure",
        ];
        assert!(manifest((5, 6), &caps, true).validate().is_ok());
        assert!(manifest((5, 5), &caps, true).validate().is_err());
        for missing in ["serial.stream", "serial.control", "serial.exchange"] {
            let mut m = manifest((6, 6), &caps, true);
            m.capabilities.retain(|c| c != missing);
            assert!(m.validate().is_err());
        }
        assert!(matches!(
            serde_json::from_str::<Response>(r#"{"type":"configure","id":7}"#).unwrap(),
            Response::Configure {
                id: 7,
                baud: None,
                purge: false
            }
        ));
        assert_eq!(
            serde_json::to_string(&Request::Configured { id: 7, waiting: 42 }).unwrap(),
            r#"{"type":"configured","id":7,"waiting":42}"#
        );
    }

    #[test]
    fn v5_stream_requires_negotiated_capability() {
        let mut m = manifest(
            (5, 5),
            &["command", "serial.exchange", "serial.stream"],
            true,
        );
        assert!(m.validate().is_ok());
        assert!(
            manifest((5, 5), &["command", "serial.exchange"], true)
                .validate()
                .is_ok()
        );
        let wrong = manifest(
            (5, 5),
            &["command", "serial.exchange", "serial.stream"],
            false,
        );
        assert!(wrong.validate().is_err());
        let mut wrong = m.clone();
        wrong.api_min = 4;
        wrong.api_max = 4;
        assert!(wrong.validate().is_err());
        m.api_min = 4;
        assert!(m.validate().is_ok());
        let read = serde_json::to_string(&Response::Read {
            id: 3,
            max_bytes: 4096,
            timeout_ms: 250,
        })
        .unwrap();
        assert_eq!(
            read,
            r#"{"type":"read","id":3,"max_bytes":4096,"timeout_ms":250}"#
        );
    }

    #[test]
    fn legacy_manifest_defaults_and_wire_bind_are_compatible() {
        let old: Manifest = serde_json::from_str(
            r#"{"schema":1,"id":"test.old","name":"Old tool","version":"1.0.0","api_min":2,"api_max":2,"entry":"old.exe","capabilities":["command","serial.exchange"],"commands":[{"id":"x","title":"X","serial":true}]}"#,
        )
        .unwrap();
        assert_eq!(old.protocol(), 2);
        assert_eq!(old.tab_label(), "Old");
        assert!(old.validate().is_ok());
        let bind = serde_json::to_string(&Request::Bind {
            generation: 1,
            demo: true,
            usb_jtag: false,
        })
        .unwrap();
        assert!(!bind.contains("usb_jtag"));
        let line = serde_json::to_string(&Response::Lines {
            id: 1,
            dtr: Some(true),
            rts: None,
        })
        .unwrap();
        assert!(line.contains("\"type\":\"lines\"") && !line.contains("rts"));
    }
}
