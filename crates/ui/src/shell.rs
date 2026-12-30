use super::*;

#[derive(Clone)]
struct NavPluginDrag {
    id: String,
    label: SharedString,
}

impl Render for NavPluginDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(0x243222))
            .border_1()
            .border_color(rgb(GREEN))
            .text_size(px(12.))
            .text_color(rgb(GREEN))
            .shadow_lg()
            .child(self.label.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum NavTarget {
    Terminal,
    Plugin(String),
    History,
    Plugins,
}

#[cfg(test)]
pub(super) fn nav_order_for(plugins: &[rustcom_plugin_host::Plugin]) -> Vec<NavTarget> {
    nav_order_with_preference(plugins, &[])
}

pub(super) fn nav_order_with_preference(
    plugins: &[rustcom_plugin_host::Plugin],
    preferred: &[String],
) -> Vec<NavTarget> {
    let mut order = vec![NavTarget::Terminal];
    let mut tab_plugins: Vec<&rustcom_plugin_host::Plugin> = plugins
        .iter()
        .filter(|plugin| plugin.enabled && plugin.tab.is_some())
        .collect();
    // Apply saved user order for plugins; newly installed plugins append at the end of the plugin section.
    tab_plugins.sort_by_key(|plugin| {
        preferred
            .iter()
            .position(|id| id == &plugin.id)
            .unwrap_or(usize::MAX)
    });
    for plugin in tab_plugins {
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

    pub(crate) fn nav_logical_width(&self) -> f32 {
        if self.nav_hidden {
            0.0
        } else if self.icon_only_menu {
            48.0
        } else {
            72.0
        }
    }

    pub(crate) fn rail_logical_width(&self) -> f32 {
        if self.inspector.hidden {
            0.0
        } else if self.icon_only_menu {
            38.0
        } else {
            48.0
        }
    }

    pub(super) fn reorder_plugin_nav(&mut self, dragged_id: &str, target_id: &str) {
        if dragged_id == target_id {
            return;
        }
        let mut current: Vec<String> =
            nav_order_with_preference(&self.plugins.entries, &self.plugin_nav_order)
                .into_iter()
                .filter_map(|item| match item {
                    NavTarget::Plugin(id) => Some(id),
                    _ => None,
                })
                .collect();
        let Some(from_idx) = current.iter().position(|id| id == dragged_id) else {
            return;
        };
        let Some(to_idx) = current.iter().position(|id| id == target_id) else {
            return;
        };
        if from_idx == to_idx {
            return;
        }
        let moved = current.remove(from_idx);
        current.insert(to_idx, moved);
        // Preserve any saved IDs of currently disabled/uninstalled plugins at the end.
        for id in &self.plugin_nav_order {
            if !current.contains(id) {
                current.push(id.clone());
            }
        }
        current.truncate(64);
        self.plugin_nav_order = current;
        self.flush_preferences();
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
        icon_only: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let color = if active { GREEN } else { DIM };
        let label: SharedString = label.into();
        let icon_size = if icon_only { px(20.) } else { px(23.) };
        let icon = match image {
            Some(data) => svg().data(data).size(icon_size).text_color(rgb(color)),
            None if icon_svg.is_some() => plugin_icon(icon_svg, None)
                .size(icon_size)
                .text_color(rgb(color)),
            None => svg()
                .path(icon_path.unwrap_or_else(|| "icons/puzzle.svg".into()))
                .size(icon_size)
                .text_color(rgb(color)),
        };
        let tip = label.clone();
        col()
            .id(id)
            .flex_shrink_0()
            .w_full()
            .items_center()
            .justify_center()
            .gap_1()
            .px_1()
            .h(if icon_only { px(40.) } else { px(58.) })
            .cursor_pointer()
            .rounded_lg()
            .text_size(px(12.))
            .text_color(rgb(color))
            .when(active, |d| d.bg(rgb(0x243222)))
            .hover(|d| d.bg(rgb(LINE)))
            .child(icon)
            .when(!icon_only, |d| {
                d.child(div().max_w_full().truncate().child(label))
            })
            .when(icon_only, |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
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
        let icon_only = self.icon_only_menu;
        for target in nav_order_with_preference(&self.plugins.entries, &self.plugin_nav_order) {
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
                        icon_only,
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
                    let drag_id = id.clone();
                    let drag_label = SharedString::from(label.clone());
                    let drop_target = id.clone();
                    let item = Self::nav_item(
                        cx,
                        SharedString::from(format!("plugin-nav-{id}")),
                        label,
                        None,
                        icon_svg,
                        icon_path,
                        active,
                        icon_only,
                        move |s, _, cx| s.navigate(target.clone(), cx),
                    )
                    .on_drag(
                        NavPluginDrag {
                            id: drag_id,
                            label: drag_label,
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                    .drag_over::<NavPluginDrag>(|style, _, _, _| {
                        style.border_t_2().border_color(rgb(GREEN))
                    })
                    .on_drop(cx.listener(move |s, drag: &NavPluginDrag, _, cx| {
                        s.reorder_plugin_nav(&drag.id, &drop_target);
                        cx.notify();
                    }));
                    scroll = scroll.child(item);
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
                        icon_only,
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
                        icon_only,
                        |s, _, cx| s.navigate(Page::Plugins, cx),
                    ));
                }
            }
        }
        col()
            .w(if icon_only { px(48.) } else { px(72.) })
            .flex_shrink_0()
            .bg(rgb(0x0e1014))
            .border_r_1()
            .border_color(rgb(LINE))
            .px(if icon_only { px(5.) } else { px(8.) })
            .py_2()
            .gap(if icon_only { px(6.) } else { px(8.) })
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
                icon_only,
                |s, _, cx| s.navigate(Page::Settings, cx),
            ))
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.plugins.pending_host_blur {
            self.plugins.pending_host_blur = false;
            window.defer(cx, |window, cx| {
                window.blur(cx);
            });
        }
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
            .capture_any_mouse_down(cx.listener(|s, ev: &MouseDownEvent, window, cx| {
                if ev.button == MouseButton::Right {
                    cx.stop_propagation();
                    return;
                }
                s.plugins.last_host_click = Some(std::time::Instant::now());
                s.plugins.pending_host_blur = false;
                s.reclaim_host_focus(window);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, window, cx| {
                if !window.default_prevented() {
                    window.blur(cx);
                    cx.notify();
                }
            }))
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
            .when(self.custom_baud_modal, |root| {
                root.child(
                    div()
                        .id("custom-baud-backdrop")
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgba(0x00000066))
                        .occlude()
                        .capture_any_mouse_down(cx.listener(|_, ev: &MouseDownEvent, _, cx| {
                            if ev.button == MouseButton::Right {
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            col()
                                .w(px(360.))
                                .p_4()
                                .gap_3()
                                .rounded_xl()
                                .bg(rgb(PANEL))
                                .border_1()
                                .border_color(rgb(LINE))
                                .shadow_lg()
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::BOLD)
                                        .child("添加自定义波特率"),
                                )
                                .child(muted(
                                    "保存至全局设置，串口页及插件均可直接选用（50 ~ 4000000）。",
                                ))
                                .child(Input::new(&self.custom_baud_input))
                                .when_some(self.custom_baud_error.clone(), |c, err| {
                                    c.child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(0xff938b))
                                            .child(err),
                                    )
                                })
                                .child(
                                    row()
                                        .justify_end()
                                        .gap_2()
                                        .child(Self::button(
                                            cx,
                                            "custom-baud-cancel",
                                            "取消",
                                            false,
                                            |s, _, _| {
                                                s.custom_baud_modal = false;
                                                s.custom_baud_error = None;
                                            },
                                        ))
                                        .child(Self::button(
                                            cx,
                                            "custom-baud-ok",
                                            "添加并应用",
                                            true,
                                            |s, w, cx| {
                                                let raw =
                                                    s.custom_baud_input.read(cx).value().to_string();
                                                match s.add_custom_baud(&raw, true) {
                                                    Ok(_) => {
                                                        s.custom_baud_error = None;
                                                        s.custom_baud_modal = false;
                                                        s.custom_baud_input.update(cx, |inp, cx| {
                                                            inp.set_value("", w, cx)
                                                        });
                                                    }
                                                    Err(err) => s.custom_baud_error = Some(err),
                                                }
                                            },
                                        )),
                                ),
                        ),
                )
            })
            .when_some(self.zoom_bubble, |root, (_, size)| {
                let is_default = (size - RX_FONT_DEFAULT).abs() < f32::EPSILON;
                let label = if is_default {
                    format!("{:.0} px（默认）", size)
                } else {
                    format!("{:.0} px", size)
                };
                let (bg, shadows) = match self.appearance {
                    appearance::Mode::Dark => (
                        rgba(0x1f2430eb),
                        vec![
                            BoxShadow {
                                color: rgba(0x0000005c).into(),
                                offset: point(px(0.), px(6.)),
                                blur_radius: px(20.),
                                spread_radius: px(0.),
                                inset: false,
                            },
                            BoxShadow {
                                color: rgba(0x00000033).into(),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(4.),
                                spread_radius: px(0.),
                                inset: false,
                            },
                        ],
                    ),
                    appearance::Mode::Light => (
                        rgba(0xffffffeb),
                        vec![
                            BoxShadow {
                                color: rgba(0x0f172a24).into(),
                                offset: point(px(0.), px(6.)),
                                blur_radius: px(20.),
                                spread_radius: px(0.),
                                inset: false,
                            },
                            BoxShadow {
                                color: rgba(0x0f172a14).into(),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(4.),
                                spread_radius: px(0.),
                                inset: false,
                            },
                        ],
                    ),
                };
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            row()
                                .px_5()
                                .py_2p5()
                                .gap_2()
                                .rounded_xl()
                                .bg(bg)
                                .shadow(shadows)
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(DIM))
                                        .child("字号"),
                                )
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .font_family("Consolas")
                                        .text_color(rgb(TEXT))
                                        .child(label),
                                ),
                        ),
                )
            })
    }
}
