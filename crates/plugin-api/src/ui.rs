//! Versioned declarative plugin UI schema.
//!
//! Plugins describe structure and data with these bounded nodes. RustCOM validates the
//! document and draws it with native GPUI controls; plugins never inject GPUI objects,
//! HTML, CSS, closures, or arbitrary host actions.

use super::{Command, identifier, label, text_ok};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const UI_SCHEMA_VERSION: u32 = 1;
pub const UI_MAX_DEPTH: usize = 8;
pub const UI_MAX_NODES: usize = 256;
pub const UI_MAX_CHILDREN: usize = 64;
pub const UI_MAX_TABS: usize = 16;
pub const UI_MAX_SIDEBAR_PANELS: usize = 8;
pub const UI_MAX_ACTIONS: usize = 16;
pub const UI_MAX_TEXT: usize = 512;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiTone {
    #[default]
    Neutral,
    Muted,
    Info,
    Success,
    Warning,
    Danger,
}

/// Resolved host appearance for plugin-owned UI surfaces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiDataBits {
    Five,
    Six,
    Seven,
    #[default]
    Eight,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiParity {
    #[default]
    None,
    Odd,
    Even,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiStopBits {
    #[default]
    One,
    Two,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiFlowControl {
    #[default]
    None,
    Hardware,
    Software,
}

fn is_default_data_bits(value: &UiDataBits) -> bool {
    *value == UiDataBits::Eight
}

fn is_default_parity(value: &UiParity) -> bool {
    *value == UiParity::None
}

fn is_default_stop_bits(value: &UiStopBits) -> bool {
    *value == UiStopBits::One
}

fn is_default_flow_control(value: &UiFlowControl) -> bool {
    *value == UiFlowControl::None
}

/// One selectable hosted serial port surfaced to an embedded plugin UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiPortOption {
    /// Raw port identifier accepted by [`UiHostAction::SelectPort`].
    pub port: String,
    /// Host-provided display label for the port.
    pub label: String,
    /// Whether this option is the host's demo loopback port.
    pub demo: bool,
    /// Whether the plugin currently selects this port (only when not following the serial page).
    pub selected: bool,
}

/// Host-maintained serial connection state for an embedded plugin window (API v7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiConnectionState {
    /// The plugin's resolved serial access is connected.
    pub connected: bool,
    /// Host status text suitable for direct display.
    pub status: String,
    /// Tone matching the status for plugin-side theming.
    pub tone: UiTone,
    /// Resolved raw port identifier.
    pub port: String,
    /// Host display label for the resolved port.
    pub label: String,
    /// Configured baud rate of the resolved port.
    pub baud: u32,
    /// Configured data bits of the resolved port.
    #[serde(default, skip_serializing_if = "is_default_data_bits")]
    pub data_bits: UiDataBits,
    /// Configured parity of the resolved port.
    #[serde(default, skip_serializing_if = "is_default_parity")]
    pub parity: UiParity,
    /// Configured stop bits of the resolved port.
    #[serde(default, skip_serializing_if = "is_default_stop_bits")]
    pub stop_bits: UiStopBits,
    /// Configured flow control of the resolved port.
    #[serde(default, skip_serializing_if = "is_default_flow_control")]
    pub flow_control: UiFlowControl,
    /// Plugin follows the serial page port instead of a pinned choice.
    pub follow: bool,
    /// Pinned port is leased/open by the host.
    pub leased: bool,
    /// Resolved port is the host's demo loopback.
    pub demo: bool,
    /// Generation of the connected serial session; 0 when disconnected.
    pub generation: u64,
    /// Read-only observer process is running for this plugin.
    pub observing: bool,
    /// Plugin manifest grants `serial.observe`.
    pub can_observe: bool,
    /// A command for this plugin is currently running or queued.
    pub running: bool,
    /// Host permits port/observer control operations right now.
    pub can_control: bool,
    /// Optional note when the port is shared with other consumers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_note: Option<String>,
    /// Port choices the plugin may pin; bounded by the host.
    #[serde(default)]
    pub options: Vec<UiPortOption>,
    /// User-configured global custom baud rates from RustCOM settings (e.g. 250000).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_bauds: Vec<u32>,
}

/// Highlight rule synchronized from RustCOM's unified right-rail highlight panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiHighlightRule {
    pub name: String,
    pub pattern: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<u32>,
    #[serde(default)]
    pub bold: bool,
    /// Optional direction filter: `None` = all, `Some(true)` = RX, `Some(false)` = TX.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<bool>,
}

/// One search match returned by an embedded plugin UI in response to `Request::UiSearch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSearchHit {
    /// Opaque plugin-local target identifier used by `Request::UiNavigate`.
    pub target: String,
    /// Short heading for the hit (e.g. topic name or message header).
    pub title: String,
    /// Short matched text snippet.
    #[serde(default)]
    pub snippet: String,
    /// Optional metadata (timestamp, QoS, byte size, etc.).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub meta: String,
}

/// Capability state pushed by the host to an embedded plugin UI (API v7+).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiHostState {
    /// Resolved RustCOM appearance. Plugins may use this as their base palette.
    #[serde(default)]
    pub theme: UiThemeMode,
    /// Optional host brand accent RGB (0xRRGGBB). Omitted when using the default RustCOM green
    /// for backwards compatibility with older plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<u32>,
    /// Serial connection state; omitted for plugins that do not access serial ports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<UiConnectionState>,
    /// Active global highlight rules pushed when the plugin declares `"highlight"` in `inspector`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<UiHighlightRule>,
    /// Resolved global settings declared by this plugin in `manifest.settings`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub settings: std::collections::BTreeMap<String, String>,
}

/// Host-side control actions an embedded plugin UI may request (API v7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiHostAction {
    /// Follow the serial page (no port) or pin a specific port from `UiConnectionState::options`.
    SelectPort {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<String>,
    },
    /// Pin a port with plugin-specific serial settings; optionally open it immediately.
    ConfigurePort {
        port: String,
        baud: u32,
        #[serde(default)]
        data_bits: UiDataBits,
        #[serde(default)]
        parity: UiParity,
        #[serde(default)]
        stop_bits: UiStopBits,
        #[serde(default)]
        flow_control: UiFlowControl,
        #[serde(default)]
        open: bool,
    },
    /// Open the plugin's pinned serial port.
    OpenPort,
    /// Close or detach the plugin's pinned serial port.
    ClosePort,
    /// Reconnect the plugin's leased pinned serial port.
    ReconnectPort,
    /// Start or stop read-only observation of the resolved port (`serial.observe`).
    ToggleObserver,
    /// Cancel the currently running command for this plugin.
    CancelCommand,
    /// Post a notification message into RustCOM's unified right-rail notification center.
    /// When `speak` is provided, the host routes it to an enabled `tts.speak` service plugin
    /// (without requiring serial extension activation), or falls back to a system beep.
    Notify {
        message: String,
        #[serde(default)]
        tone: UiTone,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speak: Option<String>,
    },
    /// Add a bookmark entry into RustCOM's unified right-rail bookmark panel.
    /// Clicking "定位" in the host bookmark panel sends `Request::UiNavigate { target }`.
    Bookmark {
        /// Opaque plugin-local target identifier used to jump back.
        target: String,
        /// Short title shown in the bookmark card (e.g. MQTT topic).
        title: String,
        /// Short content preview shown in the bookmark card.
        #[serde(default)]
        preview: String,
        /// Optional metadata line (e.g. timestamp · QoS · size).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        meta: String,
    },
    /// Notify the host single-focus arbiter that the user interacted with this embedded plugin window,
    /// so the host immediately blurs any focused host-side input (e.g. right-rail Search).
    Focus,
    /// Open or switch a host-managed LogFS log file under `history/plugins/<plugin_id>/`.
    /// Requires the `"logfs"` capability in `manifest.json`.
    LogStart {
        /// Logical stream/session name (sanitized into the filename, e.g. `"rx"`, `"broker"`).
        session: String,
        /// Optional file extension: `"log"` (default), `"jsonl"`, `"txt"`, or `"csv"`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ext: Option<String>,
    },
    /// Append text content (one or more lines) to an active LogFS session.
    /// If the session is not yet open, the host auto-starts it with `.log`.
    LogWrite {
        session: String,
        content: String,
    },
    /// Flush and close an active LogFS session file.
    LogStop {
        session: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiSlot {
    /// Host-owned serial connection, port selection and read-only observer controls.
    Connection,
    /// Host-rendered plugin panels (`rows`, `logs`, `notes`).
    Panels,
    /// Host-rendered command result, error and running/cancel state.
    Result,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiKeyValue {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiAction {
    /// Invoke a declared zero-field command. Field-based commands use a [`UiNode::Form`].
    Command {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
    },
    /// Send an event to the plugin's runtime UI worker (`ui.runtime` capability).
    Event {
        event: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        payload: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiTabItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub children: Vec<UiNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiNode {
    Stack {
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Row {
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Columns {
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Card {
        #[serde(default)]
        title: String,
        #[serde(default)]
        subtitle: String,
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Toolbar {
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Tabs {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<String>,
        items: Vec<UiTabItem>,
    },
    Divider,
    Heading {
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        subtitle: String,
    },
    Text {
        text: String,
        #[serde(default)]
        tone: UiTone,
        #[serde(default)]
        mono: bool,
    },
    Badge {
        text: String,
        #[serde(default)]
        tone: UiTone,
    },
    KeyValue {
        #[serde(default)]
        title: String,
        items: Vec<UiKeyValue>,
    },
    Button {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default)]
        tone: UiTone,
        action: UiAction,
    },
    /// Renders all declared fields of one command and submits through the host command pipeline.
    Form {
        id: String,
        command: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        submit_label: String,
    },
    Alert {
        #[serde(default)]
        tone: UiTone,
        #[serde(default)]
        title: String,
        text: String,
    },
    Progress {
        label: String,
        value: u32,
        max: u32,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },
    Code {
        #[serde(default)]
        title: String,
        lines: Vec<String>,
    },
    List {
        #[serde(default)]
        title: String,
        items: Vec<String>,
    },
    Table {
        #[serde(default)]
        title: String,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Empty {
        title: String,
        #[serde(default)]
        hint: String,
    },
    /// Host capability slot. The plugin chooses placement, while the host owns the content.
    HostSlot {
        slot: UiSlot,
        #[serde(default)]
        title: String,
    },
}

fn default_ui_version() -> u32 {
    UI_SCHEMA_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiDocument {
    #[serde(default = "default_ui_version")]
    pub version: u32,
    pub root: UiNode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiTabContribution {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub ui: UiDocument,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSidebarPanel {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub ui: UiDocument,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiActionContribution {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub command: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiContributions {
    /// Pages displayed inside the plugin's left-navigation tab, in order.
    #[serde(default)]
    pub tabs: Vec<UiTabContribution>,
    /// Optional side panels rendered beside the active page.
    #[serde(default)]
    pub sidebar_panels: Vec<UiSidebarPanel>,
    /// Compact action buttons in the plugin page header.
    #[serde(default)]
    pub toolbar: Vec<UiActionContribution>,
    /// Floating quick actions exposed by the host while this plugin is active.
    #[serde(default)]
    pub floating_actions: Vec<UiActionContribution>,
}

#[derive(Debug, Clone, Copy)]
pub struct UiValidationContext<'a> {
    pub commands: &'a [Command],
    pub runtime: bool,
}

impl UiContributions {
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
            && self.sidebar_panels.is_empty()
            && self.toolbar.is_empty()
            && self.floating_actions.is_empty()
    }

    pub fn tab(&self, id: &str) -> Option<&UiTabContribution> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn sidebar(&self, id: &str) -> Option<&UiSidebarPanel> {
        self.sidebar_panels.iter().find(|panel| panel.id == id)
    }

    pub fn registration_ids(&self) -> impl Iterator<Item = &str> {
        self.tabs
            .iter()
            .map(|tab| tab.id.as_str())
            .chain(self.sidebar_panels.iter().map(|panel| panel.id.as_str()))
    }

    pub fn validate(&self, ctx: UiValidationContext<'_>) -> Result<(), String> {
        if self.is_empty() {
            return Err("UI 贡献为空".into());
        }
        if self.tabs.len() > UI_MAX_TABS
            || self.sidebar_panels.len() > UI_MAX_SIDEBAR_PANELS
            || self.toolbar.len() > UI_MAX_ACTIONS
            || self.floating_actions.len() > UI_MAX_ACTIONS
        {
            return Err("UI 贡献数量超过上限".into());
        }
        let mut ids = HashSet::new();
        for tab in &self.tabs {
            validate_contribution_id(&tab.id, &tab.title, tab.icon.as_deref(), &mut ids)?;
            tab.ui.validate(ctx).map_err(|e| format!("Tab '{}' UI 无效 · {e}", tab.id))?;
        }
        for panel in &self.sidebar_panels {
            validate_contribution_id(
                &panel.id,
                &panel.title,
                panel.icon.as_deref(),
                &mut ids,
            )?;
            panel
                .ui
                .validate(ctx)
                .map_err(|e| format!("侧栏 '{}' UI 无效 · {e}", panel.id))?;
        }
        for action in self.toolbar.iter().chain(&self.floating_actions) {
            if !identifier(&action.id) || !ids.insert(action.id.clone()) {
                return Err("UI 动作 ID 无效或重复".into());
            }
            if !label(&action.title) || action.title.trim().chars().count() > 64 {
                return Err("UI 动作标题无效".into());
            }
            if action.icon.as_deref().is_some_and(|icon| !icon_name(icon)) {
                return Err("UI 动作图标无效".into());
            }
            validate_command_action(ctx.commands, &action.command, None).map_err(|e| {
                format!("UI 动作 '{}' 无效 · {e}", action.id)
            })?;
        }
        Ok(())
    }
}

fn validate_contribution_id(
    id: &str,
    title: &str,
    icon: Option<&str>,
    seen: &mut HashSet<String>,
) -> Result<(), String> {
    if !identifier(id) || !seen.insert(id.to_owned()) {
        return Err("UI 贡献 ID 无效或重复".into());
    }
    if !label(title) || title.trim().chars().count() > 64 {
        return Err("UI 贡献标题无效".into());
    }
    if icon.is_some_and(|name| !icon_name(name)) {
        return Err("UI 贡献图标无效".into());
    }
    Ok(())
}

fn icon_name(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
}

fn validate_command_action(
    commands: &[Command],
    command_id: &str,
    input: Option<&str>,
) -> Result<(), String> {
    if !identifier(command_id) {
        return Err("命令 ID 无效".into());
    }
    let Some(command) = commands.iter().find(|cmd| cmd.id == command_id) else {
        return Err(format!("引用了未声明的命令 {command_id}"));
    };
    if !command.fields.is_empty() {
        return Err(format!(
            "命令 {command_id} 有输入字段，应在 UI 中使用 form 节点"
        ));
    }
    if input.is_some_and(|value| value.len() > UI_MAX_TEXT) {
        return Err("按钮输入超过 512 字节".into());
    }
    Ok(())
}

struct CheckCtx<'a> {
    ctx: UiValidationContext<'a>,
    count: usize,
    ids: HashSet<String>,
    slots: [bool; 3],
}

impl UiDocument {
    pub fn validate(&self, ctx: UiValidationContext<'_>) -> Result<(), String> {
        if self.version != UI_SCHEMA_VERSION {
            return Err(format!("不支持的 UI Schema 版本 {}", self.version));
        }
        let mut check = CheckCtx {
            ctx,
            count: 0,
            ids: HashSet::new(),
            slots: [false; 3],
        };
        check_node(&self.root, 1, &mut check)?;
        Ok(())
    }
}

fn check_text(value: &str, max: usize, what: &str) -> Result<(), String> {
    if !text_ok(value, max) {
        return Err(format!("{what} 文本无效或超过 {max} 字符"));
    }
    Ok(())
}

fn check_children(children: &[UiNode], depth: usize, check: &mut CheckCtx<'_>) -> Result<(), String> {
    if children.len() > UI_MAX_CHILDREN {
        return Err("容器子项超过上限".into());
    }
    for child in children {
        check_node(child, depth + 1, check)?;
    }
    Ok(())
}

fn check_node(node: &UiNode, depth: usize, check: &mut CheckCtx<'_>) -> Result<(), String> {
    if depth > UI_MAX_DEPTH {
        return Err("UI 嵌套层级超过上限".into());
    }
    check.count += 1;
    if check.count > UI_MAX_NODES {
        return Err("UI 节点数量超过上限".into());
    }
    match node {
        UiNode::Stack { children }
        | UiNode::Row { children }
        | UiNode::Columns { children } => check_children(children, depth, check),
        UiNode::Card {
            title,
            subtitle,
            children,
        } => {
            check_text(title, 64, "卡片标题")?;
            check_text(subtitle, UI_MAX_TEXT, "卡片副标题")?;
            check_children(children, depth, check)
        }
        UiNode::Toolbar { children } => check_children(children, depth, check),
        UiNode::Tabs {
            id,
            selected,
            items,
        } => {
            if !identifier(id) || !check.ids.insert(id.clone()) {
                return Err("Tabs ID 无效或重复".into());
            }
            if items.len() > UI_MAX_TABS {
                return Err("Tabs 子项超过上限".into());
            }
            let mut seen = HashSet::new();
            for item in items {
                if !identifier(&item.id) || !seen.insert(item.id.clone()) {
                    return Err("Tabs 子项 ID 无效或重复".into());
                }
                if !label(&item.title) || item.title.trim().chars().count() > 64 {
                    return Err("Tabs 子项标题无效".into());
                }
                if item.icon.as_deref().is_some_and(|icon| !icon_name(icon)) {
                    return Err("Tabs 子项图标无效".into());
                }
                if item.children.len() > UI_MAX_CHILDREN {
                    return Err("Tabs 子项内容超过上限".into());
                }
                for child in &item.children {
                    check_node(child, depth + 1, check)?;
                }
            }
            if items.is_empty() {
                return Err("Tabs 至少需要一个子项".into());
            }
            if selected
                .as_deref()
                .is_some_and(|value| !items.iter().any(|item| item.id == value))
            {
                return Err("Tabs 当前选中项不存在".into());
            }
            Ok(())
        }
        UiNode::Divider => Ok(()),
        UiNode::Heading { text, subtitle } => {
            check_text(text, 128, "标题")?;
            check_text(subtitle, UI_MAX_TEXT, "副标题")
        }
        UiNode::Text { text, .. } => check_text(text, UI_MAX_TEXT, "文本"),
        UiNode::Badge { text, .. } => check_text(text, 64, "徽标"),
        UiNode::KeyValue { title, items } => {
            check_text(title, 64, "键值标题")?;
            if items.len() > 64 {
                return Err("键值项超过上限".into());
            }
            for item in items {
                if !label(&item.key) || item.key.trim().chars().count() > 64 {
                    return Err("键值键名无效".into());
                }
                if !text_ok(&item.value, 256) {
                    return Err("键值内容无效".into());
                }
            }
            Ok(())
        }
        UiNode::Button {
            id,
            label,
            icon,
            action,
            ..
        } => {
            if !identifier(id) || !check.ids.insert(id.clone()) {
                return Err("按钮 ID 无效或重复".into());
            }
            if !super::label(label) || label.trim().chars().count() > 64 {
                return Err("按钮标题无效".into());
            }
            if icon.as_deref().is_some_and(|name| !icon_name(name)) {
                return Err("按钮图标无效".into());
            }
            match action {
                UiAction::Command { command, input } => {
                    validate_command_action(check.ctx.commands, command, input.as_deref())
                }
                UiAction::Event { event, payload } => {
                    if !check.ctx.runtime {
                        return Err("Event 动作需要 ui.runtime 权限".into());
                    }
                    if !identifier(event) || event.len() > 64 {
                        return Err("事件名无效".into());
                    }
                    check_text(payload, UI_MAX_TEXT, "事件负载")
                }
            }
        }
        UiNode::Form {
            id,
            command,
            title,
            submit_label,
        } => {
            if !identifier(id) || !check.ids.insert(id.clone()) {
                return Err("表单 ID 无效或重复".into());
            }
            if !check
                .ctx
                .commands
                .iter()
                .any(|candidate| candidate.id == *command)
            {
                return Err(format!("表单引用了未声明的命令 {command}"));
            }
            check_text(title, 64, "表单标题")?;
            check_text(submit_label, 64, "表单提交文字")
        }
        UiNode::Alert { title, text, .. } => {
            check_text(title, 64, "提示标题")?;
            check_text(text, UI_MAX_TEXT, "提示文本")
        }
        UiNode::Progress {
            label,
            value,
            max,
            detail,
        } => {
            check_text(label, 128, "进度标签")?;
            check_text(detail, 256, "进度详情")?;
            if *max == 0 || *value > *max {
                return Err("进度数值无效".into());
            }
            Ok(())
        }
        UiNode::Code { title, lines } => {
            check_text(title, 64, "代码块标题")?;
            if lines.len() > 64 {
                return Err("代码块行数超过上限".into());
            }
            for line in lines {
                check_text(line, UI_MAX_TEXT, "代码行")?;
            }
            Ok(())
        }
        UiNode::List { title, items } => {
            check_text(title, 64, "列表标题")?;
            if items.len() > 64 {
                return Err("列表项超过上限".into());
            }
            for item in items {
                check_text(item, 256, "列表项")?;
            }
            Ok(())
        }
        UiNode::Table {
            title,
            columns,
            rows,
        } => {
            check_text(title, 64, "表格标题")?;
            if columns.is_empty() || columns.len() > 16 {
                return Err("表格列数无效".into());
            }
            for column in columns {
                check_text(column, 64, "表格列名")?;
            }
            if rows.len() > 128 {
                return Err("表格行数超过上限".into());
            }
            for row in rows {
                if row.len() != columns.len() {
                    return Err("表格行列数量不一致".into());
                }
                for cell in row {
                    check_text(cell, 256, "表格单元格")?;
                }
            }
            Ok(())
        }
        UiNode::Empty { title, hint } => {
            check_text(title, 128, "空状态标题")?;
            check_text(hint, UI_MAX_TEXT, "空状态提示")
        }
        UiNode::HostSlot { slot, title } => {
            check_text(title, 64, "宿主插槽标题")?;
            let index = match slot {
                UiSlot::Connection => 0,
                UiSlot::Panels => 1,
                UiSlot::Result => 2,
            };
            if check.slots[index] {
                return Err("同一 UI 文档中每种 host_slot 最多出现一次".into());
            }
            check.slots[index] = true;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FieldKind;

    fn commands() -> Vec<Command> {
        vec![
            Command {
                id: "quick".into(),
                title: "Quick".into(),
                serial: false,
                demo_only: false,
                group: None,
                fields: vec![],
                confirm: None,
                timeout_secs: None,
            },
            Command {
                id: "with_field".into(),
                title: "With field".into(),
                serial: false,
                demo_only: false,
                group: None,
                fields: vec![super::super::Field {
                    id: "address".into(),
                    label: "Address".into(),
                    kind: FieldKind::Hex,
                    default: "0".into(),
                    placeholder: String::new(),
                }],
                confirm: None,
                timeout_secs: None,
            },
        ]
    }

    fn stack(children: Vec<UiNode>) -> UiDocument {
        UiDocument {
            version: UI_SCHEMA_VERSION,
            root: UiNode::Stack { children },
        }
    }

    #[test]
    fn schema_accepts_core_controls_and_slots() {
        let commands = commands();
        let doc = stack(vec![
            UiNode::HostSlot {
                slot: UiSlot::Connection,
                title: String::new(),
            },
            UiNode::Heading {
                text: "Title".into(),
                subtitle: "Subtitle".into(),
            },
            UiNode::Button {
                id: "b1".into(),
                label: "Run".into(),
                icon: None,
                tone: UiTone::Neutral,
                action: UiAction::Command {
                    command: "quick".into(),
                    input: None,
                },
            },
            UiNode::Form {
                id: "f1".into(),
                command: "with_field".into(),
                title: "Form".into(),
                submit_label: "Go".into(),
            },
        ]);
        doc.validate(UiValidationContext {
            commands: &commands,
            runtime: false,
        })
        .unwrap();
    }

    #[test]
    fn schema_rejects_unbounded_or_unknown_inputs() {
        let commands = commands();
        let ctx = UiValidationContext {
            commands: &commands,
            runtime: false,
        };
        let bad_command = stack(vec![UiNode::Button {
            id: "b".into(),
            label: "Bad".into(),
            icon: None,
            tone: UiTone::Neutral,
            action: UiAction::Command {
                command: "with_field".into(),
                input: None,
            },
        }]);
        assert!(bad_command.validate(ctx).is_err());

        let event_without_runtime = stack(vec![UiNode::Button {
            id: "b".into(),
            label: "Event".into(),
            icon: None,
            tone: UiTone::Neutral,
            action: UiAction::Event {
                event: "click".into(),
                payload: String::new(),
            },
        }]);
        assert!(event_without_runtime.validate(ctx).is_err());
        assert!(
            event_without_runtime
                .validate(UiValidationContext {
                    commands: &commands,
                    runtime: true,
                })
                .is_ok()
        );

        let duplicate = stack(vec![
            UiNode::Button {
                id: "same".into(),
                label: "A".into(),
                icon: None,
                tone: UiTone::Neutral,
                action: UiAction::Command {
                    command: "quick".into(),
                    input: None,
                },
            },
            UiNode::Button {
                id: "same".into(),
                label: "B".into(),
                icon: None,
                tone: UiTone::Neutral,
                action: UiAction::Command {
                    command: "quick".into(),
                    input: None,
                },
            },
        ]);
        assert!(duplicate.validate(ctx).is_err());

        let mut deep = UiNode::Divider;
        for _ in 0..=UI_MAX_DEPTH {
            deep = UiNode::Stack {
                children: vec![deep],
            };
        }
        assert!(UiDocument {
            version: UI_SCHEMA_VERSION,
            root: deep,
        }
        .validate(ctx)
        .is_err());
    }
}
