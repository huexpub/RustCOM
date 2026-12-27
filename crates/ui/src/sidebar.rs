use super::*;

fn format_summary(config: &Config) -> String {
    let bits = match config.bits {
        DataBits::Five => '5',
        DataBits::Six => '6',
        DataBits::Seven => '7',
        DataBits::Eight => '8',
    };
    let parity = match config.parity {
        Parity::None => 'N',
        Parity::Odd => 'O',
        Parity::Even => 'E',
    };
    let stop = match config.stop {
        StopBits::One => '1',
        StopBits::Two => '2',
    };
    format!("{} · {bits}{parity}{stop}", config.baud)
}

impl Desktop {
    pub(super) fn connection_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let (label, bg, border, fg, hover_bg) = if self.closing {
            ("断开中…", 0x222832, LINE, DIM, 0x222832)
        } else if self.retry.is_some() {
            ("取消重连", 0x382e21, 0x805b32, 0xffcf89, 0x493b22)
        } else if self.active() {
            ("断开连接", 0x3b1f22, 0xef4444, 0xff938b, 0x4c2529)
        } else {
            ("连接串口", 0x2b4028, 0x3f6438, GREEN, 0x34472e)
        };
        row()
            .id("connect")
            .h(px(34.))
            .w_full()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(fg))
            .when(!self.closing, |d| {
                d.cursor_pointer().hover(move |h| h.bg(rgb(hover_bg)))
            })
            .child(label)
            .on_click(cx.listener(|s, _, _, cx| {
                if !s.closing {
                    s.toggle();
                    cx.notify();
                }
            }))
    }

    pub(super) fn sidebar(&self, cx: &Context<Self>) -> Div {
        let filter_result = self.filtered_ports();
        let filter_error = filter_result.as_ref().err().cloned();
        let visible_ports = filter_result.unwrap_or_default();
        let visible_count = visible_ports.len();
        let has_results = !visible_ports.is_empty();
        let filter_active = !self.port_filter.include.trim().is_empty()
            || !self.port_filter.exclude.trim().is_empty();
        let mut list = col().gap(px(4.));
        for (i, port) in visible_ports.into_iter().enumerate() {
            let current = uart::same_port(&port.name, &self.config.port);
            let chosen = port.name.clone();
            let snapshot = self.hub.snapshot(&port.name);
            let detail = match &snapshot {
                Some(snapshot) if snapshot.terminal && !snapshot.plugins.is_empty() => format!(
                    "{} · 串口页 + 插件 {} 个",
                    port.detail(),
                    snapshot.plugins.len()
                ),
                Some(snapshot) if snapshot.terminal => {
                    format!("{} · 串口页正在使用", port.detail())
                }
                Some(snapshot) if !snapshot.plugins.is_empty() => {
                    format!("{} · 插件占用 {} 个", port.detail(), snapshot.plugins.len())
                }
                _ => port.detail(),
            };
            let active_config = self.hub.config(&port.name).cloned();
            list = list.child(
                row()
                    .id(("port", i))
                    .h(px(44.))
                    .px(px(9.))
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(if current { 0x3f6438 } else { LINE }))
                    .bg(rgb(if current { 0x243222 } else { BG }))
                    .hover(|d| {
                        d.bg(rgb(if current { 0x2b4028 } else { 0x222832 }))
                            .border_color(rgb(if current { GREEN } else { 0x364250 }))
                    })
                    .child(
                        icon(if current { "check" } else { "plug" })
                            .size(px(15.))
                            .flex_shrink_0()
                            .text_color(rgb(if current { GREEN } else { DIM })),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(if current {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if current { GREEN } else { TEXT }))
                                    .child(chosen.clone()),
                            )
                            .child(muted(detail).text_size(px(11.)).truncate()),
                    )
                    .on_click(cx.listener(move |s, _, _, _| {
                        if !s.active() {
                            s.message.clear();
                            s.config = if let Some(active) = active_config.clone() {
                                active
                            } else {
                                match s.profiles.get(&chosen) {
                                    Some(saved) => saved.clone(),
                                    None => Config {
                                        port: chosen.clone(),
                                        ..Config::default()
                                    },
                                }
                            };
                        } else {
                            s.message = "请先断开再切换端口".into()
                        }
                    })),
            );
        }
        let empty_message = if self.discovery.refreshing {
            "扫描中…"
        } else if filter_error.is_some() {
            "过滤规则无效，请检查正则表达式"
        } else if filter_active && !has_results {
            "没有符合过滤条件的串口"
        } else {
            "未发现物理串口"
        };

        macro_rules! local_options {
            ($title:literal, $field:ident, $values:expr) => {{
                row()
                    .h(px(28.))
                    .gap_2()
                    .items_center()
                    .flex_shrink_0()
                    .child(muted($title).w(px(40.)).flex_shrink_0())
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .p(px(2.))
                            .gap(px(2.))
                            .rounded_md()
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(LINE))
                            .children($values.into_iter().enumerate().map(|(i, (label, value))| {
                                let selected = self.config.$field == value;
                                row()
                                    .id((stringify!($field), i))
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .justify_center()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_size(px(11.))
                                    .font_weight(if selected {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .bg(rgb(if selected { 0x2b4028 } else { BG }))
                                    .text_color(rgb(if selected { GREEN } else { DIM }))
                                    .when(!selected, |d| {
                                        d.hover(|h| h.bg(rgb(0x222832)).text_color(rgb(TEXT)))
                                    })
                                    .whitespace_nowrap()
                                    .child(label)
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if !s.active() {
                                            s.config.$field = value;
                                            s.save_local();
                                            s.message.clear();
                                        } else {
                                            s.message = "请先断开再修改串口参数".into();
                                        }
                                        cx.notify();
                                    }))
                            })),
                    )
            }};
        }

        let mut baud_grid = col()
            .w_full()
            .p(px(3.))
            .gap(px(2.))
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .flex_shrink_0();
        let all_bauds = self.all_bauds();
        let mut items: Vec<Option<u32>> = all_bauds.into_iter().map(Some).collect();
        items.push(None); // Trailing "+ 自定义" shortcut button
        for (row_idx, chunk) in items.chunks(4).enumerate() {
            let mut r = row().w_full().gap(px(2.));
            for (col_idx, item) in chunk.iter().enumerate() {
                let i = row_idx * 4 + col_idx;
                match *item {
                    Some(baud) => {
                        let selected = baud == self.config.baud;
                        r = r.child(
                            row()
                                .id(("rate", i))
                                .flex_1()
                                .min_w_0()
                                .h(px(25.))
                                .justify_center()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_size(px(11.))
                                .font_family("Consolas")
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .bg(rgb(if selected { 0x2b4028 } else { BG }))
                                .text_color(rgb(if selected { GREEN } else { TEXT }))
                                .when(!selected, |d| {
                                    d.hover(|h| h.bg(rgb(0x222832)).text_color(rgb(TEXT)))
                                })
                                .child(baud.to_string())
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if !s.active() {
                                        s.config.baud = baud;
                                        s.save_local();
                                        s.message.clear();
                                    } else {
                                        s.message = "请先断开再修改串口参数".into();
                                    }
                                    cx.notify();
                                })),
                        );
                    }
                    None => {
                        r = r.child(
                            row()
                                .id("rate-custom-add")
                                .flex_1()
                                .min_w_0()
                                .h(px(25.))
                                .justify_center()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_size(px(11.))
                                .bg(rgb(BG))
                                .text_color(rgb(DIM))
                                .hover(|h| h.bg(rgb(0x222832)).text_color(rgb(GREEN)))
                                .child("+ 自定义")
                                .on_click(cx.listener(|s, _, window, cx| {
                                    s.custom_baud_error = None;
                                    s.custom_baud_modal = true;
                                    s.custom_baud_input.update(cx, |inp, cx| {
                                        inp.set_value("", window, cx);
                                        inp.focus(window, cx);
                                    });
                                    cx.notify();
                                })),
                        );
                    }
                }
            }
            for _ in chunk.len()..4 {
                r = r.child(div().flex_1().min_w_0().h(px(25.)));
            }
            baud_grid = baud_grid.child(r);
        }

        let mut panel = col()
            .w(px(252.))
            .flex_shrink_0()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .p_3()
            .gap_2()
            .child(
                row()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child("设备端口"),
                    )
                    .child(
                        row()
                            .id("refresh")
                            .h(px(24.))
                            .px(px(7.))
                            .gap(px(4.))
                            .rounded_md()
                            .cursor_pointer()
                            .border_1()
                            .border_color(rgb(LINE))
                            .bg(rgb(BG))
                            .text_size(px(11.))
                            .text_color(rgb(DIM))
                            .hover(|d| d.bg(rgb(0x222832)).text_color(rgb(TEXT)))
                            .child(icon("refresh").size(px(12.)).text_color(rgb(DIM)))
                            .child(if self.discovery.refreshing {
                                "扫描中"
                            } else {
                                "刷新"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.scan_ports(true, cx);
                                cx.notify();
                            })),
                    ),
            );
        if let Some(error) = &self.discovery.error {
            panel = panel.child(
                muted(format!("扫描失败，正在重试：{error}"))
                    .truncate()
                    .flex_shrink_0(),
            );
        }
        if self.discovery.missing(&self.config.port) {
            panel = panel.child(
                muted(format!("已选 {}", self.discovery.label(&self.config.port)))
                    .truncate()
                    .flex_shrink_0(),
            );
        }
        if let Some(error) = &filter_error {
            panel = panel.child(
                div()
                    .text_color(rgb(0xffcf89))
                    .text_size(px(12.))
                    .truncate()
                    .flex_shrink_0()
                    .child(format!("正则错误：{}", error)),
            );
        } else if filter_active {
            panel = panel.child(
                muted(format!("过滤生效 · 显示 {} 项", visible_count))
                    .text_size(px(11.))
                    .truncate()
                    .flex_shrink_0(),
            );
        }
        let flow_options = [
            ("无", FlowControl::None, false),
            ("RTS/CTS", FlowControl::Hardware, true),
            ("XON/XOFF", FlowControl::Software, true),
        ];
        panel
            .child(
                div()
                    .id("devices")
                    .min_h(px(64.))
                    .overflow_y_scroll()
                    .child(list)
                    .when(!has_results, |d| d.child(muted(empty_message).mt_2())),
            )
            .child(self.connection_button(cx).flex_shrink_0())
            .child(div().w_full().h(px(1.)).bg(rgb(LINE)).my_1())
            .child(
                col()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .child(
                        row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(DIM))
                                    .child("串口参数"),
                            )
                            .child(
                                row()
                                    .h(px(20.))
                                    .px(px(6.))
                                    .rounded_sm()
                                    .bg(rgb(0x1b2619))
                                    .border_1()
                                    .border_color(rgb(0x3f6438))
                                    .font_family("Consolas")
                                    .text_size(px(11.))
                                    .text_color(rgb(GREEN))
                                    .child(format_summary(&self.config)),
                            ),
                    )
                    .child(muted("波特率").text_size(px(11.)))
                    .child(baud_grid)
                    .child(local_options!(
                        "数据位",
                        bits,
                        [
                            ("5", DataBits::Five),
                            ("6", DataBits::Six),
                            ("7", DataBits::Seven),
                            ("8", DataBits::Eight)
                        ]
                    ))
                    .child(local_options!(
                        "校验位",
                        parity,
                        [
                            ("无", Parity::None),
                            ("奇", Parity::Odd),
                            ("偶", Parity::Even)
                        ]
                    ))
                    .child(local_options!(
                        "停止位",
                        stop,
                        [("1", StopBits::One), ("2", StopBits::Two)]
                    ))
                    .child(
                        row()
                            .h(px(28.))
                            .gap_2()
                            .items_center()
                            .flex_shrink_0()
                            .child(muted("流控").w(px(40.)).flex_shrink_0())
                            .child(
                                row()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(28.))
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded_md()
                                    .bg(rgb(BG))
                                    .border_1()
                                    .border_color(rgb(LINE))
                                    .children(flow_options.into_iter().enumerate().map(
                                        |(i, (label, value, grow))| {
                                            let selected = self.config.flow == value;
                                            row()
                                                .id(("flow", i))
                                                .when(grow, |d| d.flex_1().min_w_0())
                                                .when(!grow, |d| d.w(px(30.)).flex_shrink_0())
                                                .h_full()
                                                .justify_center()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .text_size(px(11.))
                                                .font_weight(if selected {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .bg(rgb(if selected { 0x2b4028 } else { BG }))
                                                .text_color(rgb(if selected { GREEN } else { DIM }))
                                                .when(!selected, |d| {
                                                    d.hover(|h| {
                                                        h.bg(rgb(0x222832)).text_color(rgb(TEXT))
                                                    })
                                                })
                                                .whitespace_nowrap()
                                                .child(label)
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    if !s.active() {
                                                        s.config.flow = value;
                                                        s.save_local();
                                                        s.message.clear();
                                                    } else {
                                                        s.message =
                                                            "请先断开再修改串口参数".into();
                                                    }
                                                    cx.notify();
                                                }))
                                        },
                                    )),
                            ),
                    ),
            )
    }
}
