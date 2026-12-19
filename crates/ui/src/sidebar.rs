use super::*;

impl Desktop {
    pub(super) fn connection_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        Self::button(
            cx,
            "connect",
            if self.closing {
                "断开中"
            } else if self.retry.is_some() {
                "取消重连"
            } else if self.active() {
                "断开连接"
            } else {
                "连接串口"
            },
            true,
            |s, _, _| {
                if !s.closing {
                    s.toggle();
                }
            },
        )
    }

    pub(super) fn sidebar(&self, cx: &Context<Self>) -> Div {
        let filter_result = self.filtered_ports();
        let filter_error = filter_result.as_ref().err().cloned();
        let visible_ports = filter_result.unwrap_or_default();
        let visible_count = visible_ports.len();
        let has_results = !visible_ports.is_empty();
        let filter_active = !self.port_filter.include.trim().is_empty()
            || !self.port_filter.exclude.trim().is_empty();
        let mut list = col().gap_1();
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
                    .h(px(42.))
                    .px_2()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if current { 0x2b4028 } else { 0x222832 }))
                    .hover(|d| d.bg(rgb(if current { 0x354a31 } else { 0x2e3947 })))
                    .child(icon(if current { "check" } else { "plug" }))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_color(rgb(if current { GREEN } else { TEXT }))
                                    .child(chosen.clone()),
                            )
                            .child(muted(detail).truncate()),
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
            ($title:literal, $field:ident, $values:expr, $width:expr) => {{
                row()
                    .h(px(28.))
                    .gap_1()
                    .flex_shrink_0()
                    .child(muted($title).w(px(38.)).flex_shrink_0())
                    .children($values.into_iter().enumerate().map(|(i, (label, value))| {
                        Self::button(
                            cx,
                            (stringify!($field), i),
                            label,
                            self.config.$field == value,
                            move |s, _, _| {
                                if !s.active() {
                                    s.config.$field = value;
                                    s.save_local();
                                    s.message.clear();
                                } else {
                                    s.message = "请先断开再修改串口参数".into();
                                }
                            },
                        )
                        .h(px(28.))
                        .w(px($width))
                        .px_0()
                        .flex_shrink_0()
                        .text_size(px(12.))
                    }))
            }};
        }

        let mut panel = col()
            .w(px(252.))
            .flex_shrink_0()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .p_3()
            .gap_1()
            .child(
                row()
                    .justify_between()
                    .child("设备端口")
                    .child(Self::button(
                        cx,
                        "refresh",
                        if self.discovery.refreshing {
                            "扫描中"
                        } else {
                            "刷新"
                        },
                        false,
                        |s, _, cx| s.scan_ports(true, cx),
                    )),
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
                    .truncate()
                    .flex_shrink_0(),
            );
        }
        panel
            .child(
                div()
                    .id("devices")
                    .min_h(px(64.))
                    .overflow_y_scroll()
                    .child(list)
                    .when(!has_results, |d| d.child(muted(empty_message).mt_2())),
            )
            .child(self.connection_button(cx).h(px(34.)).flex_shrink_0())
            .child(muted("波特率").flex_shrink_0())
            .child(div().flex().flex_wrap().gap_1().flex_shrink_0().children(
                BAUD.into_iter().enumerate().map(|(i, baud)| {
                    Self::button(
                        cx,
                        ("rate", i),
                        baud.to_string(),
                        baud == self.config.baud,
                        move |s, _, _| {
                            if !s.active() {
                                s.config.baud = baud;
                                s.save_local();
                                s.message.clear()
                            } else {
                                s.message = "请先断开再修改串口参数".into()
                            }
                        },
                    )
                    .w(px(53.))
                    .px_0()
                    .text_size(px(11.))
                }),
            ))
            .child(local_options!(
                "数据位",
                bits,
                [
                    ("5", DataBits::Five),
                    ("6", DataBits::Six),
                    ("7", DataBits::Seven),
                    ("8", DataBits::Eight)
                ],
                40.
            ))
            .child(local_options!(
                "校验位",
                parity,
                [
                    ("无", Parity::None),
                    ("奇", Parity::Odd),
                    ("偶", Parity::Even)
                ],
                56.
            ))
            .child(local_options!(
                "停止位",
                stop,
                [("1", StopBits::One), ("2", StopBits::Two)],
                58.
            ))
            .child(
                row()
                    .h(px(28.))
                    .gap_1()
                    .flex_shrink_0()
                    .child(muted("流控").w(px(38.)).flex_shrink_0())
                    .child(
                        Self::button(
                            cx,
                            ("flow", 0usize),
                            "无",
                            self.config.flow == FlowControl::None,
                            |s, _, _| {
                                if !s.active() {
                                    s.config.flow = FlowControl::None;
                                    s.save_local();
                                    s.message.clear();
                                } else {
                                    s.message = "请先断开再修改串口参数".into();
                                }
                            },
                        )
                        .h(px(28.))
                        .w(px(40.))
                        .px_0()
                        .text_size(px(12.)),
                    )
                    .child(
                        Self::button(
                            cx,
                            ("flow", 1usize),
                            "RTS/CTS",
                            self.config.flow == FlowControl::Hardware,
                            |s, _, _| {
                                if !s.active() {
                                    s.config.flow = FlowControl::Hardware;
                                    s.save_local();
                                    s.message.clear();
                                } else {
                                    s.message = "请先断开再修改串口参数".into();
                                }
                            },
                        )
                        .h(px(28.))
                        .w(px(60.))
                        .px_0()
                        .text_size(px(12.)),
                    )
                    .child(
                        Self::button(
                            cx,
                            ("flow", 2usize),
                            "XON/XOFF",
                            self.config.flow == FlowControl::Software,
                            |s, _, _| {
                                if !s.active() {
                                    s.config.flow = FlowControl::Software;
                                    s.save_local();
                                    s.message.clear();
                                } else {
                                    s.message = "请先断开再修改串口参数".into();
                                }
                            },
                        )
                        .h(px(28.))
                        .w(px(72.))
                        .px_0()
                        .text_size(px(12.)),
                    ),
            )
    }
}
