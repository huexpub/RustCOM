//! Async decoding of user-selected serial log records through active extensions.
use super::*;
use rustcom_plugin_host::{
    DecodeOutcome, Host, Plugin, SerialDecodeInput, SerialDecodeResult, MAX_DECODE_BYTES,
    SERIAL_DECODE_VERSION,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DecodeStatus {
    Pending,
    Done(SerialDecodeResult),
    /// The decoder declared the record does not belong to its protocol.
    Ignored,
    Failed(String),
}

#[derive(Clone, Debug)]
pub(super) struct DecodeRow {
    pub(super) bytes: Vec<u8>,
    pub(super) seq: u64,
    pub(super) rx: bool,
    pub(super) offset: usize,
    pub(super) line: usize,
    pub(super) states: BTreeMap<String, DecodeStatus>,
}

struct PendingDecode {
    key: (u64, usize),
    plugin: String,
}

struct QueuedDecode {
    key: (u64, usize),
    plugin: String,
    input: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DecodeHighlight {
    pub(super) key: (u64, usize),
    pub(super) plugin: String,
    pub(super) field: usize,
    pub(super) offset: usize,
    pub(super) length: usize,
}

#[derive(Default)]
pub(super) struct Decodes {
    pub(super) rows: BTreeMap<(u64, usize), DecodeRow>,
    pending: HashMap<u64, PendingDecode>,
    queue: VecDeque<QueuedDecode>,
    next_token: u64,
    pub(super) highlight: Option<DecodeHighlight>,
}

impl Decodes {
    pub(super) fn clear(&mut self) {
        self.rows.clear();
        self.pending.clear();
        self.queue.clear();
        self.highlight = None;
    }

    pub(super) fn remove_plugin(&mut self, plugin: &str) {
        for row in self.rows.values_mut() {
            row.states.remove(plugin);
        }
        self.rows.retain(|_, row| !row.states.is_empty());
        self.queue.retain(|queued| queued.plugin != plugin);
        self.pending.retain(|_, pending| pending.plugin != plugin);
        if self
            .highlight
            .as_ref()
            .is_some_and(|highlight| highlight.plugin == plugin)
        {
            self.highlight = None;
        }
    }

    pub(super) fn set_highlight(
        &mut self,
        key: (u64, usize),
        plugin: &str,
        field: usize,
        offset: usize,
        length: usize,
    ) -> bool {
        let next = DecodeHighlight {
            key,
            plugin: plugin.to_owned(),
            field,
            offset,
            length,
        };
        if self.highlight.as_ref() == Some(&next) {
            return false;
        }
        self.highlight = Some(next);
        true
    }

    pub(super) fn clear_highlight(
        &mut self,
        key: (u64, usize),
        plugin: &str,
        field: usize,
    ) -> bool {
        let matches = self.highlight.as_ref().is_some_and(|highlight| {
            highlight.key == key && highlight.plugin == plugin && highlight.field == field
        });
        matches && self.highlight.take().is_some()
    }

    pub(super) fn highlight_span(&self, key: (u64, usize)) -> Option<(usize, usize)> {
        self.highlight
            .as_ref()
            .filter(|highlight| highlight.key == key && highlight.length > 0)
            .map(|highlight| (highlight.offset, highlight.length))
    }

    pub(super) fn row(&self, key: (u64, usize)) -> Option<&DecodeRow> {
        self.rows.get(&key)
    }

    fn set_failed(&mut self, key: (u64, usize), plugin: &str, error: String) {
        if let Some(row) = self.rows.get_mut(&key)
            && let Some(state) = row.states.get_mut(plugin)
        {
            *state = DecodeStatus::Failed(error);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn request(
        &mut self,
        key: (u64, usize),
        seq: u64,
        rx: bool,
        offset: usize,
        line: usize,
        bytes: Vec<u8>,
        active_plugins: &[String],
        force: bool,
    ) -> bool {
        if active_plugins.is_empty() || bytes.is_empty() {
            return false;
        }
        let mut changed = false;
        let reset = force
            || self.rows.get(&key).is_none_or(|row| {
                row.bytes != bytes
                    || row.seq != seq
                    || row.rx != rx
                    || row.offset != offset
                    || row.line != line
            });
        if reset {
            self.rows.insert(
                key,
                DecodeRow {
                    bytes: bytes.clone(),
                    seq,
                    rx,
                    offset,
                    line,
                    states: BTreeMap::new(),
                },
            );
            self.pending.retain(|_, pending| pending.key != key);
            self.queue.retain(|queued| queued.key != key);
            changed = true;
        }
        for plugin in active_plugins {
            let Some(row) = self.rows.get_mut(&key) else {
                break;
            };
            if row.states.contains_key(plugin) {
                continue;
            }
            changed = true;
            if bytes.len() > MAX_DECODE_BYTES {
                row.states.insert(
                    plugin.clone(),
                    DecodeStatus::Failed(format!(
                        "消息 {} B 超过解码上限 {MAX_DECODE_BYTES} B",
                        bytes.len()
                    )),
                );
                continue;
            }
            let input = SerialDecodeInput {
                version: SERIAL_DECODE_VERSION,
                seq,
                rx,
                offset,
                line,
                hex: hex_compact(&bytes),
            };
            match serde_json::to_string(&input) {
                Ok(input) => {
                    row.states.insert(plugin.clone(), DecodeStatus::Pending);
                    self.queue.push_back(QueuedDecode {
                        key,
                        plugin: plugin.clone(),
                        input,
                    });
                }
                Err(error) => {
                    row.states.insert(
                        plugin.clone(),
                        DecodeStatus::Failed(format!("无法构造解码请求：{error}")),
                    );
                }
            }
        }
        changed
    }

    pub(super) fn finish(
        &mut self,
        outcome: DecodeOutcome,
        active: &BTreeSet<String>,
        entries: &[Plugin],
    ) -> bool {
        let Some(pending) = self.pending.remove(&outcome.token) else {
            return false;
        };
        if pending.plugin != outcome.plugin || !active.contains(&outcome.plugin) {
            return false;
        }
        let declared = entries.iter().any(|plugin| {
            plugin.enabled
                && plugin.id == outcome.plugin
                && plugin
                    .serial_extensions
                    .as_ref()
                    .is_some_and(|ext| ext.decode.is_some())
        });
        if !declared {
            return false;
        }
        let status = match outcome.result {
            Ok(result) if !result.applicable => DecodeStatus::Ignored,
            Ok(result) => DecodeStatus::Done(result),
            Err(error) => DecodeStatus::Failed(error),
        };
        let Some(row) = self.rows.get_mut(&pending.key) else {
            return false;
        };
        if !matches!(row.states.get(&outcome.plugin), Some(DecodeStatus::Pending)) {
            return false;
        }
        row.states.insert(outcome.plugin, status);
        true
    }

    pub(super) fn dispatch(&mut self, host: &mut Host, entries: &[Plugin]) {
        let mut deferred = VecDeque::new();
        while let Some(item) = self.queue.pop_front() {
            let Some(entry) = entries
                .iter()
                .find(|plugin| plugin.enabled && plugin.id == item.plugin)
            else {
                self.set_failed(item.key, &item.plugin, "插件未启用".into());
                continue;
            };
            if !entry
                .serial_extensions
                .as_ref()
                .is_some_and(|ext| ext.decode.is_some())
            {
                self.set_failed(item.key, &item.plugin, "插件未声明解码能力".into());
                continue;
            }
            if self
                .pending
                .values()
                .any(|pending| pending.plugin == item.plugin)
                || host.running_for(&item.plugin)
            {
                deferred.push_back(item);
                continue;
            }
            self.next_token = self.next_token.wrapping_add(1).max(1);
            let token = self.next_token;
            match host.invoke_decode(&item.plugin, token, &item.input) {
                Ok(()) => {
                    self.pending.insert(
                        token,
                        PendingDecode {
                            key: item.key,
                            plugin: item.plugin,
                        },
                    );
                }
                Err(error) if error.contains("请等待") => deferred.push_back(item),
                Err(error) => self.set_failed(item.key, &item.plugin, error),
            }
        }
        self.queue = deferred;
    }
}

fn hex_compact(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02X}");
    }
    out
}

impl PluginPage {
    pub(super) fn dispatch_decodes(&mut self) {
        let Self {
            host,
            entries,
            decodes,
            ..
        } = self;
        if let Some(host) = host.as_mut() {
            decodes.dispatch(host, entries);
        }
    }
}

impl Desktop {
    pub(crate) fn active_decode_plugins(&self) -> Vec<String> {
        self.plugins
            .entries
            .iter()
            .filter(|plugin| {
                plugin.enabled
                    && self.plugins.extensions.active.contains(&plugin.id)
                    && plugin
                        .serial_extensions
                        .as_ref()
                        .is_some_and(|ext| ext.decode.is_some())
                    && self.extension_visible(plugin)
            })
            .map(|plugin| plugin.id.clone())
            .collect()
    }

    /// Byte span (block seq, RX?, offset, length) of one displayed text/HEX line.
    pub(crate) fn decode_line_span(
        &self,
        seq: u64,
        line: usize,
    ) -> Option<(u64, Direction, usize, usize)> {
        let index = self.find_block_index(seq)?;
        let block = &self.blocks.blocks()[index];
        if self.binary {
            return (line == 0).then(|| (block.seq, block.dir, 0, block.bytes.len()));
        }
        let mut offset = 0usize;
        for (index, (_, raw)) in block
            .text
            .split('\n')
            .zip(block.raw_lines())
            .take(uart::MAX_VISIBLE_LINES)
            .enumerate()
        {
            if index == line {
                return Some((block.seq, block.dir, offset, raw.len()));
            }
            offset = offset.saturating_add(raw.len());
        }
        if line == uart::MAX_VISIBLE_LINES && offset < block.bytes.len() {
            return Some((block.seq, block.dir, offset, block.bytes.len() - offset));
        }
        None
    }

    pub(crate) fn request_decode(
        &mut self,
        seq: u64,
        line: usize,
        offset: usize,
        len: usize,
        force: bool,
    ) -> bool {
        let Some(index) = self.find_block_index(seq) else {
            return false;
        };
        let (key_seq, dir, bytes) = {
            let block = &self.blocks.blocks()[index];
            let Some(slice) = block.bytes.get(offset..offset.saturating_add(len)) else {
                return false;
            };
            (block.seq, block.dir, slice.to_vec())
        };
        let active = self.active_decode_plugins();
        if active.is_empty() {
            return false;
        }
        let key = (key_seq, line);
        let rx = dir == Direction::Rx;
        let changed =
            self.plugins
                .decodes
                .request(key, key_seq, rx, offset, line, bytes, &active, force);
        self.plugins.dispatch_decodes();
        changed
    }

    pub(crate) fn request_decode_for_open_rows(&mut self) {
        let keys: BTreeSet<(u64, usize)> = if self.binary {
            self.hex_rows.0.iter().copied().collect()
        } else {
            self.text_rows.0.iter().copied().collect()
        };
        for (seq, line) in keys {
            if let Some((_, _, offset, len)) = self.decode_line_span(seq, line) {
                self.request_decode(seq, line, offset, len, false);
            }
        }
    }

    pub(crate) fn clear_decodes(&mut self) {
        self.plugins.decodes.clear();
    }

    /// Render the decoder section attached to an expanded log record.
    pub(crate) fn decode_detail(
        &self,
        key: (u64, usize),
        raw: &[u8],
        cx: &Context<Self>,
    ) -> Option<Div> {
        let active = self.active_decode_plugins();
        if active.is_empty() {
            return None;
        }
        let decoded = self.plugins.decodes.row(key)?;
        if decoded.bytes.as_slice() != raw {
            return None;
        }
        let states: Vec<(String, String, &DecodeStatus)> = active
            .into_iter()
            .filter_map(|plugin| {
                let status = decoded.states.get(&plugin)?;
                if matches!(status, DecodeStatus::Ignored) {
                    return None;
                }
                let name = self
                    .plugins
                    .entries
                    .iter()
                    .find(|entry| entry.id == plugin)
                    .map(|entry| entry.name.clone())
                    .unwrap_or_else(|| plugin.clone());
                Some((name, plugin, status))
            })
            .collect();
        if states.is_empty() {
            return None;
        }
        let (seq, line) = key;
        let offset = decoded.offset;
        let len = decoded.bytes.len();
        let mut section = col()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .items_center()
                    .gap_2()
                    .child(muted("解析"))
                    .child(muted("悬停字段高亮原始字节"))
                    .child(div().flex_1())
                    .child(Self::segment(
                        cx,
                        SharedString::from(format!("decode-refresh-{seq}-{line}")),
                        "重新解析",
                        false,
                        len > 0,
                        move |s, _, _| {
                            s.request_decode(seq, line, offset, len, true);
                        },
                    )),
            );
        for (index, (plugin_name, plugin_id, status)) in states.iter().enumerate() {
            if index > 0 {
                section = section.child(div().h(px(1.)).bg(rgb(LINE)).my_1());
            }
            match status {
                DecodeStatus::Pending => {
                    section = section.child(
                        row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(plugin_name.clone()),
                            )
                            .child(muted("解析中…")),
                    );
                }
                DecodeStatus::Ignored => continue,
                DecodeStatus::Failed(error) => {
                    section = section.child(
                        row()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(plugin_name.clone()),
                            )
                            .child(
                                div()
                                    .text_color(rgb(0xff8989))
                                    .whitespace_normal()
                                    .child(format!("失败 · {error}")),
                            ),
                    );
                }
                DecodeStatus::Done(result) => {
                    let mut block = col().gap_1().child(
                        row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(plugin_name.clone()),
                            )
                            .when(!result.title.trim().is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_color(rgb(BLUE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(result.title.clone()),
                                )
                            }),
                    );
                    if !result.summary.trim().is_empty() {
                        block = block
                            .child(muted(result.summary.clone()).whitespace_normal());
                    }
                    for (field_index, field) in result.fields.iter().enumerate() {
                        let raw_label = field
                            .raw
                            .clone()
                            .filter(|raw| !raw.trim().is_empty())
                            .unwrap_or_else(|| {
                                field
                                    .offset
                                    .map(|offset| {
                                        format!(
                                            "@{offset} · {} B",
                                            field.length.unwrap_or_default()
                                        )
                                    })
                                    .unwrap_or_default()
                            });
                        let mut field_row = row()
                            .id(SharedString::from(format!(
                                "decode-field-{seq}-{line}-{index}-{field_index}"
                            )))
                            .items_start()
                            .gap_2()
                            .px_1()
                            .rounded_sm()
                            .hover(|d| d.bg(rgb(LINE)))
                            .child(
                                div()
                                    .w(px(84.))
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(rgb(DIM))
                                    .whitespace_normal()
                                    .child(field.name.clone()),
                            )
                            .child(
                                div()
                                    .w(px(138.))
                                    .flex_shrink_0()
                                    .font_family("Consolas")
                                    .text_size(px(12.))
                                    .text_color(rgb(BLUE))
                                    .whitespace_normal()
                                    .child(raw_label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .text_color(rgb(TEXT))
                                    .whitespace_normal()
                                    .child(field.value.clone()),
                            );
                        if let (Some(field_offset), Some(field_length)) =
                            (field.offset, field.length)
                            && field_length > 0
                        {
                            let hover_plugin = (*plugin_id).clone();
                            let leave_plugin = (*plugin_id).clone();
                            field_row = field_row
                                .cursor_pointer()
                                .on_hover(cx.listener(
                                    move |s, hovered: &bool, _, cx| {
                                        let changed = if *hovered {
                                            s.plugins.decodes.set_highlight(
                                                (seq, line),
                                                &hover_plugin,
                                                field_index,
                                                field_offset,
                                                field_length,
                                            )
                                        } else {
                                            s.plugins.decodes.clear_highlight(
                                                (seq, line),
                                                &leave_plugin,
                                                field_index,
                                            )
                                        };
                                        if changed {
                                            cx.notify();
                                        }
                                    },
                                ));
                        }
                        block = block.child(field_row);
                    }
                    section = section.child(block);
                }
            }
        }
        Some(section)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustcom_plugin_host::{SerialDecode, SerialExtensions, UiPresentation};

    fn plugin(id: &str, decode: bool) -> Plugin {
        Plugin {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            short_name: None,
            icon: None,
            icon_svg: None,
            version: "0.1.0".into(),
            source: "test".into(),
            enabled: true,
            commands: vec![],
            capabilities: vec![],
            services: vec![],
            inspector: vec![],
            settings: vec![],
            settings_title: None,
            mcp: vec![],
            tab: None,
            groups: vec![],
            serial_extensions: Some(SerialExtensions {
                version: 4,
                observe: false,
                detection: None,
                describe: None,
                preview: None,
                execute: None,
                decode: decode.then(|| SerialDecode {
                    command: "decode_frame".into(),
                }),
            }),
            ui_presentation: UiPresentation::Schema,
            contributes: None,
            ui: None,
        }
    }

    fn result(title: &str) -> SerialDecodeResult {
        SerialDecodeResult {
            version: SERIAL_DECODE_VERSION,
            applicable: true,
            title: title.into(),
            summary: "ok".into(),
            fields: Vec::new(),
        }
    }

    #[core::prelude::v1::test]
    fn decodes_queue_multiple_active_plugins_and_scope_results() {
        let mut decodes = Decodes::default();
        let active: Vec<String> = vec!["a".into(), "b".into()];
        assert!(decodes.request(
            (1, 0),
            1,
            false,
            0,
            0,
            vec![0xFE, 0xA5],
            &active,
            false
        ));
        let row = decodes.row((1, 0)).unwrap();
        assert_eq!(
            row.states.keys().map(String::as_str).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(row
            .states
            .values()
            .all(|state| *state == DecodeStatus::Pending));
        assert_eq!(decodes.queue.len(), 2);

        // Deactivating one plugin removes only its state and pending work.
        decodes.remove_plugin("a");
        let row = decodes.row((1, 0)).unwrap();
        assert_eq!(
            row.states.keys().map(String::as_str).collect::<Vec<_>>(),
            ["b"]
        );
        assert_eq!(decodes.queue.len(), 1);

        // Results are accepted only for an active, still-pending declared decoder.
        let active_set: BTreeSet<String> = ["b".to_string()].into_iter().collect();
        let entries = vec![plugin("a", true), plugin("b", true)];
        decodes.pending.insert(
            2,
            PendingDecode {
                key: (1, 0),
                plugin: "b".into(),
            },
        );
        assert!(!decodes.finish(
            DecodeOutcome {
                plugin: "a".into(),
                token: 1,
                result: Ok(result("a")),
            },
            &active_set,
            &entries,
        ));
        assert!(decodes.finish(
            DecodeOutcome {
                plugin: "b".into(),
                token: 2,
                result: Ok(result("b")),
            },
            &active_set,
            &entries,
        ));
        assert!(matches!(
            decodes.row((1, 0)).unwrap().states.get("b"),
            Some(DecodeStatus::Done(decoded)) if decoded.title == "b"
        ));

        // Results for inactive plugins or undeclared decoders stay pending/ignored.
        assert!(decodes.request(
            (2, 0),
            2,
            true,
            0,
            0,
            vec![0x01],
            &["b".into()],
            false
        ));
        decodes.pending.insert(
            3,
            PendingDecode {
                key: (2, 0),
                plugin: "b".into(),
            },
        );
        assert!(!decodes.finish(
            DecodeOutcome {
                plugin: "b".into(),
                token: 3,
                result: Ok(result("inactive")),
            },
            &BTreeSet::new(),
            &entries,
        ));
        assert!(matches!(
            decodes.row((2, 0)).unwrap().states.get("b"),
            Some(DecodeStatus::Pending)
        ));
        decodes.pending.insert(
            4,
            PendingDecode {
                key: (2, 0),
                plugin: "b".into(),
            },
        );
        let undeclared = vec![plugin("b", false)];
        assert!(!decodes.finish(
            DecodeOutcome {
                plugin: "b".into(),
                token: 4,
                result: Ok(result("undeclared")),
            },
            &active_set,
            &undeclared,
        ));
        assert!(matches!(
            decodes.row((2, 0)).unwrap().states.get("b"),
            Some(DecodeStatus::Pending)
        ));
        decodes.pending.insert(
            5,
            PendingDecode {
                key: (2, 0),
                plugin: "b".into(),
            },
        );
        assert!(decodes.finish(
            DecodeOutcome {
                plugin: "b".into(),
                token: 5,
                result: Ok(result("b2")),
            },
            &active_set,
            &entries,
        ));
        assert!(matches!(
            decodes.row((2, 0)).unwrap().states.get("b"),
            Some(DecodeStatus::Done(decoded)) if decoded.title == "b2"
        ));

        // Re-requesting an already decoded row is a no-op; refresh clears and requeues.
        assert!(!decodes.request(
            (1, 0),
            1,
            false,
            0,
            0,
            vec![0xFE, 0xA5],
            &["b".into()],
            false
        ));
        assert!(decodes.request(
            (1, 0),
            1,
            false,
            0,
            0,
            vec![0xFE, 0xA5],
            &["b".into()],
            true
        ));
        assert!(matches!(
            decodes.row((1, 0)).unwrap().states.get("b"),
            Some(DecodeStatus::Pending)
        ));
    }

    #[core::prelude::v1::test]
    fn oversized_records_fail_locally_without_queueing() {
        let mut decodes = Decodes::default();
        let bytes = vec![0u8; MAX_DECODE_BYTES + 1];
        assert!(decodes.request(
            (9, 0),
            9,
            true,
            0,
            0,
            bytes,
            &["b".into()],
            false
        ));
        assert!(decodes.queue.is_empty());
        assert!(matches!(
            decodes.row((9, 0)).unwrap().states.get("b"),
            Some(DecodeStatus::Failed(error)) if error.contains("超过解码上限")
        ));
    }
}
