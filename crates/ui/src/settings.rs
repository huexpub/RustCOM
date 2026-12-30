use super::*;

impl Desktop {
    pub(super) fn settings(&self, cx: &Context<Self>) -> Div {
        let tabs = [
            (SettingsTab::Filter, "串口过滤"),
            (SettingsTab::Baud, "波特率"),
            (SettingsTab::Display, "接收显示"),
            (SettingsTab::History, "历史"),
        ];
        let mut plugin_tabs: Vec<(String, String)> = self
            .plugins
            .entries
            .iter()
            .filter(|p| p.enabled && !p.settings.is_empty())
            .map(|p| {
                let title = p
                    .settings_title
                    .clone()
                    .unwrap_or_else(|| {
                        let base = p
                            .short_name
                            .as_deref()
                            .or(p.tab.as_deref())
                            .unwrap_or(&p.name);
                        format!("{base}设置")
                    });
                (p.id.clone(), title)
            })
            .collect();
        plugin_tabs.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));

        let active_tab = match &self.settings_tab {
            SettingsTab::Plugin(pid)
                if !plugin_tabs.iter().any(|(id, _)| id == pid) =>
            {
                SettingsTab::Filter
            }
            other => other.clone(),
        };

        let query = self.settings_search.read(cx).value().trim().to_string();
        let pane = if !query.is_empty() {
            self.settings_search_results(&query, cx)
        } else {
            match &active_tab {
                SettingsTab::Filter => self.settings_filter(cx),
                SettingsTab::Baud => self.settings_baud(cx),
                SettingsTab::Display => self.settings_display(cx),
                SettingsTab::Plugin(pid) => self.settings_plugin_page(pid, cx),
                SettingsTab::Remote => self.settings_remote(cx),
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
                let menu_styles = [(false, "文字+图标"), (true, "图标")];
                let mut menu_options = row();
                for (i, (icon_only, label)) in menu_styles.into_iter().enumerate() {
                    menu_options = menu_options.child(Self::button(
                        cx,
                        ("menu-style", i),
                        label,
                        self.icon_only_menu == icon_only,
                        move |s, _, _| {
                            s.icon_only_menu = icon_only;
                            s.flush_preferences();
                        },
                    ));
                }
                let font_stepper = row()
                    .items_center()
                    .gap_2()
                    .child(
                        row()
                            .items_center()
                            .gap(px(2.))
                            .p(px(2.))
                            .rounded_md()
                            .bg(rgb(PANEL))
                            .border_1()
                            .border_color(rgb(LINE))
                            .child(
                                row()
                                    .id("appearance-font-dec")
                                    .size(px(28.))
                                    .justify_center()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|h| h.bg(rgb(0x222832)))
                                    .child(icon("minus").size(px(13.)).text_color(rgb(
                                        if self.rx_font_size > RX_FONT_MIN {
                                            TEXT
                                        } else {
                                            0x667382
                                        },
                                    )))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.set_rx_font_size(s.rx_font_size - 1.);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .min_w(px(60.))
                                    .text_center()
                                    .font_family("Consolas")
                                    .text_size(px(13.))
                                    .text_color(rgb(TEXT))
                                    .child(format!("{:.0} px", self.rx_font_size)),
                            )
                            .child(
                                row()
                                    .id("appearance-font-inc")
                                    .size(px(28.))
                                    .justify_center()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|h| h.bg(rgb(0x222832)))
                                    .child(icon("plus").size(px(13.)).text_color(rgb(
                                        if self.rx_font_size < RX_FONT_MAX {
                                            TEXT
                                        } else {
                                            0x667382
                                        },
                                    )))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.set_rx_font_size(s.rx_font_size + 1.);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(Self::button(
                        cx,
                        "appearance-font-reset",
                        "恢复默认",
                        (self.rx_font_size - RX_FONT_DEFAULT).abs() < f32::EPSILON,
                        |s, _, _| s.set_rx_font_size(RX_FONT_DEFAULT),
                    ));
                col()
                    .gap_3()
                    .child("外观模式")
                    .child(options)
                    .child(div().h(px(1.)).w_full().my_1().bg(rgb(LINE)))
                    .child("菜单风格")
                    .child(menu_options)
                    .child(muted("选择「图标」后，左右两侧菜单栏将收窄为极简图标模式，鼠标悬停显示名称。"))
                    .child(div().h(px(1.)).w_full().my_1().bg(rgb(LINE)))
                    .child("字体")
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(DIM))
                            .child("界面字体：Microsoft YaHei UI"),
                    )
                    .child({
                        let mut mono_options = row().flex_wrap().gap_2();
                        for (fi, font_name) in self.available_mono_fonts.iter().enumerate() {
                            let active = self.mono_font.eq_ignore_ascii_case(font_name);
                            let selected = font_name.clone();
                            mono_options = mono_options.child(Self::button(
                                cx,
                                ("mono-font", fi),
                                font_name.clone(),
                                active,
                                move |s, _, _| {
                                    s.mono_font = selected.clone();
                                    s.flush_preferences();
                                },
                            ));
                        }
                        col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(rgb(DIM))
                                    .child("等宽字体（接收区与发送区）"),
                            )
                            .child(mono_options)
                            .child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .bg(rgb(BG))
                                    .border_1()
                                    .border_color(rgb(LINE))
                                    .font_family(self.mono_font.clone())
                                    .text_size(px(self.rx_font_size))
                                    .text_color(rgb(TEXT))
                                    .child("000012.345 RX  status=OK  0A 1B 2C 3D 4E 5F"),
                            )
                    })
                    .child(muted("列表来自当前系统已安装的等宽字体，修改后即时生效并保存。"))
                    .child(div().h(px(1.)).w_full().my_1().bg(rgb(LINE)))
                    .child("字号")
                    .child(font_stepper)
                    .child(muted(format!(
                        "调整接收区显示字号（{:.0} ~ {:.0} px，默认 {:.0} px），也支持 Ctrl + - / Ctrl + = 缩放与 Ctrl + 0 恢复默认。",
                        RX_FONT_MIN, RX_FONT_MAX, RX_FONT_DEFAULT
                    )))
            }
            }
        };
        let in_serial = matches!(
            active_tab,
            SettingsTab::Filter | SettingsTab::Baud | SettingsTab::Display | SettingsTab::History
        );
        let mut categories: Vec<(SharedString, String, bool, SettingsTab)> = vec![(
            SharedString::from("settings-serial-category"),
            "串口设置".to_string(),
            in_serial,
            SettingsTab::Filter,
        )];
        for (pi, (pid, title)) in plugin_tabs.iter().enumerate() {
            categories.push((
                SharedString::from(format!("settings-plugin-{pi}")),
                title.clone(),
                matches!(&active_tab, SettingsTab::Plugin(cur) if cur == pid),
                SettingsTab::Plugin(pid.clone()),
            ));
        }
        categories.push((
            SharedString::from("settings-remote"),
            "服务".to_string(),
            active_tab == SettingsTab::Remote,
            SettingsTab::Remote,
        ));
        categories.push((
            SharedString::from("settings-appearance"),
            "外观".to_string(),
            active_tab == SettingsTab::Appearance,
            SettingsTab::Appearance,
        ));
        categories.push((
            SharedString::from("settings-updates"),
            "更新中心".to_string(),
            active_tab == SettingsTab::Updates,
            SettingsTab::Updates,
        ));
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
                        s.settings_tab = target.clone();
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
        let searching = !query.is_empty();
        col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_6()
            .gap_4()
            .child(
                row()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child("全局设置"),
                    )
                    .child(
                        row()
                            .gap_2()
                            .child(div().w(px(300.)).child(Input::new(&self.settings_search)))
                            .when(searching, |r| {
                                r.child(Self::button(
                                    cx,
                                    "clear-settings-search",
                                    "清除",
                                    false,
                                    |s, w, cx| {
                                        s.settings_search
                                            .update(cx, |inp, cx| inp.set_value("", w, cx));
                                    },
                                ))
                            }),
                    ),
            )
            .when(!searching, |c| c.child(primary_bar))
            .child(if !searching && in_serial {
                let sub_nav = col()
                    .w(px(136.))
                    .flex_shrink_0()
                    .pr_3()
                    .gap_1()
                    .border_r_1()
                    .border_color(rgb(LINE))
                    .children(tabs.into_iter().enumerate().map(|(i, (tab, label))| {
                        let active = active_tab == tab;
                        let next_tab = tab.clone();
                        div()
                            .id(("settings-tab", i))
                            .relative()
                            .flex()
                            .items_center()
                            .h(px(32.))
                            .px_3()
                            .rounded_md()
                            .cursor_pointer()
                            .text_size(px(13.))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .when(active, |d| d.bg(rgb(PANEL)))
                            .text_color(rgb(if active { TEXT } else { DIM }))
                            .when(!active, |item| {
                                item.hover(|h| h.bg(rgb(PANEL)).text_color(rgb(TEXT)))
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.settings_tab = next_tab.clone();
                                cx.notify();
                            }))
                            .when(active, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(7.))
                                        .bottom(px(7.))
                                        .w(px(2.5))
                                        .rounded_full()
                                        .bg(rgb(GREEN)),
                                )
                            })
                            .child(label)
                    }));
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap_6()
                    .child(sub_nav)
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .overflow_y_scroll()
                            .child(pane),
                    )
            } else {
                div().flex().flex_1().min_h_0().min_w_0().child(
                    div()
                        .id("settings-scroll")
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_y_scroll()
                        .child(pane),
                )
            })
    }
    fn render_plugin_setting_row(
        &self,
        plugin_id: &str,
        spec: &rustcom_plugin_host::SettingSpec,
        key_prefix: &str,
        cx: &Context<Self>,
    ) -> Div {
        use rustcom_plugin_host::SettingKind;
        let current = self.plugin_setting_value(plugin_id, spec);
        let pid = plugin_id.to_owned();
        let sid = spec.id.clone();

        let control = match spec.kind {
            SettingKind::Bool => {
                let is_on = current == "true";
                let pid_on = pid.clone();
                let sid_on = sid.clone();
                let pid_off = pid;
                let sid_off = sid;
                row()
                    .gap_1p5()
                    .child(Self::button(
                        cx,
                        SharedString::from(format!("{key_prefix}-on")),
                        "开启",
                        is_on,
                        move |s, _, _| s.set_plugin_setting(&pid_on, &sid_on, "true".into()),
                    ))
                    .child(Self::button(
                        cx,
                        SharedString::from(format!("{key_prefix}-off")),
                        "关闭",
                        !is_on,
                        move |s, _, _| s.set_plugin_setting(&pid_off, &sid_off, "false".into()),
                    ))
            }
            SettingKind::Int => {
                let val: i64 = current
                    .parse()
                    .ok()
                    .or_else(|| spec.default.parse().ok())
                    .unwrap_or(0);
                let lo = spec.min.unwrap_or(i64::MIN);
                let hi = spec.max.unwrap_or(i64::MAX);
                let step = match (spec.min, spec.max) {
                    (Some(a), Some(b)) if (b - a) >= 50 => 5,
                    _ => 1,
                };
                let dec = (val.saturating_sub(step)).clamp(lo, hi);
                let inc = (val.saturating_add(step)).clamp(lo, hi);
                let pid_dec = pid.clone();
                let sid_dec = sid.clone();
                let pid_inc = pid;
                let sid_inc = sid;
                row()
                    .gap_1p5()
                    .child(Self::button(
                        cx,
                        SharedString::from(format!("{key_prefix}-dec")),
                        format!("-{step}"),
                        false,
                        move |s, _, _| s.set_plugin_setting(&pid_dec, &sid_dec, dec.to_string()),
                    ))
                    .child(
                        div()
                            .min_w(px(52.))
                            .h(px(30.))
                            .px_2()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(LINE))
                            .font_family("Consolas")
                            .text_size(px(13.))
                            .child(val.to_string()),
                    )
                    .child(Self::button(
                        cx,
                        SharedString::from(format!("{key_prefix}-inc")),
                        format!("+{step}"),
                        false,
                        move |s, _, _| s.set_plugin_setting(&pid_inc, &sid_inc, inc.to_string()),
                    ))
                    .when(spec.min.is_some() || spec.max.is_some(), |r| {
                        let range = match (spec.min, spec.max) {
                            (Some(a), Some(b)) => format!("{a} ~ {b}"),
                            (Some(a), None) => format!("≥ {a}"),
                            (None, Some(b)) => format!("≤ {b}"),
                            (None, None) => String::new(),
                        };
                        r.child(muted(range))
                    })
            }
            SettingKind::Select => {
                let mut opts = row().flex_wrap().gap_1p5();
                for (oi, opt) in spec.options.iter().enumerate() {
                    let selected = current == opt.value;
                    let pid_o = pid.clone();
                    let sid_o = sid.clone();
                    let val_o = opt.value.clone();
                    opts = opts.child(Self::button(
                        cx,
                        SharedString::from(format!("{key_prefix}-opt-{oi}")),
                        opt.label.clone(),
                        selected,
                        move |s, _, _| s.set_plugin_setting(&pid_o, &sid_o, val_o.clone()),
                    ));
                }
                opts
            }
            SettingKind::String => row().child(
                div()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .font_family("Consolas")
                    .text_size(px(12.))
                    .child(if current.is_empty() {
                        "（空）".to_string()
                    } else {
                        current
                    }),
            ),
        };

        row()
            .w_full()
            .justify_between()
            .items_center()
            .gap_4()
            .py_2()
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(spec.label.clone()),
                    )
                    .when(!spec.description.is_empty(), |c| {
                        c.child(muted(spec.description.clone()))
                    }),
            )
            .child(control)
    }
    fn settings_plugin_page(&self, plugin_id: &str, cx: &Context<Self>) -> Div {
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|p| p.enabled && p.id == plugin_id && !p.settings.is_empty())
        else {
            return col()
                .gap_2()
                .py_6()
                .child("该插件未启用或未声明全局设置");
        };
        let title = plugin.settings_title.clone().unwrap_or_else(|| {
            let base = plugin
                .short_name
                .as_deref()
                .or(plugin.tab.as_deref())
                .unwrap_or(&plugin.name);
            format!("{base}设置")
        });
        let pid_reset = plugin.id.clone();
        let mut body = col()
            .gap_3()
            .child(
                row()
                    .justify_between()
                    .child(
                        row()
                            .gap_2()
                            .child(div().text_lg().child(title))
                            .child(muted(format!("{} · {}", plugin.name, plugin.version))),
                    )
                    .child(Self::button(
                        cx,
                        "plugin-settings-reset",
                        "恢复默认",
                        false,
                        move |s, _, _| s.reset_plugin_settings(&pid_reset),
                    )),
            );
        for (si, spec) in plugin.settings.iter().enumerate() {
            if si > 0 {
                body = body.child(div().h(px(1.)).w_full().bg(rgb(LINE)));
            }
            body = body.child(self.render_plugin_setting_row(
                &plugin.id,
                spec,
                &format!("ps-{si}"),
                cx,
            ));
        }
        body
    }
    fn settings_search_results(&self, query: &str, cx: &Context<Self>) -> Div {
        let needle = query.to_ascii_lowercase();
        let builtin_items = [
            (
                SettingsTab::Filter,
                "串口设置 · 串口过滤",
                "按名称、厂商、USB VID/PID 正则过滤串口列表",
            ),
            (
                SettingsTab::Baud,
                "串口设置 · 自定义波特率",
                "添加或删除自定义波特率，同步给串口页与插件",
            ),
            (
                SettingsTab::Display,
                "串口设置 · 接收显示",
                "RX 文本断帧静默时间、时间戳显示模式、断开串口后保持或清空记录",
            ),
            (
                SettingsTab::History,
                "串口设置 · 历史记录",
                "新连接默认开启或关闭串口历史自动记录与保存目录",
            ),
            (
                SettingsTab::Remote,
                "服务 · MCP 与 Web 监控",
                "开启内置 MCP 接口与移动端 Web 实时日志监控，配置监听端口、局域网访问、只读/写入权限与访问 Token",
            ),
            (
                SettingsTab::Appearance,
                "外观 · 外观模式、菜单风格、字体与字号",
                "切换暗黑/白色主题、左右菜单栏显示风格，查看字体并调整接收区字号",
            ),
            (
                SettingsTab::Updates,
                "更新中心",
                "检查 RustCOM 主程序与已安装插件的在线更新与自动检查开关",
            ),
        ];

        let mut results = col().gap_2();
        let mut count = 0usize;

        for (idx, (tab, title, desc)) in builtin_items.into_iter().enumerate() {
            if title.to_ascii_lowercase().contains(&needle)
                || desc.to_ascii_lowercase().contains(&needle)
            {
                if count > 0 {
                    results = results.child(div().h(px(1.)).w_full().bg(rgb(LINE)));
                }
                count += 1;
                let target_tab = tab.clone();
                results = results.child(
                    row()
                        .id(("search-builtin", idx))
                        .py_2p5()
                        .px_2()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|h| h.bg(rgb(PANEL)))
                        .justify_between()
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.settings_tab = target_tab.clone();
                            s.settings_search
                                .update(cx, |inp, cx| inp.set_value("", w, cx));
                            cx.notify();
                        }))
                        .child(
                            col()
                                .gap_0p5()
                                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                                .child(muted(desc)),
                        )
                        .child(div().text_size(px(12.)).text_color(rgb(GREEN)).child("前往 ›")),
                );
            }
        }

        for (pi, plugin) in self
            .plugins
            .entries
            .iter()
            .filter(|p| p.enabled && !p.settings.is_empty())
            .enumerate()
        {
            let tab_title = plugin.settings_title.clone().unwrap_or_else(|| {
                let base = plugin
                    .short_name
                    .as_deref()
                    .or(plugin.tab.as_deref())
                    .unwrap_or(&plugin.name);
                format!("{base}设置")
            });
            let plugin_match = plugin.name.to_ascii_lowercase().contains(&needle)
                || plugin.id.to_ascii_lowercase().contains(&needle)
                || tab_title.to_ascii_lowercase().contains(&needle)
                || plugin
                    .short_name
                    .as_deref()
                    .is_some_and(|s| s.to_ascii_lowercase().contains(&needle));
            for (si, spec) in plugin.settings.iter().enumerate() {
                if plugin_match
                    || spec.label.to_ascii_lowercase().contains(&needle)
                    || spec.description.to_ascii_lowercase().contains(&needle)
                    || spec.id.to_ascii_lowercase().contains(&needle)
                {
                    if count > 0 {
                        results = results.child(div().h(px(1.)).w_full().bg(rgb(LINE)));
                    }
                    count += 1;
                    results = results.child(
                        col()
                            .py_1()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(GREEN))
                                    .child(tab_title.clone()),
                            )
                            .child(self.render_plugin_setting_row(
                                &plugin.id,
                                spec,
                                &format!("ps-search-{pi}-{si}"),
                                cx,
                            )),
                    );
                }
            }
        }

        if count == 0 {
            col()
                .py_6()
                .gap_2()
                .child(format!("未找到与「{query}」匹配的设置项"))
                .child(muted("请尝试其他关键词"))
        } else {
            col()
                .gap_3()
                .child(muted(format!("找到 {count} 项匹配设置")))
                .child(results)
        }
    }
    fn settings_baud(&self, cx: &Context<Self>) -> Div {
        let mut builtin_row = row().flex_wrap().gap_1p5();
        for &baud in &BAUD {
            builtin_row = builtin_row.child(
                div()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .font_family("Consolas")
                    .text_size(px(12.))
                    .text_color(rgb(DIM))
                    .child(baud.to_string()),
            );
        }

        let mut custom_row = row().flex_wrap().gap_2();
        if self.custom_bauds.is_empty() {
            custom_row = custom_row.child(muted("尚未添加自定义波特率"));
        } else {
            for (idx, &baud) in self.custom_bauds.iter().enumerate() {
                custom_row = custom_row.child(
                    row()
                        .h(px(28.))
                        .pl_2p5()
                        .pr_1p5()
                        .gap_1p5()
                        .rounded_md()
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(LINE))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(12.))
                                .text_color(rgb(TEXT))
                                .child(baud.to_string()),
                        )
                        .child(
                            div()
                                .id(("del-custom-baud", idx))
                                .w(px(18.))
                                .h(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(rgb(DIM))
                                .hover(|h| h.bg(rgb(0x3a2022)).text_color(rgb(0xff8f8f)))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.remove_custom_baud(baud);
                                    cx.notify();
                                }))
                                .child("×"),
                        ),
                );
            }
        }

        col()
            .gap_4()
            .child(
                col()
                    .gap_2()
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("自定义波特率"))
                    .child(muted(
                        "添加的波特率会与内置列表合并，同步显示在串口页及插件的波特率选项中（支持 50 ~ 4000000）。",
                    ))
                    .child(
                        row()
                            .gap_2()
                            .child(div().w(px(240.)).child(Input::new(&self.custom_baud_input)))
                            .child(Self::button(
                                cx,
                                "add-custom-baud",
                                "添加",
                                true,
                                |s, w, cx| {
                                    let raw = s.custom_baud_input.read(cx).value().to_string();
                                    match s.add_custom_baud(&raw, false) {
                                        Ok(_) => {
                                            s.custom_baud_error = None;
                                            s.custom_baud_input
                                                .update(cx, |inp, cx| inp.set_value("", w, cx));
                                        }
                                        Err(err) => s.custom_baud_error = Some(err),
                                    }
                                },
                            )),
                    )
                    .when_some(self.custom_baud_error.clone(), |c, err| {
                        c.child(div().text_size(px(12.)).text_color(rgb(0xff938b)).child(err))
                    })
                    .child(custom_row),
            )
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
            .child(
                col()
                    .gap_2()
                    .child(muted("内置常用波特率"))
                    .child(builtin_row),
            )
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
                "匹配范围：端口名、Windows 设备友好名称、厂商、USB VID/PID、实例 ID。",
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
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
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
            .child(muted("修改实时生效，不会关闭或切换当前端口。"))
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
            .child(div().w_full().h(px(1.)).bg(rgb(LINE)))
            .child(
                col()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("断开串口"))
                    .child(
                        row()
                            .items_center()
                            .gap_3()
                            .child(
                                row()
                                    .h(px(30.))
                                    .w(px(108.))
                                    .flex_shrink_0()
                                    .child(muted("重连时记录")),
                            )
                            .child(
                                row()
                                    .flex_1()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(Self::button(
                                        cx,
                                        "keep-log-on-connect-yes",
                                        "保持记录",
                                        self.keep_log_on_connect,
                                        |s, _, _| {
                                            s.keep_log_on_connect = true;
                                            s.flush_preferences();
                                        },
                                    ))
                                    .child(Self::button(
                                        cx,
                                        "keep-log-on-connect-no",
                                        "清空记录",
                                        !self.keep_log_on_connect,
                                        |s, _, _| {
                                            s.keep_log_on_connect = false;
                                            s.flush_preferences();
                                        },
                                    )),
                            ),
                    )
                    .child(muted(
                        "选择「保持记录」后，断开或重新连接串口不会清空当前窗口内已有的收发记录，新数据会继续追加在下方；选择「清空记录」则在每次重新连接时自动清屏。",
                    )),
            )
    }

    fn settings_remote(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.remote_config;
        let running = self.remote_service.is_running();
        let port = cfg.port;
        let local_mcp = format!("http://127.0.0.1:{port}/mcp");
        let local_web = format!("http://127.0.0.1:{port}/");
        let lan_web = self
            .remote_service
            .lan_ip
            .as_deref()
            .filter(|_| cfg.allow_lan)
            .map(|ip| format!("http://{ip}:{port}/"));
        let lan_mcp = self
            .remote_service
            .lan_ip
            .as_deref()
            .filter(|_| cfg.allow_lan)
            .map(|ip| format!("http://{ip}:{port}/mcp"));
        let token = cfg.token.clone();
        let token_copy = token.clone();
        let active_host = if cfg.allow_lan {
            self.remote_service
                .lan_ip
                .as_deref()
                .unwrap_or("127.0.0.1")
        } else {
            "127.0.0.1"
        };
        let mcp_copy = format!("http://{active_host}:{port}/mcp");
        let web_copy = format!("http://{active_host}:{port}/");
        let plugin_mcp_count: usize = self
            .plugins
            .entries
            .iter()
            .filter(|p| p.enabled)
            .map(|p| p.mcp.len())
            .sum();

        col()
            .gap_3()
            .child(
                row()
                    .justify_between()
                    .items_center()
                    .child(
                        col()
                            .gap_0p5()
                            .child(div().text_lg().child("服务（MCP 与 Web 监控）"))
                            .child(muted(
                                "内置轻量 HTTP 服务，同时向外部 AI 客户端提供标准 MCP 接口，并向桌面/手机浏览器提供实时串口监控页面。",
                            )),
                    )
                    .child(
                        row()
                            .gap_1p5()
                            .child(Self::button(
                                cx,
                                "remote-on",
                                "开启",
                                cfg.enabled,
                                |s, _, _| s.set_remote_enabled(true),
                            ))
                            .child(Self::button(
                                cx,
                                "remote-off",
                                "关闭",
                                !cfg.enabled,
                                |s, _, _| s.set_remote_enabled(false),
                            )),
                    ),
            )
            .when_some(self.remote_service.last_error.clone(), |c, err| {
                c.child(
                    row()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(0x805b32))
                        .bg(rgb(0x382e21))
                        .p_3()
                        .text_color(rgb(0xffcf89))
                        .child(err),
                )
            })
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
            .child(
                row()
                    .justify_between()
                    .items_center()
                    .gap_4()
                    .child(
                        col()
                            .gap_0p5()
                            .child(div().font_weight(FontWeight::MEDIUM).child("监听端口"))
                            .child(muted("有效范围 1024 ~ 65535，修改后立即重新监听")),
                    )
                    .child(
                        row()
                            .gap_2()
                            .child(div().w(px(140.)).child(Input::new(&self.remote_port_input)))
                            .child(Self::button(
                                cx,
                                "remote-apply-port",
                                "应用端口",
                                false,
                                |s, _, cx| {
                                    let raw = s.remote_port_input.read(cx).value().to_string();
                                    s.apply_remote_port(&raw);
                                },
                            )),
                    ),
            )
            .when_some(self.remote_port_error.clone(), |c, err| {
                c.child(div().text_size(px(12.)).text_color(rgb(0xff9b9b)).child(err))
            })
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
            .child(
                row()
                    .justify_between()
                    .items_center()
                    .gap_4()
                    .child(
                        col()
                            .gap_0p5()
                            .child(div().font_weight(FontWeight::MEDIUM).child("访问范围"))
                            .child(muted(
                                "默认仅本机回环可访问；开启局域网后，同网络下的手机或电脑可通过局域网 IP 打开 Web 监控。",
                            )),
                    )
                    .child(
                        row()
                            .gap_1p5()
                            .child(Self::button(
                                cx,
                                "remote-scope-local",
                                "仅本机",
                                !cfg.allow_lan,
                                |s, _, _| s.set_remote_allow_lan(false),
                            ))
                            .child(Self::button(
                                cx,
                                "remote-scope-lan",
                                "局域网",
                                cfg.allow_lan,
                                |s, _, _| s.set_remote_allow_lan(true),
                            ))
                            .when(cfg.allow_lan, |r| {
                                r.child(Self::button(
                                    cx,
                                    "remote-firewall-allow",
                                    "放行防火墙",
                                    false,
                                    |s, _, _| match remote::request_firewall_allow(
                                        s.remote_config.port,
                                    ) {
                                        Ok(()) => {
                                            s.message = format!(
                                                "已请求管理员放行 TCP {} 端口，请在系统弹窗中确认",
                                                s.remote_config.port
                                            );
                                        }
                                        Err(err) => s.message = err,
                                    },
                                ))
                            }),
                    ),
            )
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
            .child(
                row()
                    .justify_between()
                    .items_center()
                    .gap_4()
                    .child(
                        col()
                            .gap_0p5()
                            .child(div().font_weight(FontWeight::MEDIUM).child("写入与发送权限"))
                            .child(muted(
                                "默认仅允许只读查询与日志分析；开启后才允许 MCP 与 Web 页面向串口发送数据或调用插件写入工具。",
                            )),
                    )
                    .child(
                        row()
                            .gap_1p5()
                            .child(Self::button(
                                cx,
                                "remote-ro",
                                "仅只读",
                                !cfg.allow_write,
                                |s, _, _| s.set_remote_allow_write(false),
                            ))
                            .child(Self::button(
                                cx,
                                "remote-rw",
                                "允许写入与发送",
                                cfg.allow_write,
                                |s, _, _| s.set_remote_allow_write(true),
                            )),
                    ),
            )
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
            .child(
                row()
                    .justify_between()
                    .items_center()
                    .gap_4()
                    .child(
                        col()
                            .gap_0p5()
                            .child(div().font_weight(FontWeight::MEDIUM).child("Web 访问密码"))
                            .child(muted(if cfg.web_password.is_empty() {
                                "当前为免密访问（仅影响 Web 页面，MCP 仍需下方 Token）。"
                            } else {
                                "已设置独立访问密码（仅用于 Web 页面登录，MCP 仍需下方 Token）。"
                            })),
                    )
                    .child(
                        row()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(160.))
                                    .child(Input::new(&self.remote_web_password_input)),
                            )
                            .child(Self::button(
                                cx,
                                "remote-save-web-pwd",
                                "保存密码",
                                false,
                                |s, _, cx| {
                                    let raw = s
                                        .remote_web_password_input
                                        .read(cx)
                                        .value()
                                        .to_string();
                                    s.apply_remote_web_password(&raw);
                                },
                            ))
                            .child(Self::button(
                                cx,
                                "remote-clear-web-pwd",
                                "清空免密",
                                cfg.web_password.is_empty(),
                                |s, w, cx| {
                                    s.remote_web_password_input
                                        .update(cx, |inp, cx| inp.set_value("", w, cx));
                                    s.apply_remote_web_password("");
                                },
                            )),
                    ),
            )
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
            .child(
                col()
                    .gap_2()
                    .child(
                        row()
                            .justify_between()
                            .items_center()
                            .child(
                                col()
                                    .gap_0p5()
                                    .child(div().font_weight(FontWeight::MEDIUM).child("MCP 访问 Token"))
                                    .child(muted(
                                        "所有 MCP 请求须携带 Authorization: Bearer <Token>。",
                                    )),
                            )
                            .child(
                                row()
                                    .gap_1p5()
                                    .child(Self::button(
                                        cx,
                                        "remote-copy-token",
                                        "复制 Token",
                                        false,
                                        move |s, _, cx| {
                                            if token_copy.is_empty() {
                                                s.message = "尚未生成 Token".into();
                                            } else {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    token_copy.clone(),
                                                ));
                                                s.message = "已复制远程访问 Token".into();
                                            }
                                        },
                                    ))
                                    .child(Self::button(
                                        cx,
                                        "remote-regen-token",
                                        "重新生成",
                                        false,
                                        |s, _, _| {
                                            s.regenerate_remote_token();
                                            s.message = "已生成新的远程访问 Token".into();
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(PANEL))
                            .border_1()
                            .border_color(rgb(LINE))
                            .font_family("Consolas")
                            .text_size(px(12.))
                            .child(if token.is_empty() {
                                "（开启服务时自动生成）".to_string()
                            } else {
                                token
                            }),
                    ),
            )
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
            .child(
                col()
                    .gap_2()
                    .child(
                        row()
                            .justify_between()
                            .items_center()
                            .child(
                                row()
                                    .gap_2()
                                    .child(div().font_weight(FontWeight::MEDIUM).child("服务状态与访问地址"))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(if running { GREEN } else { DIM }))
                                            .child(if running {
                                                format!("运行中 · {}:{}", cfg.bind_host(), port)
                                            } else {
                                                "已停止".to_string()
                                            }),
                                    ),
                            )
                            .child(
                                row()
                                    .gap_1p5()
                                    .child(Self::button(
                                        cx,
                                        "remote-copy-mcp",
                                        "复制 MCP 地址",
                                        false,
                                        move |s, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                mcp_copy.clone(),
                                            ));
                                            s.message = "已复制 MCP 地址".into();
                                        },
                                    ))
                                    .child(Self::button(
                                        cx,
                                        "remote-copy-web",
                                        "复制 Web 地址",
                                        false,
                                        move |s, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                web_copy.clone(),
                                            ));
                                            s.message = "已复制 Web 监控地址".into();
                                        },
                                    )),
                            ),
                    )
                    .child(muted(format!("本机 MCP：{local_mcp}")))
                    .child(muted(format!("本机 Web：{local_web}")))
                    .when_some(lan_mcp, |c, url| c.child(muted(format!("局域网 MCP：{url}"))))
                    .when_some(lan_web, |c, url| c.child(muted(format!("局域网 Web：{url}"))))
                    .child(muted(format!(
                        "已挂载工具：内置串口/历史/通知/书签工具 + {plugin_mcp_count} 个已启用插件声明的 MCP 工具。"
                    ))),
            )
    }
}
