use super::*;

impl Desktop {
    pub(super) fn set_idle(&mut self, ms: u64) {
        self.idle_ms = ms;
        self.rebuild_blocks();
        self.text_rows.0.clear();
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
        self.time_mode.column_width(latest)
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
        let (seq, elapsed, timestamp, dir, bytes, block, expanded) = if self.binary {
            let Some(e) = self.events.get(index) else {
                return div().into_any_element();
            };
            (
                e.seq,
                e.elapsed,
                e.timestamp,
                e.dir,
                &*e.bytes,
                None,
                &self.hex_rows,
            )
        } else {
            let Some(b) = self.blocks.blocks().get(index) else {
                return div().into_any_element();
            };
            (
                b.seq,
                b.elapsed,
                b.timestamp,
                b.dir,
                &*b.bytes,
                Some(b),
                &self.text_rows,
            )
        };
        let time_width = self.log_time_width();
        let rx = dir == Direction::Rx;
        let color = if rx { GREEN } else { BLUE };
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
            .py_1()
            .px_3()
            .font_family("Consolas");
        let add_line = |line: usize, text: String, raw: &[u8], offset: usize| {
            let painted = block.and_then(|b| self.colors.line(b, line));
            let text = painted.map_or(text, |p| p.text.clone());
            let open = expanded.0.contains(&(seq, line));
            let mut item = col().id(("line", line)).w_full().child(
                row()
                    .id("toggle")
                    .h(px(22.))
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
                        .w(time_width)
                        .flex_shrink_0()
                        .whitespace_nowrap(),
                    )
                    .child(
                        div()
                            .w(px(18.))
                            .flex_shrink_0()
                            .text_size(px(12.))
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
                        d.child(muted(format!("{} B", bytes.len())).flex_shrink_0())
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.toggle_detail(seq, line);
                        cx.notify();
                    })),
            );
            if open {
                let source = self
                    .events
                    .binary_search_by_key(&seq, |e| e.seq)
                    .ok()
                    .and_then(|index| {
                        let event = &self.events[index];
                        Some(format!(
                            "来源  {}  ·  事务 #{}",
                            event.owner.as_deref()?,
                            event.transaction?
                        ))
                    });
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
                                        move |s, _, _| s.toggle_detail(seq, line),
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
                                .child(self.marked_hex(seq, encoded)),
                        )
                        .when_some(source, |d, s| d.child(muted(s)))
                        .children(self.annotation(seq, offset, raw.len())),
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
    pub(super) fn terminal(&self, cx: &Context<Self>) -> Div {
        let live = !self.archive.replaying();
        let record = self.record_enabled();
        let expanded = self.panel == SerialPanel::Expanded;
        let controls = row()
            .flex_wrap()
            .gap_1()
            .p_3()
            .border_b_1()
            .border_color(rgb(LINE))
            .when(live, |d| {
                d.child(
                    Self::button(
                        cx,
                        "serial-panel",
                        if expanded {
                            "收起参数"
                        } else {
                            "展开参数"
                        },
                        false,
                        |s, _, _| s.panel.toggle(),
                    )
                    .px_2(),
                )
            })
            .when(live && !expanded, |d| d.child(self.connection_button(cx)))
            .child(Self::button(
                cx,
                "text",
                "文本",
                !self.binary,
                |s, _, _| {
                    s.binary = false;

                    if s.follow {
                        s.text_scroll().scroll_to_end();
                    }
                },
            ))
            .child(Self::button(cx, "hex", "HEX", self.binary, |s, _, _| {
                s.binary = true;

                if s.follow {
                    s.hex_scroll.scroll_to_end()
                }
            }))
            .when(live, |d| {
                d.child(
                    Self::button(cx, "record", "记录", record, |s, _, _| {
                        s.toggle_recording()
                    })
                    .bg(gpui::rgb(if record { 0x632732 } else { 0x000000 }))
                    .text_color(gpui::rgb(if record {
                        0xffb5be
                    } else {
                        0xffffff
                    })),
                )
            })
            .when(!self.binary, |d| {
                d.child(muted(if self.idle_ms == 0 {
                    "按读取分块".to_string()
                } else {
                    format!("空闲 {} ms", self.idle_ms)
                }))
            })
            .child(div().flex_1())
            .when(live, |d| {
                d.when_some(self.device_badge(cx), |d, badge| d.child(badge))
                    .child(Self::button(
                        cx,
                        "follow",
                        "跟随",
                        self.follow,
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
                    .child(Self::button(
                        cx,
                        "pause",
                        if self.paused {
                            "继续显示"
                        } else {
                            "暂停显示"
                        },
                        self.paused,
                        |s, _, cx| {
                            s.paused = !s.paused;
                            s.tick(cx)
                        },
                    ))
            })
            .child(Self::button(
                cx,
                "export",
                "导出 ▾",
                self.export_menu,
                |s, _, _| s.export_menu = !s.export_menu,
            ))
            .when(live, |d| {
                d.child(Self::button(cx, "clear", "清屏", false, |s, _, _| {
                    s.clear_log();
                    s.skipped = 0;
                    if let Some(next) = s
                        .terminal_session()
                        .map(|session| session.read(u64::MAX).next)
                    {
                        s.cursor = next
                    }
                }))
            });
        let mut main = col()
            .flex_1()
            .min_w_0()
            .when(!live, |d| d.child(self.replay_controls(cx)))
            .child(controls)
            .when(self.export_menu, |d| d.child(self.export_choices(cx)));
        if live && self.has_extensions() {
            main = main.child(self.extension_toolbar(cx));
        }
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
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .when_some(self.device_floating(cx), |d, floating| d.child(floating))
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
            let mut area = div()
                .flex()
                .flex_1()
                .min_h_0()
                .relative()
                .child(log)
                .when(self.map_len() >= 32, |d| d.child(self.log_map(cx)));
            if live && let Some(floating) = self.device_floating(cx) {
                area = area.child(floating);
            }
            main = main.child(area);
        }
        if !live {
            return main;
        }
        let connected = self.status == Status::Connected && !self.closing;
        let rts_auto = connected && self.config.flow == FlowControl::Hardware;
        let dtr_label = if connected {
            format!("DTR {}", if self.dtr { "高" } else { "低" })
        } else {
            "DTR —".to_string()
        };
        let rts_label = if !connected {
            "RTS —".to_string()
        } else if rts_auto {
            "RTS 自动".to_string()
        } else {
            format!("RTS {}", if self.rts { "高" } else { "低" })
        };
        main.child(
            col()
                .p_3()
                .gap_2()
                .border_t_1()
                .border_color(rgb(LINE))
                .bg(rgb(PANEL))
                .child(
                    row()
                        .flex_wrap()
                        .gap_3()
                        .child(
                            row().gap_2().child(muted("编码")).child(
                                row()
                                    .gap_1()
                                    .p_1()
                                    .rounded_md()
                                    .bg(rgb(0x11161c))
                                    .border_1()
                                    .border_color(rgb(LINE))
                                    .child(Self::segment(
                                        cx,
                                        "tx-text",
                                        "UTF-8",
                                        !self.tx_hex,
                                        true,
                                        |s, _, _| s.tx_hex = false,
                                    ))
                                    .child(Self::segment(
                                        cx,
                                        "tx-hex",
                                        "HEX",
                                        self.tx_hex,
                                        true,
                                        |s, _, _| {
                                            s.tx_hex = true;
                                            s.ending = 0
                                        },
                                    )),
                            ),
                        )
                        .child(
                            row().gap_2().child(muted("控制线")).child(
                                row()
                                    .gap_1()
                                    .p_1()
                                    .rounded_md()
                                    .bg(rgb(0x11161c))
                                    .border_1()
                                    .border_color(rgb(LINE))
                                    .child(Self::segment(
                                        cx,
                                        "tx-dtr",
                                        dtr_label,
                                        connected && self.dtr,
                                        connected,
                                        |s, _, _| s.set_control(uart::ControlLine::Dtr, !s.dtr),
                                    ))
                                    .child(Self::segment(
                                        cx,
                                        "tx-rts",
                                        rts_label,
                                        connected && !rts_auto && self.rts,
                                        connected && !rts_auto,
                                        |s, _, _| s.set_control(uart::ControlLine::Rts, !s.rts),
                                    )),
                            ),
                        )
                        .child(div().flex_1())
                        .child(
                            row().gap_2().child(muted("行尾")).child(
                                row()
                                    .gap_1()
                                    .p_1()
                                    .rounded_md()
                                    .bg(rgb(0x11161c))
                                    .border_1()
                                    .border_color(rgb(LINE))
                                    .children(END.iter().enumerate().map(|(i, (name, _))| {
                                        Self::segment(
                                            cx,
                                            ("end", i),
                                            *name,
                                            i == self.ending,
                                            true,
                                            move |s, _, _| s.ending = i,
                                        )
                                    })),
                            ),
                        ),
                )
                .child(
                    row()
                        .child(div().flex_1().min_w_0().child(Input::new(&self.input)))
                        .child(
                            Self::button(cx, "send", "发送", true, |s, _, cx| s.send(cx))
                                .w(px(82.))
                                .bg(rgb(GREEN))
                                .text_color(rgb(BG)),
                        ),
                ),
        )
    }
}
