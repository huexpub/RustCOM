//! Versioned wire types shared by the desktop host and standalone tools.
mod serial;
use serde::{Deserialize, Serialize};
mod ui;
pub use serial::*;
pub use ui::*;
use std::collections::HashSet;

/// Protocol used by the original offline tools.
pub const API: u32 = 1;
/// Highest supported plugin protocol: v2 observe/exchange, v3 control lines, v4 grouped UI and
/// long commands, v5 streaming reads, v6 transaction configuration, v7 declarative UI schema,
/// v8 server-described serial extension pages and preview/execute execution.
pub const SERIAL_API: u32 = 8;
pub const MAX_LINE: usize = 64 * 1024;
/// Plugin manifests can carry bounded declarative UI schemas; package metadata uses the same bound.
pub const MAX_MANIFEST: usize = 256 * 1024;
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
fn is_true(value: &bool) -> bool {
    *value
}
fn default_true() -> bool {
    true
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiPresentation {
    #[serde(rename = "schema")]
    Schema,
    #[serde(rename = "embedded_window")]
    EmbeddedWindow,
}

impl Default for UiPresentation {
    fn default() -> Self {
        Self::Schema
    }
}

fn is_schema(value: &UiPresentation) -> bool {
    matches!(value, UiPresentation::Schema)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingKind {
    Bool,
    Int,
    Select,
    String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingOption {
    pub value: String,
    pub label: String,
}

/// Declarative global setting exposed by a plugin in RustCOM's Global Settings page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingSpec {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub kind: SettingKind,
    #[serde(default)]
    pub default: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SettingOption>,
}

/// Optional MCP tool exposed by a plugin when enabled.
/// Write tools (`read_only: false`) are further gated by RustCOM's global write permission switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpToolSpec {
    pub name: String,
    pub description: String,
    pub command: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_url: Option<String>,
    /// Optional read-only access token for private GitHub/Gitea release checks & downloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_token: Option<String>,
    pub schema: u32,
    pub id: String,
    pub name: String,
    /// Optional short feature summary shown in the extension header before activation.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Optional short display name for navigation/extension labels (up to 12 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    /// Optional SVG icon name used for navigation tabs, extension tabs and toolbar slots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Optional inline SVG markup bundled directly by the plugin (takes priority over `icon`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_svg: Option<String>,
    pub version: String,
    pub api_min: u32,
    pub api_max: u32,
    pub entry: String,
    pub capabilities: Vec<String>,
    /// Optional host-routed utility services provided by this plugin (e.g. `"tts.speak"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
    /// Optional right-rail inspector tools supported by this plugin's dedicated tab
    /// (e.g. `"notice"`, `"search"`, `"bookmark"`, `"highlight"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inspector: Vec<String>,
    /// Optional declarative global settings rendered and persisted by RustCOM's Global Settings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<SettingSpec>,
    /// Optional tab title shown in Global Settings when `settings` is non-empty (up to 16 chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_title: Option<String>,
    /// Optional MCP tools exposed by this plugin through RustCOM's built-in MCP server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<McpToolSpec>,
    pub commands: Vec<Command>,
    /// Ordered page sections. Commands with `group` must reference a declared title.
    #[serde(default)]
    pub groups: Vec<Group>,
    /// Short label for the plugin's dedicated navigation page. Omitting `tab`
    /// creates no own page, which is used by extension-only plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(
        default,
        deserialize_with = "serial::optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub serial_extensions: Option<SerialExtensions>,
    /// Selects whether RustCOM renders the plugin schema or embeds a plugin-owned native window.
    #[serde(default, skip_serializing_if = "is_schema")]
    pub ui_presentation: UiPresentation,
    /// Versioned declarative UI contributions: tabs, sidebars, toolbar and floating actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contributes: Option<UiContributions>,
    /// Single-page declarative UI schema used when `contributes` is omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<UiDocument>,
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
fn icon_name(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
}
fn valid_icon_svg(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("<svg") || !lower.ends_with("</svg>") {
        return false;
    }
    let sanitized = lower.replace("http://www.w3.org/2000/svg", "");
    for forbidden in [
        "<script",
        "<foreignobject",
        "<iframe",
        "<object",
        "<embed",
        "<image",
        "javascript:",
        "http://",
        "https://",
        "xlink:href",
        "href=",
        "data:",
    ] {
        if sanitized.contains(forbidden) {
            return false;
        }
    }
    // Reject inline event handler attributes such as `onload=` or `onclick=`.
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i].is_ascii_whitespace() && &bytes[i + 1..i + 3] == b"on" {
            let mut j = i + 3;
            let start = j;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j > start && j < bytes.len() && bytes[j] == b'=' {
                return false;
            }
        }
        i += 1;
    }
    true
}
pub fn valid_version(value: &str) -> bool {
    if semver::Version::parse(value).is_ok() {
        return true;
    }
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

impl Manifest {
    pub fn tab_label(&self) -> Option<&str> {
        self.tab.as_deref()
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
        if let Some(token) = &self.update_token {
            if token.is_empty()
                || token.len() > 256
                || token.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err("update_token 必须为 1..=256 个非空白可见字符".into());
            }
            if self.update_url.is_none() {
                return Err("声明 update_token 时必须同时声明 update_url".into());
            }
        }
        if self.schema != 1 || self.api_min > self.protocol() || self.protocol() < API {
            return Err("插件清单或 API 版本不兼容".into());
        }
        if !identifier(&self.id)
            || !label(&self.name)
            || !valid_version(&self.version)
            || !text_ok(&self.description, 256)
            || self.icon.as_deref().is_some_and(|icon| !icon_name(icon))
            || self
                .icon_svg
                .as_deref()
                .is_some_and(|svg| !valid_icon_svg(svg))
            || self
                .short_name
                .as_deref()
                .is_some_and(|s| !label(s) || s.trim().chars().count() > 12)
            || self
                .tab
                .as_deref()
                .is_some_and(|s| !label(s) || s.trim().chars().count() > 12)
            || self
                .settings_title
                .as_deref()
                .is_some_and(|s| !label(s) || s.trim().chars().count() > 16)
        {
            return Err("无效的插件 ID、名称、短名称、图标、tab 或版本".into());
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
                    "ui" => self.protocol() >= 7,
                    "ui.runtime" => self.protocol() >= 7 && self.allows("ui"),
                    "ui.embedded" => self.protocol() >= 7 && self.allows("ui"),
                    "logfs" => true,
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
        if !self.services.is_empty() {
            let mut seen = HashSet::new();
            for service in &self.services {
                if !seen.insert(service) {
                    return Err("插件服务声明重复".into());
                }
                match service.as_str() {
                    "tts.speak" => {
                        if !self.commands.iter().any(|c| c.id == "speak" && !c.serial) {
                            return Err("声明 tts.speak 服务必须提供非串口命令 speak".into());
                        }
                    }
                    _ => return Err(format!("不支持的插件服务声明: {service}")),
                }
            }
        }
        if !self.inspector.is_empty() {
            if self.tab.is_none() {
                return Err("未声明独立 tab 的插件不能声明 inspector 右栏能力".into());
            }
            if self.inspector.len() > 8 {
                return Err("inspector 右栏能力声明过多".into());
            }
            let mut seen = HashSet::new();
            for tool in &self.inspector {
                if !seen.insert(tool) {
                    return Err("inspector 右栏能力声明重复".into());
                }
                match tool.as_str() {
                    "notice" | "search" | "bookmark" | "highlight" | "extensions" | "runtime" => {}
                    _ => return Err(format!("不支持的 inspector 右栏能力: {tool}")),
                }
            }
        }
        if !self.settings.is_empty() {
            if self.settings.len() > 24 {
                return Err("全局设置项过多（最多 24 项）".into());
            }
            let mut seen_settings = HashSet::new();
            for spec in &self.settings {
                if !identifier(&spec.id)
                    || !seen_settings.insert(&spec.id)
                    || !label(&spec.label)
                    || !text_ok(&spec.description, 256)
                    || !text_ok(&spec.default, 512)
                {
                    return Err("全局设置项 ID、标签、说明或默认值无效，或 ID 重复".into());
                }
                match spec.kind {
                    SettingKind::Bool => {
                        if !matches!(spec.default.as_str(), "true" | "false") {
                            return Err("布尔型全局设置默认值必须为 true 或 false".into());
                        }
                    }
                    SettingKind::Int => {
                        let Ok(val) = spec.default.parse::<i64>() else {
                            return Err("整数型全局设置默认值必须为有效整数".into());
                        };
                        if let (Some(lo), Some(hi)) = (spec.min, spec.max)
                            && lo > hi
                        {
                            return Err("整数型全局设置 min 不能大于 max".into());
                        }
                        if spec.min.is_some_and(|lo| val < lo)
                            || spec.max.is_some_and(|hi| val > hi)
                        {
                            return Err("整数型全局设置默认值超出 min..=max 范围".into());
                        }
                    }
                    SettingKind::Select => {
                        if spec.options.is_empty() || spec.options.len() > 32 {
                            return Err("下拉型全局设置必须提供 1..=32 个选项".into());
                        }
                        let mut seen_opt = HashSet::new();
                        for opt in &spec.options {
                            if opt.value.trim().is_empty()
                                || !text_ok(&opt.value, 64)
                                || !label(&opt.label)
                                || !seen_opt.insert(&opt.value)
                            {
                                return Err("下拉型全局设置选项值或标签无效，或值重复".into());
                            }
                        }
                        if !spec.options.iter().any(|opt| opt.value == spec.default) {
                            return Err("下拉型全局设置默认值必须命中 options 之一".into());
                        }
                    }
                    SettingKind::String => {}
                }
            }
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
        if !self.mcp.is_empty() {
            if self.mcp.len() > 16 {
                return Err("插件 MCP 工具声明过多（最多 16 项）".into());
            }
            let mut seen_mcp = HashSet::new();
            for tool in &self.mcp {
                if !identifier(&tool.name)
                    || !seen_mcp.insert(&tool.name)
                    || tool.description.trim().is_empty()
                    || !text_ok(&tool.description, 256)
                {
                    return Err("插件 MCP 工具名称或描述无效，或名称重复".into());
                }
                if !self.commands.iter().any(|c| c.id == tool.command) {
                    return Err(format!(
                        "插件 MCP 工具 {} 引用的命令 {} 未在 commands 中声明",
                        tool.name, tool.command
                    ));
                }
                if let Some(schema) = &tool.input_schema {
                    if !schema.is_object()
                        || serde_json::to_string(schema)
                            .map(|s| s.len() > 8192)
                            .unwrap_or(true)
                    {
                        return Err("插件 MCP 工具 input_schema 必须为不超过 8192 字节的 JSON 对象".into());
                    }
                }
            }
        }
        let embedded = matches!(self.ui_presentation, UiPresentation::EmbeddedWindow);
        let has_ui = self.ui.is_some() || self.contributes.is_some();
        if has_ui && !self.allows("ui") {
            return Err("声明了 UI 清单但未申请 ui 能力".into());
        }
        if embedded && !self.allows("ui.embedded") {
            return Err("嵌入式 UI 必须申请 ui.embedded 能力".into());
        }
        if embedded && has_ui {
            return Err("嵌入式窗口模式由插件自有窗口呈现，不能再声明 ui 或 contributes".into());
        }
        if self.ui.is_some() && self.contributes.is_some() {
            return Err("顶层 ui 与 contributes 不能同时声明".into());
        }
        let ui_ctx = UiValidationContext {
            commands: &self.commands,
            runtime: self.allows("ui.runtime"),
        };
        if let Some(doc) = &self.ui {
            doc.validate(ui_ctx)?;
        }
        if let Some(contributions) = &self.contributes {
            if contributions.tabs.is_empty() {
                return Err("contributes 至少需要声明一个 tab".into());
            }
            contributions.validate(ui_ctx)?;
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
    /// v7: initialize a persistent runtime UI worker (requires `ui.runtime`).
    UiInit {
        id: u64,
        session: u64,
    },
    /// v7 embedded UI: initialize a plugin-owned window (requires `ui.embedded`).
    UiWindowInit {
        id: u64,
        session: u64,
    },
    /// v7 embedded UI: set the host-client rectangle reserved for the plugin window.
    UiRect {
        id: u64,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    /// v7 embedded UI: toggle the embedded plugin window visibility.
    UiVisible {
        id: u64,
        visible: bool,
    },
    /// v7 embedded UI: deliver the result of a host command requested by the plugin UI.
    UiCommandResult {
        id: u64,
        request: u64,
        ok: bool,
        output: String,
    },
    /// v7 embedded UI: push host-maintained capability state such as serial connection status.
    UiHostState {
        id: u64,
        state: UiHostState,
    },
    /// v7 embedded UI: deliver the result of a host action requested by the plugin UI.
    UiHostResult {
        id: u64,
        request: u64,
        ok: bool,
        message: String,
    },
    /// v7 embedded UI: push one bounded panel emitted by a command or observer process.
    UiPanel {
        id: u64,
        panel: Panel,
    },
    /// v7: deliver one component event to a runtime UI worker.
    UiEvent {
        id: u64,
        component: String,
        event: String,
        #[serde(default)]
        value: String,
    },
    /// Unified right-rail search query forwarded to an embedded plugin UI.
    UiSearch {
        id: u64,
        request: u64,
        query: String,
        #[serde(default)]
        regex: bool,
        #[serde(default)]
        case_sensitive: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<bool>,
    },
    /// Unified right-rail navigation request (from a bookmark or search hit).
    UiNavigate {
        id: u64,
        target: String,
    },
    /// Host single-focus arbiter notification (`focused: false` instructs the plugin to blur its inputs).
    UiFocus {
        id: u64,
        focused: bool,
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
        /// Optional inter-byte quiet window. When set, the host accumulates raw
        /// bytes until this interval elapses after the latest byte.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quiet_ms: Option<u64>,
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
    /// v7: register or replace the declarative schema for a manifest-declared tab/sidebar id.
    UiUpdate {
        id: u64,
        registration: String,
        schema: UiDocument,
    },
    /// v7 embedded UI: register the plugin-owned native window handle.
    UiWindow {
        id: u64,
        handle: u64,
    },
    /// v7 embedded UI: ask the host to invoke a declared plugin command.
    UiCommand {
        request: u64,
        command: String,
        input: String,
    },
    /// v7 embedded UI: ask the host to apply a host-owned capability action.
    UiHostAction {
        request: u64,
        action: UiHostAction,
    },
    /// Reply to `Request::UiSearch` with bounded matching hits.
    UiSearchResult {
        request: u64,
        total: usize,
        #[serde(default)]
        hits: Vec<UiSearchHit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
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
            update_token: None,
            schema: 1,
            id: "test.mod".into(),
            name: "Test".into(),
            description: String::new(),
            short_name: None,
            icon: None,
            icon_svg: None,
            version: "1.0.0".into(),
            api_min: api.0,
            api_max: api.1,
            entry: "test.exe".into(),
            capabilities: capabilities.iter().map(|s| s.to_string()).collect(),
            services: vec![],
            inspector: vec![],
            settings: vec![],
            settings_title: None,
            mcp: vec![],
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
            ui_presentation: UiPresentation::Schema,
            contributes: None,
            ui: None,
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
    fn manifest_icon_and_short_name_are_validated() {
        let mut m = manifest((8, 8), &["command"], false);
        m.short_name = Some("TTS".into());
        m.icon = Some("voice".into());
        assert!(m.validate().is_ok());
        m.icon_svg = Some(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/></svg>"#.into());
        assert!(m.validate().is_ok());
        m.icon_svg = Some(r#"<svg xmlns="http://evil.example/svg"></svg>"#.into());
        assert!(m.validate().is_err());
        m.icon_svg = Some(r#"<svg viewBox="0 0 24 24" onload="alert(1)"></svg>"#.into());
        assert!(m.validate().is_err());
        m.icon_svg = Some(r#"<svg><script>x</script></svg>"#.into());
        assert!(m.validate().is_err());
        m.icon_svg = None;
        m.icon = Some("Bad Icon".into());
        assert!(m.validate().is_err());
        m.icon = Some("voice".into());
        m.short_name = Some("超过十二个字符的短名称测试".into());
        assert!(m.validate().is_err());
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
            quiet_ms: None,
        })
        .unwrap();
        assert_eq!(
            read,
            r#"{"type":"read","id":3,"max_bytes":4096,"timeout_ms":250}"#
        );
    }

    #[test]
    fn v7_ui_contributions_require_ui_capability_and_valid_schema() {
        let mut m = manifest((7, 7), &["command", "ui"], false);
        let doc = UiDocument {
            version: UI_SCHEMA_VERSION,
            root: UiNode::Stack {
                children: vec![
                    UiNode::HostSlot {
                        slot: UiSlot::Connection,
                        title: String::new(),
                    },
                    UiNode::Button {
                        id: "check".into(),
                        label: "Check".into(),
                        icon: None,
                        tone: UiTone::Neutral,
                        action: UiAction::Command {
                            command: "check".into(),
                            input: None,
                        },
                    },
                ],
            },
        };
        m.contributes = Some(UiContributions {
            tabs: vec![UiTabContribution {
                id: "main".into(),
                title: "Main".into(),
                icon: None,
                ui: doc.clone(),
            }],
            ..UiContributions::default()
        });
        assert!(m.validate().is_ok());

        let mut missing = m.clone();
        missing.capabilities.retain(|c| c != "ui");
        assert!(missing.validate().is_err());

        let impossible = manifest((6, 6), &["command", "ui"], false);
        assert!(impossible.validate().is_err());

        let mut runtime = manifest((7, 7), &["command", "ui", "ui.runtime"], false);
        runtime.ui = Some(UiDocument {
            version: UI_SCHEMA_VERSION,
            root: UiNode::Button {
                id: "emit".into(),
                label: "Emit".into(),
                icon: None,
                tone: UiTone::Neutral,
                action: UiAction::Event {
                    event: "refresh".into(),
                    payload: "x".into(),
                },
            },
        });
        assert!(runtime.validate().is_ok());
    }

    #[test]
    fn v7_embedded_window_requires_capabilities_and_forbids_schema_docs() {
        let mut embedded = manifest((7, 7), &["command", "ui", "ui.embedded"], false);
        embedded.ui_presentation = UiPresentation::EmbeddedWindow;
        assert!(embedded.validate().is_ok());

        let mut missing = embedded.clone();
        missing.capabilities.retain(|c| c != "ui.embedded");
        assert!(missing.validate().is_err());

        let mut missing_ui = embedded.clone();
        missing_ui.capabilities.retain(|c| c != "ui");
        assert!(missing_ui.validate().is_err());

        let mut old_protocol = embedded.clone();
        old_protocol.api_min = 6;
        old_protocol.api_max = 6;
        assert!(old_protocol.validate().is_err());

        let mut with_schema = embedded.clone();
        with_schema.ui = Some(UiDocument {
            version: UI_SCHEMA_VERSION,
            root: UiNode::Stack { children: vec![] },
        });
        assert!(with_schema.validate().is_err());

        let mut with_contributions = embedded.clone();
        with_contributions.contributes = Some(UiContributions {
            tabs: vec![UiTabContribution {
                id: "main".into(),
                title: "Main".into(),
                icon: None,
                ui: UiDocument {
                    version: UI_SCHEMA_VERSION,
                    root: UiNode::Stack { children: vec![] },
                },
            }],
            ..UiContributions::default()
        });
        assert!(with_contributions.validate().is_err());
    }

    #[test]
    fn v7_embedded_host_messages_roundtrip() {
        let state = UiHostState {
            theme: UiThemeMode::Dark,
            accent: None,
            connection: Some(UiConnectionState {
                connected: true,
                status: "已连接".into(),
                tone: UiTone::Success,
                port: "COM3".into(),
                label: "COM3".into(),
                baud: 115200,
                data_bits: UiDataBits::Eight,
                parity: UiParity::None,
                stop_bits: UiStopBits::One,
                flow_control: UiFlowControl::None,
                follow: true,
                leased: false,
                demo: false,
                generation: 9,
                observing: true,
                can_observe: true,
                running: false,
                can_control: true,
                shared_note: Some("与 串口页 共享该端口的同一会话与调度".into()),
                options: vec![UiPortOption {
                    port: "COM3".into(),
                    label: "COM3".into(),
                    demo: false,
                    selected: false,
                }],
                custom_bauds: vec![250_000],
            }),
            highlights: vec![],
            settings: std::collections::BTreeMap::new(),
        };
        let request = Request::UiHostState { id: 4, state };
        let line = serde_json::to_string(&request).unwrap();
        assert!(matches!(
            serde_json::from_str::<Request>(&line).unwrap(),
            Request::UiHostState { id: 4, .. }
        ));
        let action = serde_json::to_string(&Response::UiHostAction {
            request: 5,
            action: UiHostAction::SelectPort { port: Some("COM3".into()) },
        })
        .unwrap();
        assert!(action.contains(r#""type":"ui_host_action""#));
        assert!(action.contains(r#""type":"select_port""#));
        let follow = serde_json::to_string(&UiHostAction::SelectPort { port: None }).unwrap();
        assert_eq!(follow, r#"{"type":"select_port"}"#);
        let configure = serde_json::to_string(&UiHostAction::ConfigurePort {
            port: "COM3".into(),
            baud: 9600,
            data_bits: UiDataBits::Seven,
            parity: UiParity::Even,
            stop_bits: UiStopBits::Two,
            flow_control: UiFlowControl::Hardware,
            open: true,
        })
        .unwrap();
        assert!(configure.contains(r#""type":"configure_port""#));
        assert!(configure.contains(r#""data_bits":"seven""#));
        assert!(configure.contains(r#""flow_control":"hardware""#));
        let closed = serde_json::to_string(&UiHostAction::ClosePort).unwrap();
        assert_eq!(closed, r#"{"type":"close_port"}"#);
        let notify = serde_json::to_string(&UiHostAction::Notify {
            message: "完成".into(),
            tone: UiTone::Success,
            speak: Some("烧录成功".into()),
        })
        .unwrap();
        assert!(notify.contains(r#""type":"notify""#));
        assert!(notify.contains(r#""speak":"烧录成功""#));
        assert!(matches!(
            serde_json::from_str::<UiHostAction>(&notify).unwrap(),
            UiHostAction::Notify { message, tone: UiTone::Success, speak }
                if message == "完成" && speak.as_deref() == Some("烧录成功")
        ));
    }

    #[test]
    fn legacy_manifest_defaults_and_wire_bind_are_compatible() {
        let old: Manifest = serde_json::from_str(
            r#"{"schema":1,"id":"test.old","name":"Old tool","version":"1.0.0","api_min":2,"api_max":2,"entry":"old.exe","capabilities":["command","serial.exchange"],"commands":[{"id":"x","title":"X","serial":true}]}"#,
        )
        .unwrap();
        assert_eq!(old.protocol(), 2);
        assert_eq!(old.tab_label(), None);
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

    #[test]
    fn logfs_capability_and_host_actions_round_trip() {
        let manifest: Manifest = serde_json::from_str(
            r#"{"schema":1,"id":"test.logfs","name":"LogFS Tool","version":"1.0.0","api_min":7,"api_max":8,"entry":"tool.exe","capabilities":["command","logfs"],"commands":[{"id":"ping","title":"Ping"}]}"#,
        )
        .unwrap();
        assert!(manifest.validate().is_ok());
        assert!(manifest.allows("logfs"));

        let start = serde_json::to_string(&UiHostAction::LogStart {
            session: "rx".into(),
            ext: Some("jsonl".into()),
        })
        .unwrap();
        assert!(start.contains(r#""type":"log_start""#));
        assert!(matches!(
            serde_json::from_str::<UiHostAction>(&start).unwrap(),
            UiHostAction::LogStart { session, ext }
                if session == "rx" && ext.as_deref() == Some("jsonl")
        ));

        let write = serde_json::to_string(&UiHostAction::LogWrite {
            session: "rx".into(),
            content: "hello\n".into(),
        })
        .unwrap();
        assert!(write.contains(r#""type":"log_write""#));
        assert!(matches!(
            serde_json::from_str::<UiHostAction>(&write).unwrap(),
            UiHostAction::LogWrite { session, content }
                if session == "rx" && content == "hello\n"
        ));

        let stop = serde_json::to_string(&UiHostAction::LogStop {
            session: "rx".into(),
        })
        .unwrap();
        assert_eq!(stop, r#"{"type":"log_stop","session":"rx"}"#);
    }

    #[test]
    fn manifest_settings_schema_validates_and_rejects_invalid() {
        let valid: Manifest = serde_json::from_str(
            r#"{
                "schema": 1,
                "id": "test.settings",
                "name": "Settings Tool",
                "version": "1.0.0",
                "api_min": 8,
                "api_max": 8,
                "entry": "tool.exe",
                "capabilities": ["command"],
                "settings": [
                    {"id":"rate","label":"语速","kind":"int","default":"0","min":-10,"max":10},
                    {"id":"enabled","label":"启用","kind":"bool","default":"true"},
                    {"id":"mode","label":"模式","kind":"select","default":"fast","options":[{"value":"fast","label":"快速"},{"value":"slow","label":"慢速"}]}
                ],
                "commands": [{"id":"ping","title":"Ping"}]
            }"#,
        )
        .unwrap();
        assert!(valid.validate().is_ok());

        let bad_int: Manifest = serde_json::from_str(
            r#"{
                "schema": 1,
                "id": "test.bad",
                "name": "Bad",
                "version": "1.0.0",
                "api_min": 8,
                "api_max": 8,
                "entry": "tool.exe",
                "capabilities": ["command"],
                "settings": [
                    {"id":"rate","label":"语速","kind":"int","default":"99","min":-10,"max":10}
                ],
                "commands": [{"id":"ping","title":"Ping"}]
            }"#,
        )
        .unwrap();
        assert!(bad_int.validate().is_err());
    }

    #[test]
    fn manifest_mcp_schema_validates_and_rejects_invalid() {
        let valid: Manifest = serde_json::from_str(
            r#"{
                "schema": 1,
                "id": "test.mcp",
                "name": "MCP Tool",
                "version": "1.0.0",
                "api_min": 8,
                "api_max": 8,
                "entry": "tool.exe",
                "capabilities": ["command"],
                "mcp": [
                    {
                        "name": "read_status",
                        "description": "读取当前插件状态",
                        "command": "status",
                        "input_schema": {"type": "object", "properties": {}}
                    },
                    {
                        "name": "send_frame",
                        "description": "发送一帧数据",
                        "command": "send",
                        "read_only": false
                    }
                ],
                "commands": [
                    {"id": "status", "title": "Status"},
                    {"id": "send", "title": "Send"}
                ]
            }"#,
        )
        .unwrap();
        assert!(valid.validate().is_ok());
        assert!(valid.mcp[0].read_only);
        assert!(!valid.mcp[1].read_only);

        let missing_cmd: Manifest = serde_json::from_str(
            r#"{
                "schema": 1,
                "id": "test.mcp.bad",
                "name": "Bad MCP",
                "version": "1.0.0",
                "api_min": 8,
                "api_max": 8,
                "entry": "tool.exe",
                "capabilities": ["command"],
                "mcp": [
                    {"name": "ghost", "description": "不存在的命令", "command": "missing"}
                ],
                "commands": [{"id": "status", "title": "Status"}]
            }"#,
        )
        .unwrap();
        assert!(missing_cmd.validate().is_err());
    }
}
