use super::*;

struct TxResize;

impl Render for TxResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn clamp_tx_height(height: Pixels, viewport_height: Pixels) -> Pixels {
    let max = (viewport_height.as_f32() * TX_MAX_VIEWPORT_FRACTION).max(TX_MIN_HEIGHT);
    height.clamp(px(TX_MIN_HEIGHT), px(max))
}

fn composer_stats(value: &str, hex: bool, ending: &str) -> String {
    let lines = if value.is_empty() {
        0
    } else {
        value.split('\n').count()
    };
    match uart::encode(value, hex, ending) {
        Ok(bytes) if lines > 1 => format!("{} B · {} 行", bytes.len(), lines),
        Ok(bytes) => format!("{} B", bytes.len()),
        Err(_) => "HEX 待完成".into(),
    }
}

pub(super) fn format_hex_input(raw: &str) -> String {
    let digits: Vec<u8> = raw
        .bytes()
        .filter(u8::is_ascii_hexdigit)
        .map(|b| b.to_ascii_uppercase())
        .collect();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 2);
    for (i, digit) in digits.iter().enumerate() {
        if i > 0 && i % 2 == 0 {
            formatted.push(' ');
        }
        formatted.push(*digit as char);
    }
    formatted
}

fn hex_digits_before(raw: &str, offset: usize) -> usize {
    raw.as_bytes()[..offset.min(raw.len())]
        .iter()
        .filter(|b| b.is_ascii_hexdigit())
        .count()
}

fn hex_caret_offset(formatted: &str, digits_before: usize) -> usize {
    let total = formatted
        .bytes()
        .filter(|b| b.is_ascii_hexdigit())
        .count();
    let digits = digits_before.min(total);
    if digits == 0 {
        return 0;
    }
    if digits == total {
        return formatted.len();
    }
    let groups = digits / 2;
    if digits % 2 == 0 {
        3 * groups - 1
    } else {
        3 * groups + 1
    }
}

/// Normalize hex-mode input into uppercase byte pairs separated by one space,
/// mapping the current selection into the formatted text.
pub(super) fn normalized_hex_edit(
    raw: &str,
    selection: std::ops::Range<usize>,
) -> Option<(String, std::ops::Range<usize>)> {
    let formatted = format_hex_input(raw);
    if formatted.as_str() == raw {
        return None;
    }
    let start = hex_digits_before(raw, selection.start);
    let end = hex_digits_before(raw, selection.end);
    let range = hex_caret_offset(&formatted, start)..hex_caret_offset(&formatted, end);
    Some((formatted, range))
}

fn toolbar_separator() -> Div {
    div()
        .w(px(1.))
        .h(px(13.))
        .flex_shrink_0()
        .mx(px(2.))
        .bg(rgb(LINE))
}

impl Desktop {
    pub(super) fn set_idle(&mut self, ms: u64) {
        self.idle_ms = ms;
        self.rebuild_blocks();
        self.text_rows.0.clear();
        self.hex_rows.0.clear();
        if self.follow {
            if self.binary {
                self.hex_scroll.scroll_to_end();
            } else {
                self.text_scroll().scroll_to_end();
            }
        }
    }
    pub(super) fn set_time_mode(&mut self, mode: log_time::TimeMode) {
        self.time_mode = mode;
    }
    pub(super) fn log_time_width(&self) -> Pixels {
        let latest = self
            .events
            .back()
            .map(|event| event.elapsed)
            .into_iter()
            .chain(self.blocks.blocks().back().map(|block| block.elapsed))
            .max()
            .unwrap_or_default();
        px(self.time_mode.column_width(latest).as_f32() * (self.rx_font_size / RX_FONT_DEFAULT))
    }

    fn set_rx_font_size(&mut self, size: f32) {
        let clamped = size.round().clamp(RX_FONT_MIN, RX_FONT_MAX);
        if (self.rx_font_size - clamped).abs() < f32::EPSILON {
            return;
        }
        self.rx_font_size = clamped;
        let len = self.blocks.blocks().len();
        self.block_scroll.reset(len);
        self.hex_scroll.reset(len);
        let _ = self.save_preferences();
    }
    pub(super) fn log_time_text(
        &self,
        elapsed: Duration,
        timestamp: std::time::SystemTime,
    ) -> String {
        log_time::format_time(self.time_mode, elapsed, timestamp)
    }
    fn render_log_item(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let filtered = !self.binary && self.find.only;
        let (index, only_line) = if filtered {
            let Some(&(seq, line)) = self.find.rows.get(index) else {
                return div().into_any_element();
            };
            let Ok(ix) = self.blocks.blocks().binary_search_by_key(&seq, |b| b.seq) else {
                return div().into_any_element();
            };
            (ix, Some(line))
        } else {
            (index, None)
        };
        let Some(record) = self.blocks.blocks().get(index) else {
            return div().into_any_element();
        };
        let seq = record.seq;
        let elapsed = record.elapsed;
        let timestamp = record.timestamp;
        let dir = record.dir;
        let bytes = &*record.bytes;
        let block = (!self.binary).then_some(record);
        let expanded = if self.binary {
            &self.hex_rows
        } else {
            &self.text_rows
        };
        let merged_reads = self.binary.then(|| record.reads());
        let time_width = self.log_time_width();
        let rx = dir == Direction::Rx;
        let color = appearance::direction_color(dir);
        let font_size = self.rx_font_size;
        let meta_size = (font_size - 1.).max(10.);
        let row_height = (font_size + 9.).round();
        let mut body = col()
            .id((
                "record",
                if filtered {
                    index * uart::MAX_VISIBLE_LINES + only_line.unwrap()
                } else {
                    seq as usize
                },
            ))
            .w_full()
            .px_3()
            .font_family("Consolas")
            .text_size(px(font_size));
        let add_line = |line: usize, text: String, raw: &[u8], offset: usize| {
            let painted = block.and_then(|b| self.colors.line(b, line));
            let text = painted.map_or(text, |p| p.text.clone());
            let open = expanded.0.contains(&(seq, line));
            let line_len = raw.len();
            let mut item = col().id(("line", line)).w_full().child(
                row()
                    .id("toggle")
                    .h(px(row_height))
                    .gap_1()
                    .cursor_pointer()
                    .when(open, |d| d.bg(rgb(LINE)))
                    .hover(|d| d.bg(rgb(0x222832)))
                    .child(
                        muted(if line == 0 || filtered {
                            self.log_time_text(elapsed, timestamp)
                        } else {
                            String::new()
                        })
                        .text_size(px(meta_size))
                        .w(time_width)
                        .flex_shrink_0()
                        .whitespace_nowrap(),
                    )
                    .child(
                        div()
                            .w(px((font_size * 1.45).round()))
                            .flex_shrink_0()
                            .text_size(px(meta_size))
                            .text_color(rgb(color))
                            .whitespace_nowrap()
                            .child(if line != 0 && !filtered {
                                ""
                            } else if rx {
                                "RX"
                            } else {
                                "TX"
                            }),
                    )
                    .child(
                        muted(if open { "−" } else { "+" })
                            .text_size(px(meta_size))
                            .w(px(12.))
                            .flex_shrink_0()
                            .whitespace_nowrap(),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(colors::styled(
                        &text,
                        painted,
                        self.find.current,
                    )))
                    .when(line == 0, |d| {
                        d.child(
                            muted(format!("{} B", bytes.len()))
                                .text_size(px(meta_size))
                                .flex_shrink_0(),
                        )
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.toggle_detail(seq, line) {
                            s.request_decode(seq, line, offset, line_len, false);
                        }
                        cx.notify();
                    })),
            );
            if open {
                let mut source_parts = Vec::new();
                if let Ok(index) = self.events.binary_search_by_key(&seq, |e| e.seq) {
                    let event = &self.events[index];
                    if let Some(owner) = event.owner.as_deref() {
                        source_parts.push(format!("来源  {owner}"));
                    }
                    if let Some(transaction) = event.transaction {
                        source_parts.push(format!("事务 #{transaction}"));
                    }
                }
                if let Some(reads) = merged_reads.filter(|&reads| reads > 1) {
                    source_parts.push(format!("合并 {reads} 次读取"));
                }
                let source = (!source_parts.is_empty()).then(|| source_parts.join("  ·  "));
                let len = raw.len();
                let encoded = hex(raw);
                let copy = encoded.clone();
                item = item.child(
                    col()
                        .ml(time_width)
                        .my_1()
                        .px_3()
                        .py_1()
                        .gap_1()
                        .bg(rgb(PANEL))
                        .border_l_2()
                        .border_color(rgb(color))
                        .child(
                            row()
                                .flex_wrap()
                                .child(muted(format!("HEX  ·  {} B", raw.len())))
                                .child(Self::segment(
                                    cx,
                                    "mark",
                                    "加书签",
                                    false,
                                    len > 0,
                                    move |s, _, _| s.add_mark(seq, offset, len),
                                ))
                                .child(div().flex_1())
                                .when(!self.binary && line < uart::MAX_VISIBLE_LINES, |d| {
                                    d.child(
                                        Self::button(
                                            cx,
                                            "copy-text",
                                            "复制文本",
                                            false,
                                            move |s, _, cx| {
                                                s.message = "文本已复制".into();
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    text.clone(),
                                                ))
                                            },
                                        )
                                        .px_2()
                                        .h(px(24.))
                                        .text_size(px(12.)),
                                    )
                                })
                                .child(
                                    Self::button(
                                        cx,
                                        "copy-hex",
                                        "复制 HEX",
                                        false,
                                        move |s, _, cx| {
                                            s.message = "HEX 已复制".into();
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy.clone(),
                                            ))
                                        },
                                    )
                                    .px_2()
                                    .h(px(24.))
                                    .text_size(px(12.)),
                                )
                                .child(
                                    Self::button(
                                        cx,
                                        "collapse",
                                        "收起",
                                        false,
                                        move |s, _, _| {
                                            s.toggle_detail(seq, line);
                                        },
                                    )
                                    .px_2()
                                    .h(px(24.))
                                    .text_size(px(12.)),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(px(13.))
                                .whitespace_normal()
                                .child(self.marked_hex(
                                    record,
                                    encoded,
                                    self.plugins.decode_highlight_span((seq, line)),
                                )),
                        )
                        .when_some(source, |d, s| d.child(muted(s)))
                        .children(self.annotation(seq, offset, raw.len()))
                        .when_some(
                            self.decode_detail((seq, line), raw, cx),
                            |d, decode| d.child(decode),
                        ),
                );
            }
            item
        };
        if let Some(block) = block {
            let mut consumed = 0;
            for (i, (text, raw)) in block
                .text
                .split('\n')
                .zip(block.raw_lines())
                .take(uart::MAX_VISIBLE_LINES)
                .enumerate()
            {
                if only_line.is_none_or(|line| line == i) {
                    body = body.child(add_line(i, text.to_owned(), raw, consumed));
                }
                if only_line == Some(i) {
                    break;
                }
                consumed += raw.len();
            }
            if !filtered && consumed < bytes.len() {
                body = body.child(add_line(
                    uart::MAX_VISIBLE_LINES,
                    format!(
                        "… 其余 {} 行，点击查看 HEX",
                        block.line_count() - uart::MAX_VISIBLE_LINES
                    ),
                    &bytes[consumed..],
                    consumed,
                ));
            }
        } else {
            body = body.child(add_line(0, hex(bytes), bytes, 0));
        }
        body.into_any_element()
    }
    fn composer_tool_button(
        cx: &Context<Self>,
        id: &'static str,
        icon_name: &'static str,
        selected: bool,
        enabled: bool,
        tooltip: impl Into<SharedString>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let tooltip = tooltip.into();
        let base = div()
            .id(id)
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .when(selected, |d| d.bg(rgb(0x2b4028)))
            .child(icon(icon_name).size(px(14.)).text_color(rgb(if !enabled {
                0x667382
            } else if selected {
                GREEN
            } else {
                TEXT
            })))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx));
        if enabled {
            let hover_bg = if selected { 0x34472e } else { 0x222832 };
            base.cursor_pointer()
                .hover(move |d| d.bg(rgb(hover_bg)))
                .on_click(cx.listener(move |s, _, window, cx| {
                    action(s, window, cx);
                    cx.notify();
                }))
        } else {
            base.opacity(0.5)
        }
    }

    /// Reserved trailing slot for plugin-injected toolbar icons. Plugin actions
    /// can add their own buttons and tooltips to the same horizontal toolbar.
    fn composer_plugin_actions(&self, _cx: &Context<Self>) -> Vec<Div> {
        Vec::new()
    }

    fn receive_tool_button(
        cx: &Context<Self>,
        id: &'static str,
        icon_name: &'static str,
        label: impl Into<SharedString>,
        bg: Option<u32>,
        fg: u32,
        hover_bg: u32,
        hover_fg: u32,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let mut base = row()
            .id(id)
            .h(px(26.))
            .px(px(8.))
            .gap(px(4.))
            .rounded_md()
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(rgb(fg))
            .whitespace_nowrap()
            .child(icon(icon_name).size(px(13.)).text_color(rgb(fg)))
            .child(label.into())
            .hover(move |d| d.bg(rgb(hover_bg)).text_color(rgb(hover_fg)))
            .on_click(cx.listener(move |s, _, w, cx| {
                action(s, w, cx);
                cx.notify();
            }));
        if let Some(bg) = bg {
            base = base.bg(rgb(bg));
        }
        base
    }

    pub(super) fn terminal(&self, window: &Window, cx: &Context<Self>) -> Div {
        let live = !self.archive.replaying();
        let record = self.record_enabled();
        let mode_segment = row()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .id("text")
                    .h(px(24.))
                    .px(px(8.))
                    .gap(px(4.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(if !self.binary {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .bg(rgb(if !self.binary { 0x2b4028 } else { PANEL }))
                    .text_color(rgb(if !self.binary { GREEN } else { DIM }))
                    .when(self.binary, |d| {
                        d.hover(|h| h.bg(rgb(0x222832)).text_color(rgb(TEXT)))
                    })
                    .child(
                        icon("type")
                            .size(px(13.))
                            .text_color(rgb(if !self.binary { GREEN } else { DIM })),
                    )
                    .child("文本")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.binary = false;
                        if s.follow {
                            s.text_scroll().scroll_to_end();
                        }
                        cx.notify();
                    })),
            )
            .child(
                row()
                    .id("hex")
                    .h(px(24.))
                    .px(px(8.))
                    .gap(px(4.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(if self.binary {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .bg(rgb(if self.binary { 0x2b4028 } else { PANEL }))
                    .text_color(rgb(if self.binary { GREEN } else { DIM }))
                    .when(!self.binary, |d| {
                        d.hover(|h| h.bg(rgb(0x222832)).text_color(rgb(TEXT)))
                    })
                    .child(
                        icon("binary")
                            .size(px(13.))
                            .text_color(rgb(if self.binary { GREEN } else { DIM })),
                    )
                    .child("HEX")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.binary = true;
                        if s.follow {
                            s.hex_scroll.scroll_to_end();
                        }
                        cx.notify();
                    })),
            )
            .when(live, |d| {
                d.child(div().w(px(1.)).h(px(14.)).mx(px(1.)).bg(rgb(LINE)))
                    .child(
                        row()
                            .id("record")
                            .h(px(24.))
                            .px(px(8.))
                            .gap(px(4.))
                            .rounded_sm()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(if record {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .bg(rgb(if record { 0x3b1f22 } else { PANEL }))
                            .text_color(rgb(if record { 0xff938b } else { DIM }))
                            .hover(move |h| {
                                h.bg(rgb(if record { 0x4c2529 } else { 0x222832 }))
                                    .text_color(rgb(if record { 0xff938b } else { TEXT }))
                            })
                            .child(
                                icon("circle-dot")
                                    .size(px(13.))
                                    .text_color(rgb(if record { 0xef4444 } else { DIM })),
                            )
                            .child("记录")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.toggle_recording();
                                cx.notify();
                            })),
                    )
            });
        let font_stepper = row()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .id("rx-font-dec")
                    .size(px(22.))
                    .justify_center()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|h| h.bg(rgb(0x222832)))
                    .child(icon("minus").size(px(12.)).text_color(rgb(
                        if self.rx_font_size > RX_FONT_MIN {
                            TEXT
                        } else {
                            0x667382
                        },
                    )))
                    .tooltip(|w, cx| Tooltip::new("缩小接收区字体").build(w, cx))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.set_rx_font_size(s.rx_font_size - 1.);
                        cx.notify();
                    })),
            )
            .child(div().w(px(1.)).h(px(12.)).bg(rgb(LINE)))
            .child(
                row()
                    .id("rx-font-inc")
                    .size(px(22.))
                    .justify_center()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|h| h.bg(rgb(0x222832)))
                    .child(icon("plus").size(px(12.)).text_color(rgb(
                        if self.rx_font_size < RX_FONT_MAX {
                            TEXT
                        } else {
                            0x667382
                        },
                    )))
                    .tooltip(|w, cx| Tooltip::new("放大接收区字体").build(w, cx))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.set_rx_font_size(s.rx_font_size + 1.);
                        cx.notify();
                    })),
            );
        let controls = row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py(px(6.))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(mode_segment)
            .child(
                row()
                    .h(px(22.))
                    .px(px(7.))
                    .gap(px(4.))
                    .rounded_full()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(icon("clock").size(px(11.)).text_color(rgb(DIM)))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(DIM))
                            .whitespace_nowrap()
                            .child(if self.idle_ms == 0 {
                                "按读取分块".to_string()
                            } else {
                                format!("空闲 {} ms", self.idle_ms)
                            }),
                    ),
            )
            .child(div().flex_1())
            .when(live, |d| {
                d.child(Self::receive_tool_button(
                    cx,
                    "follow",
                    "arrow-down-to-line",
                    "跟随",
                    self.follow.then_some(0x2b4028),
                    if self.follow { GREEN } else { DIM },
                    if self.follow { 0x34472e } else { 0x222832 },
                    if self.follow { GREEN } else { TEXT },
                    |s, _, _| {
                        s.follow = !s.follow;
                        if s.follow {
                            if s.binary {
                                s.hex_scroll.scroll_to_end();
                            } else {
                                s.text_scroll().scroll_to_end();
                            }
                        }
                    },
                ))
                .child(Self::receive_tool_button(
                    cx,
                    "pause",
                    if self.paused { "play" } else { "pause" },
                    if self.paused {
                        "继续显示"
                    } else {
                        "暂停显示"
                    },
                    self.paused.then_some(0x382e21),
                    if self.paused { 0xffcf89 } else { TEXT },
                    if self.paused { 0x493b22 } else { 0x222832 },
                    if self.paused { 0xffcf89 } else { TEXT },
                    |s, _, cx| {
                        s.paused = !s.paused;
                        s.tick(cx)
                    },
                ))
                .child(toolbar_separator())
            })
            .child(font_stepper)
            .child(toolbar_separator())
            .child(Self::receive_tool_button(
                cx,
                "export",
                "download",
                "导出",
                self.export_menu.then_some(0x25313a),
                if self.export_menu { BLUE } else { TEXT },
                0x222832,
                if self.export_menu { BLUE } else { TEXT },
                |s, _, _| s.export_menu = !s.export_menu,
            ))
            .when(live, |d| {
                d.child(Self::receive_tool_button(
                    cx,
                    "clear",
                    "trash",
                    "清屏",
                    None,
                    DIM,
                    0x3b1f22,
                    0xff938b,
                    |s, _, _| {
                        s.clear_log();
                        s.skipped = 0;
                        if let Some(next) = s
                            .terminal_session()
                            .map(|session| session.read(u64::MAX).next)
                        {
                            s.cursor = next
                        }
                    },
                ))
            });
        let mut main = col()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!live, |d| d.child(self.replay_controls(cx)))
            .child(controls);
        if self.find.only && !self.binary {
            main = main.child(
                row()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .child(muted(format!("已过滤 · {} 行", self.find.rows.len())))
                    .child(Self::segment(
                        cx,
                        "all-lines",
                        "显示全部",
                        false,
                        true,
                        |s, _, _| s.toggle_filter(),
                    )),
            );
        }
        if self.events.is_empty() {
            main = main.child(
                col()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        div()
                            .text_color(rgb(GREEN))
                            .child(icon("radio").size(px(36.)).text_color(rgb(GREEN))),
                    )
                    .child(if self.active() {
                        "等待串口数据"
                    } else {
                        "选择端口并连接"
                    })
                    .child(muted(if self.config.port == uart::DEMO {
                        "模拟回环会原样返回发送的字节，可用于离线测试"
                    } else {
                        "在左侧选择端口和波特率，更多参数可在设置中修改"
                    })),
            );
        } else {
            let scroll = if self.binary {
                &self.hex_scroll
            } else {
                self.text_scroll()
            };
            let log = gpui::list(
                scroll.clone(),
                cx.processor(|s, index: usize, _, cx| s.render_log_item(index, cx)),
            )
            .flex_1()
            .min_w_0()
            .h_full();
            let area = div()
                .flex()
                .flex_1()
                .min_h_0()
                .relative()
                .child(log)
                .when(self.map_len() >= 32, |d| d.child(self.log_map(cx)));
            main = main.child(area);
        }
        if !live {
            return main.when(self.export_menu, |d| d.child(self.export_dialog(cx)));
        }
        let connected = self.status == Status::Connected && !self.closing;
        let rts_auto = connected && self.config.flow == FlowControl::Hardware;
        let tx_height = clamp_tx_height(self.tx_height, window.viewport_size().height);
        let input_value = self.input.read(cx).value();
        let stats = composer_stats(
            &input_value,
            self.tx_hex,
            END.get(self.ending).map_or("", |ending| ending.1),
        );
        let splitter = div()
            .id("tx-splitter")
            .flex()
            .justify_center()
            .items_center()
            .h(px(5.))
            .w_full()
            .flex_shrink_0()
            .cursor_row_resize()
            .bg(rgb(LINE))
            .hover(|d| d.bg(rgb(GREEN)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    s.tx_resize_origin = Some((
                        event.position.y,
                        clamp_tx_height(s.tx_height, window.viewport_size().height),
                    ));
                    cx.notify();
                }),
            )
            .on_drag(TxResize, |_, _, _, cx| cx.new(|_| TxResize))
            .on_drag_move(
                cx.listener(|s, event: &DragMoveEvent<TxResize>, window, cx| {
                    let Some((start_y, start_height)) = s.tx_resize_origin else {
                        return;
                    };
                    let next = start_height + (start_y - event.event.position.y);
                    s.tx_height = clamp_tx_height(next, window.viewport_size().height);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(34.))
                    .h(px(2.))
                    .rounded_full()
                    .bg(rgb(0x667382)),
            );
        let dtr_high = connected && self.dtr;
        let rts_high = connected && self.rts;
        let dtr_tip = if !connected {
            "DTR · 未连接".to_string()
        } else if dtr_high {
            "DTR · 高电平（点击切换）".to_string()
        } else {
            "DTR · 低电平（点击切换）".to_string()
        };
        let rts_tip = if !connected {
            "RTS · 未连接".to_string()
        } else if rts_auto {
            "RTS · 自动（RTS/CTS）".to_string()
        } else if rts_high {
            "RTS · 高电平（点击切换）".to_string()
        } else {
            "RTS · 低电平（点击切换）".to_string()
        };
        let plugin_actions = self.composer_plugin_actions(cx);
        let mut toolbar = row()
            .gap(px(2.))
            .items_center()
            .px(px(4.))
            .py(px(2.))
            .rounded_lg()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .shadow_md()
            .child(Self::composer_tool_button(
                cx,
                "tx-encoding-utf8",
                "type",
                !self.tx_hex,
                true,
                "UTF-8 文本",
                |s, window, cx| s.set_tx_hex(false, window, cx),
            ))
            .child(Self::composer_tool_button(
                cx,
                "tx-encoding-hex",
                "binary",
                self.tx_hex,
                true,
                "HEX 字节",
                |s, window, cx| s.set_tx_hex(true, window, cx),
            ))
            .child(toolbar_separator());
        let ending_ids = [
            "tx-ending-none",
            "tx-ending-lf",
            "tx-ending-cr",
            "tx-ending-crlf",
        ];
        let ending_icons = [
            "ban",
            "arrow-down-to-line",
            "arrow-left-to-line",
            "corner-down-left",
        ];
        let ending_tips = [
            "行尾：无（不追加）",
            "行尾：LF（\\n）",
            "行尾：CR（\\r）",
            "行尾：CRLF（\\r\\n）",
        ];
        for i in 0..END.len() {
            toolbar = toolbar.child(Self::composer_tool_button(
                cx,
                ending_ids[i],
                ending_icons[i],
                i == self.ending,
                true,
                ending_tips[i],
                move |s, _, _| s.ending = i,
            ));
        }
        toolbar = toolbar
            .child(toolbar_separator())
            .child(Self::composer_tool_button(
                cx,
                "tx-line-dtr",
                "power",
                dtr_high,
                connected,
                dtr_tip,
                |s, _, _| s.set_control(uart::ControlLine::Dtr, !s.dtr),
            ))
            .child(Self::composer_tool_button(
                cx,
                "tx-line-rts",
                "radio-tower",
                rts_high || rts_auto,
                connected && !rts_auto,
                rts_tip,
                |s, _, _| s.set_control(uart::ControlLine::Rts, !s.rts),
            ));
        if !plugin_actions.is_empty() {
            toolbar = toolbar
                .child(toolbar_separator())
                .child(row().gap(px(2.)).children(plugin_actions));
        }
        toolbar = toolbar
            .child(toolbar_separator())
            .child(
                muted(stats)
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .px(px(2.))
                    .text_size(px(12.)),
            )
            .child(
                Self::button(cx, "send", "发送 ↵", true, |s, window, cx| {
                    s.send_from_ui(window, cx)
                })
                .w(px(64.))
                .h(px(24.))
                .px_2()
                .text_size(px(12.))
                .bg(rgb(GREEN))
                .text_color(rgb(BG))
                .tooltip(|window, cx| Tooltip::new("发送（Enter）").build(window, cx)),
            );
        let toolbar_row = row().w_full().flex_shrink_0().justify_start().child(toolbar);
        let editor = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .bordered(false)
                    .size_full()
                    .font_family("Consolas")
                    .text_size(px(13.)),
            );
        let composer = col()
            .flex_1()
            .min_h_0()
            .px_3()
            .pt(px(6.))
            .pb(px(8.))
            .gap(px(6.))
            .bg(rgb(PANEL))
            .child(toolbar_row)
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap_2()
                    .child(
                        div()
                            .w(px(12.))
                            .flex_shrink_0()
                            .pt(px(3.))
                            .font_family("Consolas")
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if connected { GREEN } else { DIM }))
                            .child(">"),
                    )
                    .child(editor),
            );
        main.child(
            col()
                .h(tx_height)
                .w_full()
                .flex_shrink_0()
                .overflow_hidden()
                .bg(rgb(PANEL))
                .child(splitter)
                .child(composer),
        )
        .when(self.export_menu, |d| d.child(self.export_dialog(cx)))
    }
}

#[cfg(test)]
mod composer_tests {
    use super::{clamp_tx_height, composer_stats, format_hex_input, normalized_hex_edit};
    use crate::assets::AppAssets;
    use gpui::{AssetSource as _, px};

    #[test]
    fn composer_stats_tracks_payload_lines_and_pending_hex() {
        assert_eq!(composer_stats("", false, ""), "0 B");
        assert_eq!(composer_stats("", false, "\n"), "1 B");
        assert_eq!(composer_stats("AT\nOK", false, "\r\n"), "7 B · 2 行");
        assert_eq!(composer_stats("01 03\n00 00", true, ""), "4 B · 2 行");
        assert_eq!(composer_stats("00 00", true, ""), "2 B");
        assert_eq!(composer_stats("0G", true, ""), "HEX 待完成");
    }

    #[test]
    fn hex_input_formats_strict_spaced_bytes_and_maps_caret() {
        assert_eq!(format_hex_input(""), "");
        assert_eq!(format_hex_input("0"), "0");
        assert_eq!(format_hex_input("000"), "00 0");
        assert_eq!(format_hex_input("0000"), "00 00");
        assert_eq!(format_hex_input("0G0f-11"), "00 F1 1");
        assert_eq!(format_hex_input("01 03\n00 00"), "01 03 00 00");
        assert_eq!(format_hex_input("---"), "");
        assert_eq!(normalized_hex_edit("0000", 4..4).unwrap(), ("00 00".into(), 5..5));
        assert_eq!(normalized_hex_edit("000", 1..1).unwrap(), ("00 0".into(), 1..1));
        assert_eq!(normalized_hex_edit("000", 2..2).unwrap(), ("00 0".into(), 2..2));
        assert_eq!(normalized_hex_edit("000", 3..3).unwrap(), ("00 0".into(), 4..4));
        assert_eq!(normalized_hex_edit("00-ff", 5..5).unwrap(), ("00 FF".into(), 5..5));
        assert_eq!(normalized_hex_edit("00 00", 5..5), None);
        assert!(normalized_hex_edit("---", 3..3).unwrap().0.is_empty());
    }

    #[test]
    fn tx_height_clamps_to_both_pane_bounds() {
        let viewport = px(760.);
        assert_eq!(clamp_tx_height(px(20.), viewport).as_f32(), 118.);
        assert_eq!(clamp_tx_height(px(300.), viewport).as_f32(), 300.);
        assert!((clamp_tx_height(px(2000.), viewport).as_f32() - 760. * 0.62).abs() < 0.01);
        assert_eq!(clamp_tx_height(px(2000.), px(100.)).as_f32(), 118.);
    }

    #[test]
    fn composer_toolbar_icons_are_available() {
        for icon in [
            "type",
            "binary",
            "ban",
            "arrow-down-to-line",
            "arrow-left-to-line",
            "corner-down-left",
            "power",
            "radio-tower",
        ] {
            let path = format!("icons/{icon}.svg");
            assert!(
                AppAssets.load(&path).is_ok_and(|asset| asset.is_some()),
                "missing {path}"
            );
        }
    }
}
