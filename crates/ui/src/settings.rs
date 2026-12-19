use super::*;

impl Desktop {
    pub(super) fn settings(&self, cx: &Context<Self>) -> Div {
        let tabs = [
            (SettingsTab::Filter, "串口过滤"),
            (SettingsTab::Display, "接收显示"),
        ];
        let pane = match self.settings_tab {
            SettingsTab::Filter => self.settings_filter(cx),
            SettingsTab::Display => self.settings_display(cx),
        };
        col()
            .flex_1()
            .min_w_0()
            .p_6()
            .gap_4()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child("全局设置"),
            )
            .child(
                col()
                    .gap_2()
                    .child(
                        row().gap_1().child(
                            Self::button(
                                cx,
                                "settings-serial-category",
                                "串口设置",
                                true,
                                |_, _, _| {},
                            )
                            .h(px(34.))
                            .px_6(),
                        ),
                    )
                    .child(
                        row()
                            .pl(px(16.))
                            .gap_1()
                            .children(tabs.into_iter().enumerate().map(|(i, (tab, label))| {
                                Self::button(
                                    cx,
                                    ("settings-tab", i),
                                    label,
                                    self.settings_tab == tab,
                                    move |s, _, _| s.settings_tab = tab,
                                )
                                .h(px(32.))
                                .px_5()
                            })),
                    )
                    .child(div().w_full().h(px(1.)).bg(rgb(LINE))),
            )
            .child(pane)
    }
    fn settings_filter(&self, cx: &Context<Self>) -> Div {
        let filter_result = self.filtered_ports();
        let error = filter_result.as_ref().err().cloned();
        let matched = filter_result.unwrap_or_default();
        let physical_count = matched.iter().filter(|p| p.name != uart::DEMO).count();
        let demo_shown = matched.iter().any(|p| p.name == uart::DEMO);
        let mut matched_list = col().gap_2();
        for port in &matched {
            let vendor = if port.manufacturer.trim().is_empty() {
                "厂商未知".to_string()
            } else {
                port.manufacturer.clone()
            };
            matched_list = matched_list.child(
                row()
                    .gap_3()
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .font_family("Consolas")
                            .text_color(rgb(GREEN))
                            .child(port.name.clone()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(port.detail()))
                    .child(muted(format!("{} · {}", port.type_label(), vendor))),
            );
        }
        if matched.is_empty() {
            matched_list = matched_list.child(muted(if self.discovery.refreshing {
                "正在扫描串口…"
            } else if self.discovery.ports.is_empty() {
                "（尚未发现物理端口）"
            } else {
                "（没有匹配的端口）"
            }));
        }
        col()
            .gap_3()
            .child(div().text_lg().child("串口过滤"))
            .child(muted(
                "按设备名称、厂商、类型、硬件 ID 的正则表达式过滤“串口”页的端口列表，不区分大小写。包含规则须命中且排除规则不得命中；留空表示不限制。",
            ))
            .child(muted(
                "匹配范围：端口名、Windows 设备友好名称、厂商、USB VID/PID、实例 ID（如 BTHENUM、VID_1A86）。",
            ))
            .child(
                col()
                    .gap_1()
                    .child(muted("包含正则（可选）"))
                    .child(
                        div()
                            .w(px(620.))
                            .max_w_full()
                            .child(Input::new(&self.filter_include)),
                    ),
            )
            .child(
                col()
                    .gap_1()
                    .child(muted("排除正则（可选）"))
                    .child(
                        div()
                            .w(px(620.))
                            .max_w_full()
                            .child(Input::new(&self.filter_exclude)),
                    ),
            )
            .child(
                row()
                    .gap_2()
                    .child(Self::button(
                        cx,
                        "preset-wch",
                        "包含 WCH",
                        false,
                        |s, w, cx| {
                            s.set_filter("WCH|VID_1A86".into(), s.port_filter.exclude.clone(), w, cx)
                        },
                    ))
                    .child(Self::button(
                        cx,
                        "preset-exclude-bt",
                        "排除蓝牙",
                        self.port_filter.exclude == EXCLUDE_BLUETOOTH,
                        |s, w, cx| {
                            s.set_filter(
                                s.port_filter.include.clone(),
                                EXCLUDE_BLUETOOTH.into(),
                                w,
                                cx,
                            )
                        },
                    ))
                    .child(Self::button(
                        cx,
                        "clear-filter",
                        "清空过滤",
                        false,
                        |s, w, cx| s.set_filter(String::new(), String::new(), w, cx),
                    )),
            )
            .when_some(error.clone(), |d, err| {
                d.child(
                    row()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(0x805b32))
                        .bg(rgb(0x382e21))
                        .p_3()
                        .text_color(rgb(0xffcf89))
                        .child(format!("正则表达式无效：{err}")),
                )
            })
            .child(
                col()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(PANEL))
                    .p_4()
                    .child(
                        row()
                            .child(muted(if error.is_some() {
                                "设备预览（过滤规则无效时暂不显示）".to_string()
                            } else {
                                format!("设备预览：物理端口 {} / {} 可见", physical_count, self.discovery.ports.len())
                            }))
                            .child(div().flex_1())
                            .child(muted(format!(
                                "模拟回环：{}",
                                if demo_shown { "显示" } else { "隐藏" }
                            ))),
                    )
                    .children(self.discovery.error.as_ref().map(|err| muted(format!("扫描失败，正在重试：{err}"))))
                    .child(div().id("filter-preview").max_h(px(160.)).overflow_y_scroll().child(matched_list)),
            )
            .child(muted(
                "示例：包含 `WCH|CH34[03]` 只看 WCH/CH34x；排除 `蓝牙|Bluetooth|BTHENUM` 隐藏蓝牙虚拟串口。修改实时生效，不会关闭或切换当前端口。",
            ))
    }
    fn settings_display(&self, cx: &Context<Self>) -> Div {
        col()
            .gap_4()
            .child(div().text_lg().child("接收显示"))
            .child(muted("全局默认：文本模式下的接收空闲分段阈值，后续脚本与全局选项也会集中在这里。"))
            .child(
                row()
                    .items_start()
                    .gap_3()
                    .child(
                        row()
                            .h(px(30.))
                            .w(px(108.))
                            .flex_shrink_0()
                            .child(muted("空闲时间（ms）")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .flex_wrap()
                            .gap_2()
                            .children([0, 10, 20, 50, 100, 200, 500, 1000].into_iter().map(
                                |ms| {
                                    Self::button(
                                        cx,
                                        ("idle", ms as usize),
                                        if ms == 0 {
                                            "关闭".to_string()
                                        } else {
                                            format!("{ms} ms")
                                        },
                                        self.idle_ms == ms,
                                        move |s, _, _| s.set_idle(ms),
                                    )
                                    .h(px(30.))
                                    .w(px(80.))
                                    .px_0()
                                    .text_size(px(12.))
                                },
                            )),
                    ),
            )
            .child(muted(
                "以时间为准分段：连续 RX 的间隔达到阈值后，下一次读取开始一条新记录。0D0A、CR、LF 仅用于记录内部的换行显示，不拆分记录，也不会产生多余的空壳 RX 行。",
            ))
            .child(muted(
                "“关闭”表示按每次串口读取分块。该设置可在连接期间修改并立即按缓存重新分组；HEX 与 CSV 始终保留原始读取字节。",
            ))
    }
}
