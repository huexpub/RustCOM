use super::{icon_name, identifier, label, text_ok};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Version of serial-extension descriptors. Older declarative versions are
/// intentionally not accepted; the host and bundled plugin are upgraded together.
pub const SERIAL_DESCRIPTOR_VERSION: u32 = 4;
/// Version of the dynamic page description returned by `serial_extensions.describe`.
pub const SERIAL_PAGE_VERSION: u32 = 1;
/// Version of preview requests/results and execute requests/results.
pub const SERIAL_EXTENSION_INPUT_VERSION: u32 = 1;
pub const SERIAL_PREVIEW_VERSION: u32 = 1;
pub const SERIAL_EXECUTE_VERSION: u32 = 1;
pub const SERIAL_DECODE_VERSION: u32 = 2;
pub const MAX_DECODE_BYTES: usize = 2048;
pub const MAX_EXTENSION_FRAME_BYTES: usize = 2048;
pub const MAX_EXTENSION_QUICK_ACTIONS: usize = 16;
pub const MAX_EXTENSION_REQUESTS: usize = 20;
pub const MAX_EXTENSION_DIALOGS: usize = 16;
pub const MAX_EXTENSION_ACTIONS: usize = 64;
pub const MAX_EXTENSION_TABLE_COLUMNS: usize = 6;
pub const MAX_EXTENSION_TABLE_ROWS: usize = 64;
pub const MAX_EXTENSION_TABLE_UPDATES: usize = 64;
pub const MAX_EXTENSION_FIELDS: usize = 16;
pub const MAX_EXTENSION_OPTIONS: usize = 32;
pub const MAX_EXTENSION_CONDITIONS: usize = 4;
pub const MAX_EXTENSION_RESULT_FIELDS: usize = 32;
pub const MAX_EXTENSION_LOGS: usize = 32;
const MAX_DETECTION_RULES: usize = 8;
const MAX_PATTERN_LEN: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialDecode {
    /// Zero-field, offline (non-serial) command invoked asynchronously for a clicked log record.
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialDecodeInput {
    pub version: u32,
    pub seq: u64,
    pub rx: bool,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub line: usize,
    pub hex: String,
}

fn valid_hex_text(value: &str, max_bytes: usize) -> bool {
    let compact: String = value.split_whitespace().collect();
    !compact.is_empty()
        && compact.len() <= max_bytes.saturating_mul(2)
        && compact.len() % 2 == 0
        && compact.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl SerialDecodeInput {
    pub fn valid(&self) -> bool {
        self.version == SERIAL_DECODE_VERSION
            && self.offset <= 4096
            && self.line <= 4096
            && valid_hex_text(&self.hex, MAX_DECODE_BYTES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialDecodeField {
    pub name: String,
    pub value: String,
    /// Optional raw bytes covered by this field, hex-encoded (spaces allowed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    /// Optional byte offset inside the decoded record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    /// Optional byte length inside the decoded record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<usize>,
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialDecodeResult {
    pub version: u32,
    /// Decoders return `false` when the record does not belong to their protocol;
    /// the host hides such results instead of showing an "unknown protocol" block.
    #[serde(default = "default_true")]
    pub applicable: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default)]
    pub fields: Vec<SerialDecodeField>,
}

impl SerialDecodeResult {
    pub fn valid(&self) -> bool {
        if self.version != SERIAL_DECODE_VERSION {
            return false;
        }
        if !self.applicable {
            return self.title.trim().is_empty()
                && self.summary.trim().is_empty()
                && self.fields.is_empty();
        }
        text_ok(&self.title, 128)
            && text_ok(&self.summary, 512)
            && (!self.title.trim().is_empty()
                || !self.summary.trim().is_empty()
                || !self.fields.is_empty())
            && self.fields.len() <= 64
            && self.fields.iter().all(|field| {
                !field.name.trim().is_empty()
                    && label(&field.name)
                    && field.name.chars().count() <= 64
                    && text_ok(&field.value, 512)
                    && field
                        .raw
                        .as_deref()
                        .is_none_or(|raw| valid_hex_text(raw, MAX_DECODE_BYTES))
                    && field.offset.is_none_or(|offset| offset <= 4096)
                    && field.length.is_none_or(|length| length <= 4096)
                    && field
                        .offset
                        .zip(field.length)
                        .is_none_or(|(offset, length)| offset.saturating_add(length) <= 4096)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialUsbMatch {
    /// Four hexadecimal digits, for example `"303a"`.
    pub vid: String,
    /// Optional four-digit product ID; omitted matches any product of the vendor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<String>,
}

/// Passive association rule declared by a plugin. Any RX regex, raw RX byte
/// pattern or USB ID matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialDetection {
    pub title: String,
    #[serde(default)]
    pub rx_patterns: Vec<String>,
    /// Hex byte sequences (optional whitespace, 1..=64 bytes each), matched
    /// directly against a bounded rolling RX byte window. Intended for binary
    /// protocols whose frames cannot be reliably matched as text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rx_hex_patterns: Vec<String>,
    #[serde(default)]
    pub usb: Vec<SerialUsbMatch>,
}

fn hex_id(value: &str) -> bool {
    value.len() == 4 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Decode a hex byte pattern such as `"FE A5"` or `"fea5"`.
/// Returns `None` for empty, odd-length, oversized or non-hex input.
pub fn decode_hex_pattern(value: &str) -> Option<Vec<u8>> {
    let compact: String = value.split_whitespace().collect();
    if compact.is_empty() || compact.len() > 128 || compact.len() % 2 != 0 {
        return None;
    }
    if !compact.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(compact.len() / 2);
    for pair in compact.as_bytes().chunks_exact(2) {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    Some(bytes)
}

impl SerialDetection {
    pub fn valid(&self) -> bool {
        let rules = self.rx_patterns.len() + self.rx_hex_patterns.len() + self.usb.len();
        rules > 0
            && self.rx_patterns.len() <= MAX_DETECTION_RULES
            && self.rx_hex_patterns.len() <= MAX_DETECTION_RULES
            && self.usb.len() <= MAX_DETECTION_RULES
            && label(&self.title)
            && self.rx_patterns.iter().all(|pattern| {
                !pattern.is_empty()
                    && pattern.len() <= MAX_PATTERN_LEN
                    && !pattern.chars().any(char::is_control)
            })
            && self
                .usb
                .iter()
                .all(|rule| hex_id(&rule.vid) && rule.pid.as_deref().is_none_or(hex_id))
            && self.rx_patterns.iter().collect::<HashSet<_>>().len() == self.rx_patterns.len()
            && self
                .rx_hex_patterns
                .iter()
                .all(|pattern| decode_hex_pattern(pattern).is_some())
            && self
                .rx_hex_patterns
                .iter()
                .map(|pattern| {
                    pattern
                        .split_whitespace()
                        .collect::<String>()
                        .to_ascii_uppercase()
                })
                .collect::<HashSet<_>>()
                .len()
                == self.rx_hex_patterns.len()
            && self
                .usb
                .iter()
                .map(|rule| {
                    (
                        rule.vid.to_ascii_lowercase(),
                        rule.pid.as_ref().map(|pid| pid.to_ascii_lowercase()),
                    )
                })
                .collect::<HashSet<_>>()
                .len()
                == self.usb.len()
            && (self.rx_patterns.is_empty()
                || regex::RegexSetBuilder::new(&self.rx_patterns)
                    .case_insensitive(true)
                    .multi_line(true)
                    .size_limit(128 * 1024)
                    .dfa_size_limit(512 * 1024)
                    .build()
                    .is_ok())
    }
}

/// Extension declaration in the plugin manifest. Version 4 replaces the old
/// static panels/actions with plugin-described pages, previews and executions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialExtensions {
    pub version: u32,
    /// Explicit activation attaches a passive observer. Page commands stay offline.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub observe: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detection: Option<SerialDetection>,
    /// Offline zero-field command returning a [`SerialPage`] JSON string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub describe: Option<String>,
    /// Offline zero-field command returning a [`SerialPreviewResult`] JSON string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// Zero-field command (offline for observers, serial otherwise) executing a quick action or request and returning
    /// a [`SerialExecuteResult`] JSON string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execute: Option<String>,
    /// v4: optional asynchronous decoder for user-clicked log records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decode: Option<SerialDecode>,
}

impl SerialExtensions {
    pub fn valid(&self) -> bool {
        if self.version != SERIAL_DESCRIPTOR_VERSION {
            return false;
        }
        let has_page = self.describe.is_some() || self.preview.is_some() || self.execute.is_some();
        let page_complete = self.describe.is_some() && self.execute.is_some();
        if (has_page || self.observe) && !page_complete {
            return false;
        }
        let has_content = page_complete || self.detection.is_some() || self.decode.is_some();
        if !has_content {
            return false;
        }
        let mut commands = HashSet::new();
        let commands_ok = [
            self.describe.as_ref(),
            self.preview.as_ref(),
            self.execute.as_ref(),
        ]
        .into_iter()
        .flatten()
        .all(|command| identifier(command) && commands.insert(command))
            && self
                .decode
                .as_ref()
                .is_none_or(|decode| identifier(&decode.command) && commands.insert(&decode.command));
        commands_ok && self.detection.as_ref().is_none_or(SerialDetection::valid)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialExtensionKind {
    Quick,
    Request,
}

fn default_extension_input_version() -> u32 {
    SERIAL_EXTENSION_INPUT_VERSION
}

/// Input passed to both preview and execute commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialExtensionInput {
    #[serde(default = "default_extension_input_version")]
    pub version: u32,
    pub kind: SerialExtensionKind,
    pub id: String,
    /// Optional action id when a request-template footer action is invoked,
    /// or for a dialog submission this is absent and `id` is the dialog id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
}

impl SerialExtensionInput {
    pub fn valid(&self) -> bool {
        self.version == SERIAL_EXTENSION_INPUT_VERSION
            && identifier(&self.id)
            && self.action.as_deref().is_none_or(identifier)
            && self.values.len() <= MAX_EXTENSION_FIELDS
            && self.values.iter().all(|(key, value)| {
                identifier(key)
                    && text_ok(value, 512)
                    && !value
                        .chars()
                        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialQuickAction {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialFieldKind {
    #[default]
    Text,
    Number,
    Hex,
    Bytes,
    Select,
    Checkbox,
    Switch,
    File,
    Folder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialSelectOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialFieldCondition {
    pub field: String,
    pub equals: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialRequestField {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub kind: SerialFieldKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub placeholder: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SerialSelectOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_when: Vec<SerialFieldCondition>,
}

impl SerialRequestField {
    pub fn default_value(&self) -> String {
        if !self.default.is_empty() {
            self.default.clone()
        } else {
            match self.kind {
                SerialFieldKind::Select => self
                    .options
                    .first()
                    .map(|option| option.value.clone())
                    .unwrap_or_default(),
                SerialFieldKind::Checkbox | SerialFieldKind::Switch => "false".into(),
                _ => String::new(),
            }
        }
    }

    pub fn visible(&self, values: &BTreeMap<String, String>) -> bool {
        self.visible_when.iter().all(|condition| {
            values
                .get(&condition.field)
                .is_some_and(|value| value == &condition.equals)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialRequestTemplate {
    pub id: String,
    /// Optional card group title. Requests sharing a card title render as tabs
    /// within one visible card; cards appear in first-declaration order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub submit_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    #[serde(default)]
    pub preview: bool,
    #[serde(default)]
    pub fields: Vec<SerialRequestField>,
    /// Optional footer actions rendered before the primary submit button.
    /// `row` groups actions into separate rows; `trailing` aligns buttons at
    /// the right side of their row; `dialog` opens a declared dialog template.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<SerialRequestAction>,
    /// Optional nested list table rendered inside the request card (for example
    /// rule lists with per-row actions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<SerialRequestTable>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialRequestAction {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trailing: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub reload: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// Places this action in the card header row (top-right of the main card).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub header: bool,
    /// Renders only the icon with the label as tooltip (requires `icon`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub icon_only: bool,
    /// Highlights a footer action with the same primary styling as the submit button.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialRequestTable {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default)]
    pub columns: Vec<SerialTableColumn>,
    #[serde(default)]
    pub rows: Vec<SerialTableRow>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub empty: String,
    /// Header actions of the nested table card (for example add rule).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<SerialRequestAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialTableColumn {
    pub id: String,
    pub label: String,
    /// Fixed width in logical pixels; omitted means flexible width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u16>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mono: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialTableRow {
    pub id: String,
    #[serde(default)]
    pub cells: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<SerialRequestAction>,
}

impl SerialRequestTemplate {
    pub fn initial_values(&self) -> BTreeMap<String, String> {
        self.fields
            .iter()
            .map(|field| (field.id.clone(), field.default_value()))
            .collect()
    }

    pub fn visible_fields<'a>(
        &'a self,
        values: &'a BTreeMap<String, String>,
    ) -> impl Iterator<Item = &'a SerialRequestField> + 'a {
        self.fields.iter().filter(move |field| field.visible(values))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialPage {
    #[serde(default = "default_page_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub quick_actions: Vec<SerialQuickAction>,
    #[serde(default)]
    pub requests: Vec<SerialRequestTemplate>,
    /// Modal request templates opened by action buttons, not shown as cards.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dialogs: Vec<SerialRequestTemplate>,
}

fn default_page_version() -> u32 {
    SERIAL_PAGE_VERSION
}

fn valid_confirm(value: &Option<String>) -> bool {
    value
        .as_deref()
        .is_none_or(|text| !text.trim().is_empty() && text_ok(text, 256))
}

impl SerialPage {
    pub fn valid(&self) -> bool {
        if self.version != SERIAL_PAGE_VERSION
            || !text_ok(&self.title, 64)
            || !text_ok(&self.description, 512)
            || self.quick_actions.len() > MAX_EXTENSION_QUICK_ACTIONS
            || self.requests.len() > MAX_EXTENSION_REQUESTS
            || self.dialogs.len() > MAX_EXTENSION_DIALOGS
            || (self.quick_actions.is_empty()
                && self.requests.is_empty()
                && self.description.trim().is_empty())
        {
            return false;
        }
        let mut quick_ids = HashSet::new();
        let quick_ok = self.quick_actions.iter().all(|action| {
            identifier(&action.id)
                && quick_ids.insert(action.id.as_str())
                && label(&action.label)
                && action.icon.as_deref().is_none_or(icon_name)
                && text_ok(&action.description, 256)
                && valid_confirm(&action.confirm)
        });
        let mut template_ids = HashSet::new();
        let dialogs_ok = self.dialogs.iter().all(|dialog| {
            identifier(&dialog.id)
                && template_ids.insert(dialog.id.as_str())
                && dialog.card.is_none()
                && label(&dialog.label)
                && text_ok(&dialog.description, 512)
                && text_ok(&dialog.submit_label, 64)
                && dialog.confirm.is_none()
                && !dialog.preview
                && dialog.actions.is_empty()
                && dialog.table.is_none()
                && fields_valid(dialog)
        });
        let dialog_ids: HashSet<&str> = self.dialogs.iter().map(|dialog| dialog.id.as_str()).collect();
        let requests_ok = self.requests.iter().all(|request| {
            let mut action_ids = HashSet::new();
            let mut action_count = 0usize;
            identifier(&request.id)
                && template_ids.insert(request.id.as_str())
                && request
                    .card
                    .as_deref()
                    .is_none_or(|card| !card.trim().is_empty() && text_ok(card, 32))
                && label(&request.label)
                && text_ok(&request.description, 512)
                && text_ok(&request.submit_label, 64)
                && valid_confirm(&request.confirm)
                && fields_valid(request)
                && actions_valid(
                    &request.actions,
                    &dialog_ids,
                    true,
                    &mut action_ids,
                    &mut action_count,
                )
                && request.table.as_ref().is_none_or(|table| {
                    table_valid(table, &dialog_ids, &mut action_ids, &mut action_count)
                })
        });
        quick_ok && dialogs_ok && requests_ok
    }
}

fn fields_valid(request: &SerialRequestTemplate) -> bool {
    request.fields.len() <= MAX_EXTENSION_FIELDS
        && request.fields.iter().enumerate().all(|(index, field)| {
            identifier(&field.id)
                && label(&field.label)
                && text_ok(&field.default, 512)
                && text_ok(&field.placeholder, 256)
                && field.visible_when.len() <= MAX_EXTENSION_CONDITIONS
                && field.fields_valid(index, &request.fields)
        })
        && request
            .fields
            .iter()
            .map(|field| field.id.as_str())
            .collect::<HashSet<_>>()
            .len()
            == request.fields.len()
}

fn action_valid(
    action: &SerialRequestAction,
    dialogs: &HashSet<&str>,
    allow_layout: bool,
) -> bool {
    identifier(&action.id)
        && label(&action.label)
        && action.icon.as_deref().is_none_or(icon_name)
        && action
            .dialog
            .as_deref()
            .is_none_or(|dialog| identifier(dialog) && dialogs.contains(dialog))
        && action
            .row
            .as_deref()
            .is_none_or(|row| !row.trim().is_empty() && text_ok(row, 32))
        && valid_confirm(&action.confirm)
        && (!action.icon_only || action.icon.is_some())
        && (allow_layout || (!action.header && action.row.is_none() && !action.trailing))
        && !(action.header && action.row.is_some())
}

fn actions_valid(
    actions: &[SerialRequestAction],
    dialogs: &HashSet<&str>,
    allow_layout: bool,
    ids: &mut HashSet<String>,
    count: &mut usize,
) -> bool {
    actions.iter().all(|action| {
        *count += 1;
        *count <= MAX_EXTENSION_ACTIONS
            && ids.insert(action.id.clone())
            && action_valid(action, dialogs, allow_layout)
    })
}

fn table_valid(
    table: &SerialRequestTable,
    dialogs: &HashSet<&str>,
    ids: &mut HashSet<String>,
    count: &mut usize,
) -> bool {
    if !text_ok(&table.title, 64)
        || !text_ok(&table.empty, 256)
        || table.columns.is_empty()
        || table.columns.len() > MAX_EXTENSION_TABLE_COLUMNS
        || table.rows.len() > MAX_EXTENSION_TABLE_ROWS
    {
        return false;
    }
    let mut column_ids = HashSet::new();
    if !table.columns.iter().all(|column| {
        identifier(&column.id)
            && column_ids.insert(column.id.as_str())
            && label(&column.label)
            && column.label.chars().count() <= 32
            && column.width.is_none_or(|width| (24..=512).contains(&width))
    }) {
        return false;
    }
    if !actions_valid(&table.actions, dialogs, false, ids, count) {
        return false;
    }
    let mut row_ids = HashSet::new();
    table.rows.iter().all(|row| {
        identifier(&row.id)
            && row_ids.insert(row.id.as_str())
            && row.cells.len() == table.columns.len()
            && row.cells.iter().all(|cell| text_ok(cell, 512))
            && actions_valid(&row.actions, dialogs, false, ids, count)
    })
}

impl SerialRequestField {
    fn fields_valid(&self, index: usize, fields: &[SerialRequestField]) -> bool {
        let kind_ok = match self.kind {
            SerialFieldKind::Select => {
                let mut values = HashSet::new();
                let options_ok = (1..=MAX_EXTENSION_OPTIONS).contains(&self.options.len())
                    && self.options.iter().all(|option| {
                        !option.value.trim().is_empty()
                            && option.value.chars().count() <= 128
                            && text_ok(&option.value, 128)
                            && label(&option.label)
                            && values.insert(option.value.as_str())
                    });
                let default_ok = self.default.is_empty()
                    || self.options.iter().any(|option| option.value == self.default);
                options_ok && default_ok
            }
            SerialFieldKind::Checkbox | SerialFieldKind::Switch => {
                self.options.is_empty()
                    && matches!(self.default.as_str(), "" | "true" | "false")
            }
            SerialFieldKind::Number => {
                if !self.options.is_empty() {
                    return false;
                }
                let bounds = self.min.is_none_or(|min| self.max.is_none_or(|max| min <= max));
                let step = self.step.is_none_or(|step| step >= 1);
                let default_ok = self.default.is_empty()
                    || self.default.parse::<i64>().is_ok_and(|value| {
                        self.min.is_none_or(|min| value >= min)
                            && self.max.is_none_or(|max| value <= max)
                    });
                bounds && step && default_ok
            }
            SerialFieldKind::Text | SerialFieldKind::Hex | SerialFieldKind::Bytes | SerialFieldKind::File | SerialFieldKind::Folder => {
                self.options.is_empty()
                    && self.min.is_none()
                    && self.max.is_none()
                    && self.step.is_none()
            }
        };
        let conditions_ok = self.visible_when.iter().all(|condition| {
            fields[..index].iter().any(|field| field.id == condition.field)
                && text_ok(&condition.equals, 256)
        });
        kind_ok && conditions_ok
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialPreviewResult {
    #[serde(default = "default_preview_version")]
    pub version: u32,
    pub valid: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hex: String,
    /// Optional confirmation text computed from the current parameter values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

fn default_preview_version() -> u32 {
    SERIAL_PREVIEW_VERSION
}

impl SerialPreviewResult {
    pub fn valid(&self) -> bool {
        if self.version != SERIAL_PREVIEW_VERSION || !text_ok(&self.error, 512) {
            return false;
        }
        if !self.valid {
            return !self.error.trim().is_empty()
                && self.hex.trim().is_empty()
                && self.title.trim().is_empty()
                && self.summary.trim().is_empty()
                && self.confirm.is_none();
        }
        self.error.trim().is_empty()
            && text_ok(&self.title, 128)
            && text_ok(&self.summary, 512)
            && valid_hex_text(&self.hex, MAX_EXTENSION_FRAME_BYTES)
            && valid_confirm(&self.confirm)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialResultField {
    pub name: String,
    pub value: String,
}

/// Selected-state update for one row action after an execute result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialActionStateUpdate {
    pub id: String,
    #[serde(default)]
    pub selected: bool,
}

/// Optional local table-row patch returned by `execute` so actions such as
/// enable/disable can update a row in place without a full `describe` refresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialTableRowUpdate {
    pub request: String,
    pub row: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cells: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<SerialActionStateUpdate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialExecuteResult {
    #[serde(default = "default_execute_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default)]
    pub fields: Vec<SerialResultField>,
    #[serde(default)]
    pub logs: Vec<String>,
    /// Optional local updates for already rendered table rows (`request` + `row`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub table_updates: Vec<SerialTableRowUpdate>,
}

fn default_execute_version() -> u32 {
    SERIAL_EXECUTE_VERSION
}

impl SerialExecuteResult {
    pub fn valid(&self) -> bool {
        self.version == SERIAL_EXECUTE_VERSION
            && text_ok(&self.title, 128)
            && text_ok(&self.summary, 512)
            && self.fields.len() <= MAX_EXTENSION_RESULT_FIELDS
            && self.fields.iter().all(|field| {
                label(&field.name)
                    && field.name.chars().count() <= 64
                    && text_ok(&field.value, 512)
            })
            && self.logs.len() <= MAX_EXTENSION_LOGS
            && self.logs.iter().all(|line| text_ok(line, 512))
            && self.table_updates.len() <= MAX_EXTENSION_TABLE_UPDATES
            && self.table_updates.iter().all(|update| {
                identifier(&update.request)
                    && identifier(&update.row)
                    && update.cells.len() <= MAX_EXTENSION_TABLE_COLUMNS
                    && update.cells.iter().all(|cell| text_ok(cell, 512))
                    && update.actions.len() <= MAX_EXTENSION_ACTIONS
                    && update.actions.iter().all(|action| identifier(&action.id))
            })
    }
}

// A newer or malformed optional extension cannot disable an otherwise compatible tab.
pub(super) fn optional<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<SerialExtensions>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Candidate {
        Known(SerialExtensions),
        Unsupported(serde::de::IgnoredAny),
    }
    Ok(match Candidate::deserialize(d)? {
        Candidate::Known(ext) if ext.valid() => Some(ext),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ext() -> SerialExtensions {
        SerialExtensions {
            version: SERIAL_DESCRIPTOR_VERSION,
            observe: false,
            detection: Some(SerialDetection {
                title: "测试设备".into(),
                rx_patterns: vec![r"^\s*ready:1".into()],
                rx_hex_patterns: vec!["FE A5".into()],
                usb: vec![SerialUsbMatch {
                    vid: "303A".into(),
                    pid: Some("1001".into()),
                }],
            }),
            describe: Some("page_describe".into()),
            preview: Some("page_preview".into()),
            execute: Some("page_execute".into()),
            decode: Some(SerialDecode {
                command: "decode_frame".into(),
            }),
        }
    }

    fn sample_page() -> SerialPage {
        SerialPage {
            version: SERIAL_PAGE_VERSION,
            title: "示例扩展".into(),
            description: "通用声明式请求".into(),
            quick_actions: vec![SerialQuickAction {
                id: "info".into(),
                label: "设备信息".into(),
                icon: Some("info".into()),
                description: String::new(),
                confirm: None,
            }],
            requests: vec![SerialRequestTemplate {
                id: "modbus".into(),
                card: None,
                label: "Modbus 请求".into(),
                description: "选择功能码".into(),
                submit_label: "发送".into(),
                confirm: None,
                preview: true,
                fields: vec![
                    SerialRequestField {
                        id: "function".into(),
                        label: "功能码".into(),
                        kind: SerialFieldKind::Select,
                        default: "03".into(),
                        placeholder: String::new(),
                        options: vec![
                            SerialSelectOption {
                                value: "01".into(),
                                label: "Read Coils".into(),
                            },
                            SerialSelectOption {
                                value: "03".into(),
                                label: "Read Registers".into(),
                            },
                        ],
                        min: None,
                        max: None,
                        step: None,
                        visible_when: vec![],
                    },
                    SerialRequestField {
                        id: "count".into(),
                        label: "数量".into(),
                        kind: SerialFieldKind::Number,
                        default: "1".into(),
                        placeholder: String::new(),
                        options: vec![],
                        min: Some(1),
                        max: Some(125),
                        step: None,
                        visible_when: vec![SerialFieldCondition {
                            field: "function".into(),
                            equals: "03".into(),
                        }],
                    },
                ],
                actions: vec![],
                table: None,
            }],
            dialogs: vec![],
        }
    }

    #[test]
    fn descriptor_v4_requires_paired_page_commands_and_unique_ids() {
        let parsed: SerialExtensions = serde_json::from_value(json!({
            "version": 4,
            "describe": "page_describe",
            "preview": "page_preview",
            "execute": "page_execute",
            "decode": {"command": "decode_frame"},
            "detection": {"title": "x", "rx_hex_patterns": ["FE A5"]}
        }))
        .unwrap();
        assert!(parsed.valid());
        assert!(!parsed.observe);
        assert!(SerialExtensions { observe: true, ..ext() }.valid());
        for mutate in [
            SerialExtensions { observe: true, describe: None, preview: None, execute: None, ..ext() },
            SerialExtensions { version: 3, ..ext() },
            SerialExtensions { execute: None, ..ext() },
            SerialExtensions { describe: None, ..ext() },
            SerialExtensions { describe: None, execute: None, ..ext() },
            SerialExtensions { preview: None, describe: None, execute: None, detection: None, decode: None, ..ext() },
            SerialExtensions { describe: Some("page_preview".into()), ..ext() },
        ] {
            assert!(!mutate.valid(), "{mutate:?}");
        }
    }

    #[test]
    fn page_validation_checks_components_and_conditions() {
        let page = sample_page();
        assert!(page.valid());
        let values = page.requests[0].initial_values();
        assert_eq!(values["function"], "03");
        assert!(page.requests[0].fields[1].visible(&values));
        let mut hidden = values.clone();
        hidden.insert("function".into(), "01".into());
        assert!(!page.requests[0].fields[1].visible(&hidden));

        let mut bad = page.clone();
        bad.quick_actions.push(bad.quick_actions[0].clone());
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.requests[0].fields[0].default = "99".into();
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.requests[0].fields[1].visible_when[0].field = "missing".into();
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.requests[0].fields[1].visible_when[0].field = "count".into();
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.requests[0].fields[1].min = Some(5);
        bad.requests[0].fields[1].max = Some(1);
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.version = 2;
        assert!(!bad.valid());
    }

    #[test]
    fn preview_and_execute_results_are_bounded() {
        let preview = SerialPreviewResult {
            version: SERIAL_PREVIEW_VERSION,
            valid: true,
            error: String::new(),
            title: "Modbus 请求".into(),
            summary: "标准 Modbus RTU".into(),
            hex: "01 03 00 00 00 01 84 0A".into(),
            confirm: None,
        };
        assert!(preview.valid());
        assert!(!SerialPreviewResult {
            valid: false,
            error: "数量无效".into(),
            hex: "01".into(),
            ..preview.clone()
        }
        .valid());
        assert!(SerialPreviewResult {
            valid: false,
            error: "数量无效".into(),
            hex: String::new(),
            title: String::new(),
            summary: String::new(),
            confirm: None,
            ..preview.clone()
        }
        .valid());
        assert!(!SerialPreviewResult {
            hex: "GG".into(),
            ..preview
        }
        .valid());

        let executed = SerialExecuteResult {
            version: SERIAL_EXECUTE_VERSION,
            title: "读取寄存器".into(),
            summary: "1 个寄存器".into(),
            fields: vec![SerialResultField {
                name: "寄存器 0x0000".into(),
                value: "0x000A".into(),
            }],
            logs: vec!["TX ...".into()],
            table_updates: Vec::new(),
        };
        assert!(executed.valid());
        let updated = SerialExecuteResult {
            table_updates: vec![SerialTableRowUpdate {
                request: "scheme_panel".into(),
                row: "rule_0".into(),
                disabled: Some(false),
                cells: vec!["1".into(), "网络正常".into()],
                actions: vec![SerialActionStateUpdate {
                    id: "toggle_0".into(),
                    selected: true,
                }],
            }],
            ..executed.clone()
        };
        assert!(updated.valid());
        assert!(!SerialExecuteResult {
            table_updates: vec![SerialTableRowUpdate {
                request: "Bad Request".into(),
                row: "rule_0".into(),
                disabled: None,
                cells: Vec::new(),
                actions: Vec::new(),
            }],
            ..executed.clone()
        }
        .valid());
        assert!(!SerialExecuteResult {
            table_updates: vec![SerialTableRowUpdate {
                request: "scheme_panel".into(),
                row: "rule_0".into(),
                disabled: None,
                cells: vec!["x".repeat(513)],
                actions: Vec::new(),
            }],
            ..executed.clone()
        }
        .valid());
        assert!(!SerialExecuteResult {
            version: 2,
            ..executed.clone()
        }
        .valid());
        assert!(!SerialExecuteResult {
            logs: vec!["x".repeat(513)],
            ..executed
        }
        .valid());
    }

    #[test]
    fn decode_result_supports_not_applicable_and_field_spans() {
        let ignored = SerialDecodeResult {
            version: SERIAL_DECODE_VERSION,
            applicable: false,
            title: String::new(),
            summary: String::new(),
            fields: vec![],
        };
        assert!(ignored.valid());
        assert!(!SerialDecodeResult {
            applicable: false,
            title: "不应显示".into(),
            ..ignored.clone()
        }
        .valid());
        let result = SerialDecodeResult {
            version: SERIAL_DECODE_VERSION,
            applicable: true,
            title: "xMbus".into(),
            summary: "18 B".into(),
            fields: vec![SerialDecodeField {
                name: "功能码".into(),
                value: "0xF6 广播发现".into(),
                raw: Some("F6".into()),
                offset: Some(6),
                length: Some(1),
            }],
        };
        assert!(result.valid());
        assert!(!SerialDecodeResult {
            version: 1,
            ..result.clone()
        }
        .valid());
        assert!(!SerialDecodeResult {
            fields: vec![],
            summary: String::new(),
            title: String::new(),
            applicable: true,
            ..result
        }
        .valid());
        let input = SerialDecodeInput {
            version: SERIAL_DECODE_VERSION,
            seq: 7,
            rx: true,
            offset: 0,
            line: 0,
            hex: "FE A5 F6 5A".into(),
        };
        assert!(input.valid());
        assert!(!SerialDecodeInput {
            hex: "GG".into(),
            ..input
        }
        .valid());
    }

    #[test]
    fn page_actions_and_dialogs_validate() {
        let mut page = sample_page();
        page.dialogs.push(SerialRequestTemplate {
            id: "new_scheme".into(),
            card: None,
            label: "新建方案".into(),
            description: String::new(),
            submit_label: "创建".into(),
            confirm: None,
            preview: false,
            fields: vec![SerialRequestField {
                id: "path".into(),
                label: "方案文件".into(),
                kind: SerialFieldKind::File,
                default: String::new(),
                placeholder: String::new(),
                options: vec![],
                min: None,
                max: None,
                step: None,
                visible_when: vec![],
            }],
            actions: vec![],
            table: None,
        });
        page.requests[0].actions = vec![
            SerialRequestAction {
                id: "test_tts".into(),
                label: "测试 TTS".into(),
                icon: Some("volume-2".into()),
                selected: true,
                dialog: None,
                trailing: false,
                reload: false,
                row: Some("row".into()),
                confirm: None,
                header: false,
                icon_only: false,
                primary: false,
            },
            SerialRequestAction {
                id: "open_scheme".into(),
                label: "新建".into(),
                icon: Some("plus".into()),
                selected: false,
                dialog: Some("new_scheme".into()),
                trailing: true,
                reload: true,
                row: None,
                confirm: None,
                header: true,
                icon_only: false,
                primary: false,
            },
        ];
        page.requests[0].table = Some(SerialRequestTable {
            title: "规则列表".into(),
            columns: vec![
                SerialTableColumn {
                    id: "pattern".into(),
                    label: "匹配内容".into(),
                    width: None,
                    mono: true,
                },
                SerialTableColumn {
                    id: "regex".into(),
                    label: "正则".into(),
                    width: Some(48),
                    mono: false,
                },
            ],
            rows: vec![SerialTableRow {
                id: "row_0".into(),
                cells: vec!["abc".into(), "否".into()],
                disabled: false,
                actions: vec![SerialRequestAction {
                    id: "edit_0".into(),
                    label: "编辑".into(),
                    icon: Some("pencil".into()),
                    selected: false,
                    dialog: Some("new_scheme".into()),
                    trailing: false,
                    reload: true,
                    row: None,
                    confirm: None,
                    header: false,
                    icon_only: true,
                    primary: false,
                }],
            }],
            empty: "暂无规则".into(),
            actions: vec![],
        });
        assert!(page.valid(), "{page:?}");
        let mut bad = page.clone();
        bad.requests[0].actions[1].dialog = Some("missing".into());
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.dialogs[0].actions.push(bad.requests[0].actions[0].clone());
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.dialogs[0].card = Some("card".into());
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.dialogs[0].table = bad.requests[0].table.clone();
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.requests[0].table.as_mut().unwrap().rows[0].cells.pop();
        assert!(!bad.valid());
        let mut bad = page.clone();
        let duplicate = bad.requests[0].actions[0].clone();
        bad.requests[0].actions.push(duplicate);
        assert!(!bad.valid());
        let mut bad = page.clone();
        bad.requests[0].table.as_mut().unwrap().rows[0].actions[0].header = true;
        assert!(!bad.valid());
        let mut bad = page;
        let action = &mut bad.requests[0].table.as_mut().unwrap().rows[0].actions[0];
        action.icon = None;
        action.icon_only = true;
        assert!(!bad.valid());
    }

    #[test]
    fn extension_input_and_detection_validation() {
        let input = SerialExtensionInput {
            version: SERIAL_EXTENSION_INPUT_VERSION,
            kind: SerialExtensionKind::Request,
            id: "modbus".into(),
            action: None,
            values: BTreeMap::from([("function".into(), "03".into())]),
        };
        assert!(input.valid());
        assert!(
            SerialExtensionInput {
                action: Some("test_tts".into()),
                ..input.clone()
            }
            .valid()
        );
        assert!(
            !SerialExtensionInput {
                action: Some("bad action".into()),
                ..input.clone()
            }
            .valid()
        );
        assert!(!SerialExtensionInput {
            values: BTreeMap::from([("bad key".into(), "x".into())]),
            ..input
        }
        .valid());

        assert!(ext().detection.unwrap().valid());
        let invalid_detection = SerialDetection {
            title: String::new(),
            rx_patterns: vec![],
            rx_hex_patterns: vec!["FEA".into()],
            usb: vec![],
        };
        assert!(!invalid_detection.valid());
    }
}
