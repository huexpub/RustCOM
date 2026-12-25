use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum NavTarget {
    Terminal,
    Plugin(String),
    History,
    Plugins,
}

pub(super) fn nav_order_for(plugins: &[rustcom_plugin_host::Plugin]) -> Vec<NavTarget> {
    let mut order = vec![NavTarget::Terminal];
    for plugin in plugins
        .iter()
        .filter(|plugin| plugin.enabled && plugin.tab.is_some())
    {
        order.push(NavTarget::Plugin(plugin.id.clone()));
    }
    order.push(NavTarget::History);
    order.push(NavTarget::Plugins);
    order
}

impl Desktop {
    pub(super) fn toggle_nav(&mut self) {
        self.nav_hidden = !self.nav_hidden;
    }

    pub(super) fn toggle_right_rail(&mut self) {
        self.inspector.hidden = !self.inspector.hidden;
    }

    pub(super) fn navigate(&mut self, mut page: Page, cx: &mut Context<Self>) {
        if let Page::Plugin(id) = &page
            && !self.plugins.entries.iter().any(|plugin| {
                plugin.enabled && plugin.tab.is_some() && &plugin.id == id
            })
        {
            page = Page::Plugins;
        }
        let target_plugin = match &page {
            Page::Plugin(id) => Some(id.as_str()),
            _ => None,
        };
        if self
            .plugins
            .pending_confirm
            .as_ref()
            .is_some_and(|pending| target_plugin != Some(pending.plugin.as_str()))
        {
            self.plugins.pending_confirm = None;
        }
        if page == Page::History {
            self.refresh_history(cx);
        }
        if page == Page::Terminal && self.page == page && !self.archive.replaying() {
            self.panel.toggle();
        }
        if page == Page::Plugins {
            self.open_plugins(cx);
        }
        self.page = page;
        if self.page == Page::Terminal {
            self.reveal_pending_extensions();
        }
        cx.notify();
    }

    fn nav_item(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        image: Option<&'static [u8]>,
        icon_svg: Option<&str>,
        icon_path: Option<String>,
        active: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let color = if active { GREEN } else { DIM };
        let icon = match image {
            Some(data) => svg().data(data).size(px(23.)).text_color(rgb(color)),
            None if icon_svg.is_some() => plugin_icon(icon_svg, None)
                .size(px(23.))
                .text_color(rgb(color)),
            None => svg()
                .path(icon_path.unwrap_or_else(|| "icons/puzzle.svg".into()))
                .size(px(23.))
                .text_color(rgb(color)),
        };
        col()
            .id(id)
            .flex_shrink_0()
            .w_full()
            .items_center()
            .justify_center()
            .gap_1()
            .px_1()
            .h(px(58.))
            .cursor_pointer()
            .rounded_lg()
            .text_size(px(12.))
            .text_color(rgb(color))
            .when(active, |d| d.bg(rgb(0x243222)))
            .hover(|d| d.bg(rgb(LINE)))
            .child(icon)
            .child(div().max_w_full().truncate().child(label.into()))
            .on_click(cx.listener(move |s, _, w, cx| {
                action(s, w, cx);
            }))
    }

    fn title_icon_button(
        cx: &Context<Self>,
        id: &'static str,
        icon_name: &'static str,
        tooltip: &'static str,
        active: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let tooltip = SharedString::from(tooltip);
        row()
            .id(id)
            // Exclude the button from the title bar's native drag hitbox.
            .occlude()
            .size(px(30.))
            .flex_shrink_0()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .bg(rgb(if active { 0x2b4028 } else { 0x222832 }))
            .hover(|d| d.bg(rgb(if active { 0x354a31 } else { 0x364250 })))
            .child(
                svg()
                    .path(format!("icons/{icon_name}.svg"))
                    .size(px(17.))
                    .text_color(rgb(if active { GREEN } else { TEXT })),
            )
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
            .on_click(cx.listener(move |s, _, window, cx| {
                action(s, window, cx);
                cx.notify();
            }))
    }

    fn layout_controls(&self, cx: &Context<Self>) -> Div {
        row()
            .gap(px(4.))
            .flex_shrink_0()
            .child(Self::title_icon_button(
                cx,
                "toggle-nav",
                if self.nav_hidden {
                    "panel-left-open"
                } else {
                    "panel-left-close"
                },
                if self.nav_hidden {
                    "显示左侧导航 (Ctrl+B)"
                } else {
                    "隐藏左侧导航 (Ctrl+B)"
                },
                self.nav_hidden,
                |s, _, _| s.toggle_nav(),
            ))
            .child(Self::title_icon_button(
                cx,
                "toggle-right-rail",
                if self.inspector.hidden {
                    "panel-right-open"
                } else {
                    "panel-right-close"
                },
                if self.inspector.hidden {
                    "显示右侧栏 (Ctrl+Shift+B)"
                } else {
                    "隐藏右侧栏 (Ctrl+Shift+B)"
                },
                self.inspector.hidden,
                |s, _, _| s.toggle_right_rail(),
            ))
            .child(Self::title_icon_button(
                cx,
                "toggle-topmost",
                if self.always_on_top { "pin" } else { "pin-off" },
                if self.always_on_top {
                    "取消窗口置顶"
                } else {
                    "窗口置顶（不被其它应用遮挡）"
                },
                self.always_on_top,
                |s, window, _| {
                    s.always_on_top = !s.always_on_top;
                    plugins::embedded::set_always_on_top(window, s.always_on_top);
                },
            ))
            .child(self.appearance_button(cx))
    }

    fn appearance_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let image = match self.appearance {
            appearance::Mode::Dark => include_bytes!("../assets/icons/theme-dark.svg").as_slice(),
            appearance::Mode::Light => include_bytes!("../assets/icons/theme-light.svg").as_slice(),
        };
        let tooltip = SharedString::from(match self.appearance {
            appearance::Mode::Dark => "切换到浅色主题",
            appearance::Mode::Light => "切换到深色主题",
        });
        row()
            .id("cycle-appearance")
            // Exclude the button from the title bar's native drag hitbox.
            .occlude()
            .size(px(30.))
            .flex_shrink_0()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .bg(rgb(0x222832))
            .hover(|d| d.bg(rgb(0x364250)))
            .child(svg().data(image).size(px(18.)).text_color(rgb(TEXT)))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.prevent_default();
            })
            .on_click(cx.listener(|s, _, window, cx| {
                s.appearance = s.appearance.next();
                s.appearance.apply(window, cx);
                s.refresh_embedded_states(&[]);
                cx.notify();
            }))
    }

    pub(super) fn nav(&self, cx: &Context<Self>) -> Div {
        let mut scroll = col()
            .id("nav-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_2();
        for target in nav_order_for(&self.plugins.entries) {
            match target {
                NavTarget::Terminal => {
                    scroll = scroll.child(Self::nav_item(
                        cx,
                        ("nav", 0usize),
                        "串口",
                        Some(include_bytes!("../assets/terminal.svg").as_slice()),
                        None,
                        None,
                        self.page == Page::Terminal,
                        |s, _, cx| s.navigate(Page::Terminal, cx),
                    ));
                }
                NavTarget::Plugin(id) => {
                    let plugin = self.plugins.entries.iter().find(|plugin| plugin.id == id);
                    let label = plugin
                        .and_then(|plugin| plugin.tab.clone())
                        .unwrap_or_else(|| id.clone());
                    let icon_svg = plugin.and_then(|plugin| plugin.icon_svg.as_deref());
                    let icon_path = plugin.map(|plugin| plugin_icon_path(plugin.icon.as_deref()));
                    let active = self.page == Page::Plugin(id.clone());
                    let target = Page::Plugin(id.clone());
                    scroll = scroll.child(Self::nav_item(
                        cx,
                        SharedString::from(format!("plugin-nav-{id}")),
                        label,
                        None,
                        icon_svg,
                        icon_path,
                        active,
                        move |s, _, cx| s.navigate(target.clone(), cx),
                    ));
                }
                NavTarget::History => {
                    scroll = scroll.child(Self::nav_item(
                        cx,
                        ("nav", 1usize),
                        "历史",
                        Some(include_bytes!("../assets/history.svg").as_slice()),
                        None,
                        None,
                        self.page == Page::History,
                        |s, _, cx| s.navigate(Page::History, cx),
                    ));
                }
                NavTarget::Plugins => {
                    scroll = scroll.child(Self::nav_item(
                        cx,
                        ("nav", 2usize),
                        "插件",
                        Some(include_bytes!("../assets/plugins.svg").as_slice()),
                        None,
                        None,
                        self.page == Page::Plugins,
                        |s, _, cx| s.navigate(Page::Plugins, cx),
                    ));
                }
            }
        }
        col()
            .w(px(72.))
            .flex_shrink_0()
            .bg(rgb(0x0e1014))
            .border_r_1()
            .border_color(rgb(LINE))
            .p_2()
            .gap_2()
            .min_h_0()
            .child(scroll)
            .child(Self::nav_item(
                cx,
                ("nav", 3usize),
                "设置",
                Some(include_bytes!("../assets/settings.svg").as_slice()),
                None,
                None,
                self.page == Page::Settings,
                |s, _, cx| s.navigate(Page::Settings, cx),
            ))
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.appearance.apply(window, cx);
        self.sync_embedded_windows(window, cx);
        let status = self.status_label();
        let page = self.page.clone();
        let mut middle = div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(!self.nav_hidden, |d| d.child(self.nav(cx)));
        middle = match page {
            Page::Terminal => middle
                .when(
                    !self.archive.replaying() && self.panel == SerialPanel::Expanded,
                    |d| d.child(self.sidebar(cx)),
                )
                .child(self.terminal(window, cx)),
            Page::History => middle.child(self.history(cx)),
            Page::Plugins => middle.child(self.plugin_page(cx)),
            Page::Plugin(id) => middle.child(self.plugin_view(&id, window, cx)),
            Page::Settings => middle.child(self.settings(cx)),
        };
        col()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .font_family("Microsoft YaHei UI")
            .child(
                TitleBar::new().h(px(46.)).bg(rgb(PANEL)).child(
                    row()
                        .size_full()
                        .pr_4()
                        .gap_4()
                        .bg(rgb(PANEL))
                        .border_b_1()
                        .border_color(rgb(LINE))
                        .child(
                            row()
                                .text_color(rgb(GREEN))
                                .child(img("brand/rustcom.png").size(px(27.)))
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(FontWeight::BOLD)
                                        .child("RustCOM"),
                                ),
                        )
                        .child(div().w(px(1.)).h(px(20.)).bg(rgb(LINE)))
                        .child(self.discovery.label(&self.config.port))
                        .child(muted(format!(
                            "{} baud  ·  {}{}{}  ·  {}",
                            self.config.baud,
                            u8::from(self.config.bits),
                            match self.config.parity {
                                Parity::None => "N",
                                Parity::Even => "E",
                                Parity::Odd => "O",
                            },
                            if self.config.stop == StopBits::One {
                                1
                            } else {
                                2
                            },
                            match self.config.flow {
                                FlowControl::None => "无流控",
                                FlowControl::Hardware => "RTS/CTS",
                                FlowControl::Software => "XON/XOFF",
                            }
                        )))
                        .child(div().flex_1())
                        .child(self.layout_controls(cx))
                        .when(!self.archive.replaying() && self.retry.is_some(), |d| {
                            d.child(Self::segment(
                                cx,
                                "stop-retry",
                                "取消重连",
                                false,
                                true,
                                |s, _, _| s.toggle(),
                            ))
                        })
                        .child(
                            div()
                                .text_color(rgb(
                                    if self.status == Status::Connected && !self.closing {
                                        GREEN
                                    } else {
                                        DIM
                                    },
                                ))
                                .child(status),
                        ),
                ),
            )
            .child(self.with_inspector(middle, window, cx))
            .child(
                row()
                    .h(px(32.))
                    .px_4()
                    .gap_4()
                    .bg(rgb(PANEL))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .text_size(px(12.))
                    .child(
                        div()
                            .text_color(rgb(appearance::direction_color(Direction::Rx)))
                            .child(format!(
                                "{}RX  {} B",
                                if self.archive.replaying() {
                                    "实时 "
                                } else {
                                    ""
                                },
                                self.rx
                            )),
                    )
                    .child(
                        div()
                            .text_color(rgb(appearance::direction_color(Direction::Tx)))
                            .child(format!("TX  {} B", self.tx)),
                    )
                    .child(muted(format!(
                        "缓存 {} / {}",
                        self.blocks.blocks().len(),
                        uart::LIMIT
                    )))
                    .when(self.recording.running(), |d| d.child(muted("● 记录中")))
                    .child(muted(format!("已移出 {}", self.skipped)))
                    .child(div().flex_1())
                    .when_some(self.owner.as_ref(), |d, owner| {
                        d.child(
                            div()
                                .truncate()
                                .max_w(px(190.))
                                .text_color(rgb(0xf1c27d))
                                .child(format!("占用中  ·  {owner}")),
                        )
                    })
                    .when(self.status == Status::Connected, |d| {
                        d.child(muted(format!("人工待发 {}", self.pending)))
                    })
                    .when(!self.archive.replaying() && self.pending > 0, |d| {
                        d.child(Self::segment(
                            cx,
                            "cancel-pending",
                            "取消待发",
                            false,
                            true,
                            |s, _, _| s.cancel_pending(),
                        ))
                    })
                    .child(if self.archive.replaying() {
                        "只读回放"
                    } else if self.paused {
                        "显示已暂停"
                    } else if self.follow {
                        "实时跟随"
                    } else {
                        "自由滚动"
                    }),
            )
    }
}
