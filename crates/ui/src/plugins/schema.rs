//! Generic declarative UI renderer for plugin-contributed tabs, sidebars and schema nodes.
//! No plugin IDs are special-cased; every layout comes from the validated manifest or
//! runtime `ui_update` messages.

use super::*;
use rustcom_plugin_host::{
    UiAction, UiActionContribution, UiDocument, UiNode, UiSidebarPanel, UiSlot, UiTabItem, UiTone,
};

fn tone_color(tone: UiTone) -> u32 {
    match tone {
        UiTone::Neutral => TEXT,
        UiTone::Muted => DIM,
        UiTone::Info => BLUE,
        UiTone::Success => GREEN,
        UiTone::Warning => 0xf1c27d,
        UiTone::Danger => 0xff938b,
    }
}

fn tone_bg(tone: UiTone) -> u32 {
    match tone {
        UiTone::Neutral => 0x222832,
        UiTone::Muted => 0x1d242c,
        UiTone::Info => 0x1b3044,
        UiTone::Success => 0x243a22,
        UiTone::Warning => 0x3b3122,
        UiTone::Danger => 0x402524,
    }
}

fn tone_border(tone: UiTone) -> u32 {
    match tone {
        UiTone::Neutral | UiTone::Muted => LINE,
        UiTone::Info => 0x355a78,
        UiTone::Success => 0x3b5a35,
        UiTone::Warning => 0x805b32,
        UiTone::Danger => 0x80403b,
    }
}

impl Desktop {
    pub(super) fn schema_plugin_view(
        &mut self,
        plugin: Plugin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_fields_for_plugin(&plugin.id, window, cx);
        self.ensure_runtime_ui(&plugin);

        let mut content = col().gap_3();
        let mut header = row()
            .gap_2()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(plugin.name.clone()),
            )
            .child(muted(format!("v{}", plugin.version)))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(GREEN))
                    .child("已启用"),
            )
            .child(div().flex_1());
        if let Some(contributions) = plugin.contributes.clone() {
            for action in &contributions.toolbar {
                header = header.child(self.schema_action_button(
                    &plugin,
                    action,
                    cx,
                ));
            }
        }
        header = header.child(Self::button(
            cx,
            "schema-plugin-manager",
            "插件管理",
            false,
            |s, _, cx| s.navigate(Page::Plugins, cx),
        ));
        content = content.child(header);

        if let Some(error) = self.plugins.ui_runtime_error.clone() {
            content = content.child(feedback("schema-runtime-error", Err(error)));
        }
        if let Some(pending) = self
            .plugins
            .pending_confirm
            .as_ref()
            .filter(|pending| pending.plugin == plugin.id)
            .cloned()
        {
            content = content.child(self.confirm_panel(&pending, cx));
        }

        if let Some(contributions) = plugin.contributes.clone() {
            if !contributions.tabs.is_empty() {
                let active = self.plugins.ui_tab_index(&plugin.id, &contributions.tabs);
                let mut nav = row().gap_2().flex_wrap();
                if contributions.tabs.len() > 1 {
                    for tab in &contributions.tabs {
                        let selected = tab.id == contributions.tabs[active].id;
                        let plugin_id = plugin.id.clone();
                        let tab_id = tab.id.clone();
                        let id = SharedString::from(format!(
                            "schema-tab-{}-{}",
                            plugin.id, tab.id
                        ));
                        let button = if let Some(icon) = tab.icon.as_deref() {
                            Self::segment_icon(
                                cx,
                                id,
                                icon,
                                tab.title.clone(),
                                selected,
                                true,
                                move |s, _, cx| {
                                    s.plugins.set_ui_tab(&plugin_id, &tab_id);
                                    cx.notify();
                                },
                            )
                        } else {
                            Self::segment(
                                cx,
                                id,
                                tab.title.clone(),
                                selected,
                                true,
                                move |s, _, cx| {
                                    s.plugins.set_ui_tab(&plugin_id, &tab_id);
                                    cx.notify();
                                },
                            )
                            .h(px(34.))
                            .px_3()
                        };
                        nav = nav.child(button);
                    }
                    content = content.child(nav);
                }
                let tab = &contributions.tabs[active];
                let document = self
                    .plugins
                    .runtime_schema(&plugin.id, &tab.id)
                    .cloned()
                    .unwrap_or_else(|| tab.ui.clone());
                let page = self.schema_node(
                    &plugin,
                    &document.root,
                    cx,
                    &format!("{}/{}", plugin.id, tab.id),
                );
                if contributions.sidebar_panels.is_empty() {
                    content = content.child(page);
                } else {
                    let mut side = col().gap_3();
                    for panel in &contributions.sidebar_panels {
                        let panel_doc = self
                            .plugins
                            .runtime_schema(&plugin.id, &panel.id)
                            .cloned()
                            .unwrap_or_else(|| panel.ui.clone());
                        side = side.child(self.schema_sidebar_card(
                            &plugin,
                            panel,
                            &panel_doc,
                            cx,
                        ));
                    }
                    content = content.child(
                        row()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(col().gap_3().child(page)),
                            )
                            .child(div().w(px(420.)).flex_shrink_0().child(side)),
                    );
                }
            }
            if !contributions.floating_actions.is_empty() {
                let mut bar = row()
                    .gap_2()
                    .flex_wrap()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(muted("快捷操作"));
                for action in &contributions.floating_actions {
                    bar = bar.child(self.schema_action_button(&plugin, action, cx));
                }
                content = content.child(bar);
            }
        } else if let Some(document) = plugin.ui.clone() {
            let document = self
                .plugins
                .runtime_schema(&plugin.id, "main")
                .cloned()
                .unwrap_or(document);
            content = content.child(self.schema_node(
                &plugin,
                &document.root,
                cx,
                &format!("{}/main", plugin.id),
            ));
        }

        col().flex_1().min_w_0().min_h_0().child(
            col()
                .id(SharedString::from(format!("schema-plugin-view-{}", plugin.id)))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_6()
                .child(content),
        )
    }

    fn ensure_runtime_ui(&mut self, plugin: &Plugin) {
        if !plugin.capabilities.iter().any(|c| c == "ui.runtime") {
            return;
        }
        let running = self
            .plugins
            .host
            .as_ref()
            .is_some_and(|host| host.ui_running(&plugin.id));
        if !running {
            self.plugins.ui_runtime_error = self
                .plugins
                .host
                .as_mut()
                .and_then(|host| host.start_ui(&plugin.id).err());
        }
    }

    fn schema_sidebar_card(
        &self,
        plugin: &Plugin,
        panel: &UiSidebarPanel,
        document: &UiDocument,
        cx: &Context<Self>,
    ) -> Div {
        col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14.))
                    .child(panel.title.clone()),
            )
            .child(self.schema_node(
                plugin,
                &document.root,
                cx,
                &format!("{}/sidebar/{}", plugin.id, panel.id),
            ))
    }

    fn schema_action_button(
        &self,
        plugin: &Plugin,
        action: &UiActionContribution,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let command = plugin
            .commands
            .iter()
            .find(|command| command.id == action.command);
        let eligible = command.is_some_and(|command| self.command_eligible(plugin, command));
        let plugin_id = plugin.id.clone();
        let command_id = action.command.clone();
        let id = SharedString::from(format!("schema-action-{}-{}", plugin.id, action.id));
        let inner = if let Some(icon) = action.icon.as_deref() {
            Self::segment_icon(
                cx,
                id,
                icon,
                action.title.clone(),
                false,
                eligible,
                move |s, window, cx| {
                    s.request_plugin_command_with_window(
                        &plugin_id,
                        &command_id,
                        window,
                        cx,
                    );
                },
            )
        } else {
            Self::segment(
                cx,
                id,
                action.title.clone(),
                false,
                eligible,
                move |s, window, cx| {
                    s.request_plugin_command_with_window(
                        &plugin_id,
                        &command_id,
                        window,
                        cx,
                    );
                },
            )
            .h(px(32.))
            .px_3()
        };
        inner
    }

    fn request_schema_command(
        &mut self,
        plugin_id: &str,
        command_id: &str,
        explicit_input: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.pending_confirm.is_some() {
            self.plugins.error = Some("请先确认或取消当前操作".into());
            return;
        }
        let prepared = self
            .command_context(plugin_id, command_id)
            .and_then(|(plugin, command)| {
                self.check_command_ready(&plugin, &command)?;
                let values = if command.fields.is_empty() {
                    BTreeMap::new()
                } else {
                    self.collect_field_values(&plugin, &command, cx)
                };
                let legacy = explicit_input.as_deref().unwrap_or("");
                prepare_command_request(&plugin, &command, &values, legacy)
            });
        self.apply_prepared_request(prepared);
    }

    fn schema_node(
        &self,
        plugin: &Plugin,
        node: &UiNode,
        cx: &Context<Self>,
        path: &str,
    ) -> Div {
        match node {
            UiNode::Stack { children } => col().gap_3().children(
                children
                    .iter()
                    .map(|child| self.schema_node(plugin, child, cx, path)),
            ),
            UiNode::Row { children } | UiNode::Toolbar { children } => row()
                .gap_2()
                .flex_wrap()
                .children(children.iter().map(|child| self.schema_node(plugin, child, cx, path))),
            UiNode::Columns { children } => row().gap_3().children(children.iter().map(|child| {
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.schema_node(plugin, child, cx, path))
            })),
            UiNode::Card {
                title,
                subtitle,
                children,
            } => col()
                .gap_2()
                .p_4()
                .rounded_lg()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(LINE))
                .when(!title.trim().is_empty(), |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child(title.clone()),
                    )
                })
                .when(!subtitle.trim().is_empty(), |d| d.child(muted(subtitle.clone())))
                .children(
                    children
                        .iter()
                        .map(|child| self.schema_node(plugin, child, cx, path)),
                ),
            UiNode::Tabs {
                id,
                selected,
                items,
            } => self.schema_tabs(plugin, id, selected.as_deref(), items, cx),
            UiNode::Divider => div().h(px(1.)).bg(rgb(LINE)),
            UiNode::Heading { text, subtitle } => col()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(18.))
                        .child(text.clone()),
                )
                .when(!subtitle.trim().is_empty(), |d| {
                    d.child(muted(subtitle.clone()))
                }),
            UiNode::Text { text, tone, mono } => div()
                .text_color(rgb(tone_color(*tone)))
                .when(*mono, |d| d.font_family("Consolas"))
                .child(text.clone()),
            UiNode::Badge { text, tone } => div()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(tone_bg(*tone)))
                .text_color(rgb(tone_color(*tone)))
                .text_size(px(12.))
                .child(text.clone()),
            UiNode::KeyValue { title, items } => col()
                .gap_2()
                .p_3()
                .rounded_md()
                .bg(rgb(BG))
                .border_1()
                .border_color(rgb(LINE))
                .when(!title.trim().is_empty(), |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                })
                .children(items.iter().map(|item| {
                    row()
                        .gap_3()
                        .items_start()
                        .child(
                            div()
                                .w(px(150.))
                                .flex_shrink_0()
                                .text_color(rgb(DIM))
                                .text_size(px(12.))
                                .child(item.key.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(rgb(TEXT))
                                .child(item.value.clone()),
                        )
                })),
            UiNode::Button {
                id,
                label,
                icon,
                tone,
                action,
            } => {
                let enabled = match action {
                    UiAction::Command { command, .. } => plugin
                        .commands
                        .iter()
                        .find(|candidate| candidate.id == *command)
                        .is_some_and(|command| self.command_eligible(plugin, command)),
                    UiAction::Event { .. } => true,
                };
                let plugin_id = plugin.id.clone();
                let component = id.clone();
                let action = action.clone();
                let element_id = SharedString::from(format!("schema-node-{}-{}", plugin.id, id));
                let selected = !matches!(tone, UiTone::Neutral | UiTone::Muted);
                let mut button = if let Some(icon) = icon.as_deref() {
                    Self::segment_icon(
                        cx,
                        element_id,
                        icon,
                        label.clone(),
                        selected,
                        enabled,
                        move |s, _, cx| {
                            schema_dispatch(s, &plugin_id, &component, &action, cx);
                        },
                    )
                } else {
                    Self::segment(
                        cx,
                        element_id,
                        label.clone(),
                        selected,
                        enabled,
                        move |s, _, cx| {
                            schema_dispatch(s, &plugin_id, &component, &action, cx);
                        },
                    )
                    .h(px(32.))
                    .px_3()
                };
                if !matches!(tone, UiTone::Neutral) {
                    button = button.text_color(rgb(tone_color(*tone)));
                }
                div().child(button)
            }
            UiNode::Form {
                id,
                command,
                title,
                submit_label,
            } => {
                let Some(command_spec) = plugin
                    .commands
                    .iter()
                    .find(|candidate| candidate.id == *command)
                else {
                    return self.schema_empty("命令未声明", command.as_str());
                };
                let eligible = self.command_eligible(plugin, command_spec);
                let plugin_id = plugin.id.clone();
                let command_id = command.clone();
                col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .when(!title.trim().is_empty(), |d| {
                        d.child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title.clone()),
                        )
                    })
                    .children(
                        command_spec
                            .fields
                            .iter()
                            .map(|field| self.render_field(plugin, command_spec, field, cx)),
                    )
                    .child(
                        row().gap_2().flex_wrap().child(
                            Self::segment(
                                cx,
                                SharedString::from(format!(
                                    "schema-form-{}-{}",
                                    plugin.id, id
                                )),
                                if submit_label.trim().is_empty() {
                                    command_spec.title.clone()
                                } else {
                                    submit_label.clone()
                                },
                                true,
                                eligible,
                                move |s, window, cx| {
                                    s.request_plugin_command_with_window(
                                        &plugin_id,
                                        &command_id,
                                        window,
                                        cx,
                                    );
                                },
                            )
                            .h(px(32.))
                            .px_3(),
                        ),
                    )
            }
            UiNode::Alert { tone, title, text } => col()
                .gap_1()
                .p_3()
                .rounded_md()
                .bg(rgb(tone_bg(*tone)))
                .border_1()
                .border_color(rgb(tone_border(*tone)))
                .when(!title.trim().is_empty(), |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(tone_color(*tone)))
                            .child(title.clone()),
                    )
                })
                .child(
                    div()
                        .text_color(rgb(tone_color(*tone)))
                        .child(text.clone()),
                ),
            UiNode::Progress {
                label,
                value,
                max,
                detail,
            } => {
                let ratio = if *max == 0 {
                    0.0
                } else {
                    (*value as f32 / *max as f32).clamp(0.0, 1.0)
                };
                col()
                    .gap_1()
                    .child(muted(label.clone()))
                    .child(
                        div()
                            .w(px(260.))
                            .h(px(8.))
                            .rounded_full()
                            .bg(rgb(0x222832))
                            .child(
                                div()
                                    .h(px(8.))
                                    .w(px(260.0 * ratio))
                                    .rounded_full()
                                    .bg(rgb(BLUE)),
                            ),
                    )
                    .when(!detail.trim().is_empty(), |d| d.child(muted(detail.clone())))
            }
            UiNode::Code { title, lines } => col()
                .gap_1()
                .p_3()
                .rounded_md()
                .bg(rgb(0x0b1015))
                .border_1()
                .border_color(rgb(LINE))
                .when(!title.trim().is_empty(), |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "schema-code-{}-{}",
                            plugin.id, path
                        )))
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .font_family("Consolas")
                        .text_size(px(12.))
                        .children(lines.iter().map(|line| div().child(line.clone()))),
                ),
            UiNode::List { title, items } => col()
                .gap_1()
                .when(!title.trim().is_empty(), |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                })
                .children(items.iter().map(|item| {
                    row()
                        .gap_2()
                        .child(muted("•"))
                        .child(div().flex_1().min_w_0().child(item.clone()))
                })),
            UiNode::Table {
                title,
                columns,
                rows,
            } => col()
                .gap_1()
                .p_3()
                .rounded_md()
                .bg(rgb(BG))
                .border_1()
                .border_color(rgb(LINE))
                .when(!title.trim().is_empty(), |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                })
                .child(
                    row()
                        .gap_2()
                        .text_color(rgb(DIM))
                        .text_size(px(12.))
                        .children(columns.iter().map(|column| {
                            div().flex_1().min_w_0().child(column.clone())
                        })),
                )
                .children(rows.iter().map(|row_cells| {
                    row().gap_2().children(row_cells.iter().map(|cell| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(TEXT))
                            .child(cell.clone())
                    }))
                })),
            UiNode::Empty { title, hint } => self.schema_empty(title, hint),
            UiNode::HostSlot { slot, title } => {
                self.schema_slot(plugin, *slot, title, cx, path)
            }
        }
    }

    fn schema_tabs(
        &self,
        plugin: &Plugin,
        id: &str,
        selected: Option<&str>,
        items: &[UiTabItem],
        cx: &Context<Self>,
    ) -> Div {
        if items.is_empty() {
            return self.schema_empty("暂无页面", "");
        }
        let key = format!("{}/tabs/{}", plugin.id, id);
        let fallback = selected.unwrap_or(&items[0].id);
        let active = self.plugins.ui_widget(&key, fallback);
        let mut bar = row().gap_2().flex_wrap();
        for item in items {
            let is_selected = item.id == active;
            let widget_key = key.clone();
            let item_id = item.id.clone();
            let segment_id = SharedString::from(format!(
                "schema-tabs-{}-{}-{}",
                plugin.id, id, item.id
            ));
            bar = bar.child(Self::segment(
                cx,
                segment_id,
                item.title.clone(),
                is_selected,
                true,
                move |s, _, cx| {
                    s.plugins
                        .set_ui_widget(widget_key.clone(), item_id.clone());
                    cx.notify();
                },
            ));
        }
        let active_item = items
            .iter()
            .find(|item| item.id == active)
            .unwrap_or(&items[0]);
        col().gap_3().child(bar).children(active_item.children.iter().map(
            |child| self.schema_node(plugin, child, cx, &format!("{}/{}", key, active_item.id)),
        ))
    }

    fn schema_slot(
        &self,
        plugin: &Plugin,
        slot: UiSlot,
        title: &str,
        cx: &Context<Self>,
        _path: &str,
    ) -> Div {
        match slot {
            UiSlot::Connection => self.schema_connection_slot(plugin, cx),
            UiSlot::Panels => {
                let mut body = col().gap_2();
                if !title.trim().is_empty() {
                    body = body.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.to_owned()),
                    );
                }
                let rendered = self.plugins.tools.render(&plugin.id);
                match rendered {
                    Some(tools) => body.child(tools),
                    None => body.child(muted("暂无设备面板或日志。运行命令或开始只读观察后显示。")),
                }
            }
            UiSlot::Result => self.schema_result_slot(plugin, cx),
        }
    }

    fn schema_empty(&self, title: &str, hint: &str) -> Div {
        col()
            .gap_1()
            .p_4()
            .items_center()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
            .when(!hint.trim().is_empty(), |d| d.child(muted(hint.to_owned())))
    }

    fn schema_connection_slot(&self, plugin: &Plugin, cx: &Context<Self>) -> Div {
        let port_info = self.plugin_port_info(plugin);
        let connected = port_info.connected;
        let status = port_info.status.clone();
        let status_label = crate::desktop::status_text(
            &status,
            port_info.follow && self.closing,
            port_info.follow && self.retry.is_some(),
        );
        let status_color = if connected {
            GREEN
        } else if matches!(status, Status::Failed(_)) {
            0xff938b
        } else if (port_info.follow && self.closing) || status == Status::Opening {
            0xffcf89
        } else {
            DIM
        };
        let observe = plugin.capabilities.iter().any(|c| c == "serial.observe");
        let has_serial = plugin.commands.iter().any(|command| command.serial);
        let own_running = self.plugins.running_for(&plugin.id);
        let busy = self.plugins.busy;
        let observing = self
            .plugins
            .host
            .as_ref()
            .is_some_and(|host| host.observing(&plugin.id));
        let can_choose = !busy && !own_running;

        let mut card = col()
            .gap_2()
            .p_4()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .justify_between()
                    .child(
                        row()
                            .gap_2()
                            .child(muted(if port_info.follow {
                                "当前串口（跟随串口页）"
                            } else {
                                "插件所选串口"
                            }))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_color(rgb(if connected { GREEN } else { TEXT }))
                                    .child(self.discovery.label(&port_info.port)),
                            )
                            .child(muted(format!("{} baud", port_info.config.baud))),
                    )
                    .child(
                        row()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(8.))
                                    .h(px(8.))
                                    .rounded_full()
                                    .bg(rgb(status_color)),
                            )
                            .child(
                                div()
                                    .text_color(rgb(status_color))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(status_label.to_owned()),
                            ),
                    ),
            );
        if has_serial || observe {
            let choice = self.plugin_port_choice(&plugin.id);
            let options = self.plugin_port_options(&plugin.id);
            let mut ports = row().gap_1().flex_wrap();
            let id = plugin.id.clone();
            ports = ports.child(
                Self::segment(
                    cx,
                    SharedString::from(format!("schema-port-follow-{}", plugin.id)),
                    "跟随串口页",
                    matches!(choice, ports::PortChoice::Follow),
                    can_choose,
                    move |s, _, cx| s.select_plugin_port(&id, None, cx),
                )
                .h(px(30.))
                .px_2(),
            );
            for (index, port) in options.iter().enumerate() {
                let selected = matches!(
                    &choice,
                    ports::PortChoice::Port(chosen) if uart::same_port(chosen, port)
                );
                let id = plugin.id.clone();
                let chosen = port.clone();
                ports = ports.child(
                    Self::segment(
                        cx,
                        SharedString::from(format!(
                            "schema-port-{}-{index}",
                            plugin.id
                        )),
                        self.discovery.label(port),
                        selected,
                        can_choose,
                        move |s, _, cx| {
                            s.select_plugin_port(&id, Some(chosen.clone()), cx)
                        },
                    )
                    .h(px(30.))
                    .px_2(),
                );
            }
            card = card.child(ports);
            let mut actions = row().gap_2().flex_wrap();
            if !port_info.follow && !port_info.leased {
                let id = plugin.id.clone();
                actions = actions.child(
                    Self::segment(
                        cx,
                        SharedString::from(format!("schema-port-open-{}", plugin.id)),
                        "打开所选端口",
                        true,
                        can_choose,
                        move |s, _, cx| s.open_plugin_port(&id, cx),
                    )
                    .h(px(30.))
                    .px_3(),
                );
            } else if !port_info.follow
                && matches!(status, Status::Failed(_) | Status::Closed)
            {
                let id = plugin.id.clone();
                actions = actions.child(
                    Self::segment(
                        cx,
                        SharedString::from(format!("schema-port-reconnect-{}", plugin.id)),
                        if matches!(status, Status::Failed(_)) {
                            "重连端口"
                        } else {
                            "打开端口"
                        },
                        true,
                        can_choose,
                        move |s, _, cx| s.reconnect_plugin_port(&id, cx),
                    )
                    .h(px(30.))
                    .px_3(),
                );
            }
            if observe {
                let id = plugin.id.clone();
                actions = actions.child(
                    Self::segment(
                        cx,
                        SharedString::from(format!("schema-observe-{}", plugin.id)),
                        if observing {
                            "只读观察中 · 停止"
                        } else {
                            "开始只读观察"
                        },
                        observing,
                        !busy && (connected || observing),
                        move |s, _, _| s.toggle_observer(&id),
                    )
                    .h(px(30.))
                    .px_3(),
                );
            }
            card = card.child(actions);
            if !connected {
                card = card.child(muted(if port_info.follow {
                    "串口页当前端口未连接：请先到“串口”页连接设备，或为插件选择独立端口。"
                } else if port_info.leased {
                    "所选端口尚未连接，请检查设备后重连。"
                } else {
                    "所选端口尚未打开，请在插件端口区打开所选端口。"
                }));
            }
        } else {
            card = card.child(muted("离线插件不访问串口。"));
        }
        card
    }

    fn schema_result_slot(&self, plugin: &Plugin, cx: &Context<Self>) -> Div {
        let running = self.plugins.running_for(&plugin.id);
        let output = self.plugins.outputs.get(&plugin.id).cloned();
        let error = self.plugins.error.clone();
        let mut card = col().gap_2();
        if running {
            let id = plugin.id.clone();
            card = card.child(
                row()
                    .gap_2()
                    .child(muted("当前插件运行中…"))
                    .child(Self::button(
                        cx,
                        "schema-cancel-running",
                        "取消运行",
                        false,
                        move |s, _, _| s.plugins.cancel_running_for(&id),
                    )),
            );
        }
        if let Some(result) = output {
            card = card.child(feedback("schema-output", result));
        }
        if let Some(error) = error {
            card = card.child(feedback("schema-error", Err(error)));
        }
        if !running
            && !self.plugins.outputs.contains_key(&plugin.id)
            && self.plugins.error.is_none()
        {
            card = card.child(muted("尚无运行结果。"));
        }
        card
    }
}

fn schema_dispatch(
    desktop: &mut Desktop,
    plugin_id: &str,
    component: &str,
    action: &UiAction,
    cx: &mut Context<Desktop>,
) {
    match action {
        UiAction::Command { command, input } => {
            desktop.request_schema_command(plugin_id, command, input.clone(), cx);
        }
        UiAction::Event { event, payload } => {
            let result = desktop
                .plugins
                .host
                .as_mut()
                .map_or_else(
                    || Err("本地插件尚未就绪".to_string()),
                    |host| host.ui_event(plugin_id, component, event, payload),
                );
            desktop.plugins.ui_runtime_error = result.err();
        }
    }
}
