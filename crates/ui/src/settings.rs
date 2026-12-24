use super::*;

impl Desktop {
    pub(super) fn settings(&self, cx: &Context<Self>) -> Div {
        let tabs = [
            (SettingsTab::Filter, "串口过滤"),
            (SettingsTab::Display, "接收显示"),
            (SettingsTab::History, "历史"),
        ];
        let pane = match self.settings_tab {
            SettingsTab::Filter => self.settings_filter(cx),
            SettingsTab::Display => self.settings_display(cx),
            SettingsTab::History => {
                let mut options = row();
                for (i, (on, label)) in [(true, "开启"), (false, "关闭")].into_iter().enumerate()
                {
                    options = options.child(Self::button(
                        cx,
                        ("record-default", i),
                        label,
                        self.record_default == on,
                        move |s, _, _| s.record_default = on,
                    ));
                }
                col().gap_3().child("默认记录串口历史").child(options)
                    .child(muted("新连接使用这个默认值。串口页的「记录」只控制单次连接，暂停显示、清屏不影响记录。"))
                    .child(muted("日志包含完整收发数据，未加密，不会自动删除。请留意敏感数据和磁盘空间。"))
                    .child(muted(self.recording.directory_label()))
            }
            SettingsTab::Updates => self.updates_view(cx),
            SettingsTab::Appearance => {
                use appearance::Mode;
                let modes = [(Mode::Dark, "暗黑"), (Mode::Light, "白色")];
                let mut options = row();
                for (i, (mode, label)) in modes.into_iter().enumerate() {
                    options = options.child(Self::button(
                        cx,
                        ("appearance", i),
                        label,
                        self.appearance == mode,
                        move |s, _, _| s.appearance = mode,
                    ));
                }
                col()
                    .gap_3()
                    .child("外观模式")
                    .child(options)
            }
        };
        let in_serial = !matches!(
            self.settings_tab,
            SettingsTab::Appearance | SettingsTab::Updates
        );
        let categories = [
            ("settings-serial-category", "串口设置", in_serial, SettingsTab::Filter),
            (
                "settings-appearance",
                "外观",
                self.settings_tab == SettingsTab::Appearance,
                SettingsTab::Appearance,
            ),
            (
                "settings-updates",
                "更新中心",
                self.settings_tab == SettingsTab::Updates,
                SettingsTab::Updates,
            ),
        ];
        let mut primary_bar = div()
            .relative()
            .flex()
            .items_end()
            .w_full()
            .gap_6()
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(1.))
                    .bg(rgb(LINE)),
            );
        for (id, label, selected, target) in categories {
            primary_bar = primary_bar.child(
                div()
                    .id(id)
                    .relative()
                    .flex()
                    .items_center()
                    .pb(px(10.))
                    .pt(px(2.))
                    .px(px(2.))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if selected { TEXT } else { DIM }))
                    .when(!selected, |d| d.hover(|h| h.text_color(rgb(TEXT))))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.settings_tab = target;
                        cx.notify();
                    }))
                    .child(label)
                    .when(selected, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(px(2.))
                                .rounded_full()
                                .bg(rgb(GREEN)),
                        )
                    }),
            );
        }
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
                    .gap_3()
                    .child(primary_bar)
                    .when(in_serial, |d| {
                        d.child(
                            row()
                                .self_start()
                                .items_center()
                                .gap(px(2.))
                                .p(px(3.))
                                .rounded_md()
                                .bg(rgb(PANEL))
                                .border_1()
                                .border_color(rgb(LINE))
                                .children(tabs.into_iter().enumerate().map(
                                    |(i, (tab, label))| {
                                        let active = self.settings_tab == tab;
                                        row()
                                            .id(("settings-tab", i))
                                            .h(px(28.))
                                            .px_4()
                                            .rounded_sm()
                                            .justify_center()
                                            .cursor_pointer()
                                            .text_size(px(12.))
                                            .font_weight(if active {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .bg(rgb(if active { 0x2b4028 } else { PANEL }))
                                            .text_color(rgb(if active { GREEN } else { DIM }))
                                            .when(!active, |item| {
                                                item.hover(|h| {
                                                    h.bg(rgb(0x222832)).text_color(rgb(TEXT))
                                                })
                                            })
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.settings_tab = tab;
                                                cx.notify();
                                            }))
                                            .child(label)
                                    },
                                )),
                        )
                    }),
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
            .child(muted("全局默认：文本与 HEX 模式下的接收空闲分组阈值与日志时间列格式，后续脚本与全局选项也会集中在这里。"))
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
                "以时间为准分段：连续 RX 的线路空闲间隔达到阈值后，下一次读取开始一条新记录。分段会按接收时的波特率和帧格式扣除本批字节的串口传输耗时，避免 USB 转串口按包分批送达时拆开同一帧。0D0A、CR、LF 仅用于记录内部的换行显示，不拆分记录，也不会产生多余的空壳 RX 行。",
            ))
            .child(muted(
                "“关闭”表示按每次串口读取分块。该设置同时作用于文本与 HEX 显示并可在连接期间立即重分组；CSV 与原始事件始终保留每次读取字节（新日志会记录每批的线路字符耗时 char_us）。",
            ))
            .child(div().w_full().h(px(1.)).bg(rgb(LINE)))
            .child(
                col()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("日志时间列"))
                    .child(
                        row()
                            .items_start()
                            .gap_3()
                            .child(
                                row()
                                    .h(px(30.))
                                    .w(px(108.))
                                    .flex_shrink_0()
                                    .child(muted("时间格式")),
                            )
                            .child(
                                row()
                                    .flex_1()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(Self::button(
                                        cx,
                                        "time-mode-elapsed",
                                        "相对计时  999999.999",
                                        self.time_mode == log_time::TimeMode::Elapsed,
                                        |s, _, _| s.set_time_mode(log_time::TimeMode::Elapsed),
                                    ))
                                    .child(Self::button(
                                        cx,
                                        "time-mode-wall",
                                        "日期时间  26/12/19 19:30:41.111",
                                        self.time_mode == log_time::TimeMode::Wall,
                                        |s, _, _| s.set_time_mode(log_time::TimeMode::Wall),
                                    )),
                            ),
                    )
                    .child(muted(
                        "相对计时：从采集起点显示秒.毫秒，列宽按 999999.999（约 11.5 天）预留，超过后自动增加位数。日期时间：显示本机时区的 YY/MM/DD HH:MM:SS.mmm，列宽按 21 个字符自动适配。",
                    ))
                    .child(muted(
                        "切换会立即重绘文本与 HEX 日志的时间、方向和展开列；不清屏、不改原始字节，CSV 仍导出原始 elapsed_us。设置会自动保存。",
                    )),
            )
    }
}
