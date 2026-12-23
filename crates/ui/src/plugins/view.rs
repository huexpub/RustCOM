use super::*;

impl Desktop {
    pub(crate) fn plugin_view(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_fields_for_plugin(id, window, cx);
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == id)
            .cloned()
        else {
            return self.plugin_unavailable(cx);
        };
        let port_info = self.plugin_port_info(&plugin);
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
        let exchange = plugin.capabilities.iter().any(|c| c == "serial.exchange");
        let flash = plugin.capabilities.iter().any(|c| c == "serial.flash");
        let stream = plugin.capabilities.iter().any(|c| c == "serial.stream");
        let accepts_legacy_hex = plugin
            .commands
            .iter()
            .any(|command| command.fields.is_empty() && !command.serial);
        let has_serial = plugin.commands.iter().any(|command| command.serial);
        let demo_blocked = plugin.commands.iter().any(|command| command.demo_only)
            && port_info.config.port != uart::DEMO;
        let own_running = self.plugins.running_for(&plugin.id);
        let busy = self.plugins.busy;
        let pending_for_plugin = self
            .plugins
            .pending_confirm
            .as_ref()
            .filter(|pending| pending.plugin == plugin.id)
            .cloned();
        let observing = self
            .plugins
            .host
            .as_ref()
            .is_some_and(|host| host.observing(&plugin.id));
        let groups = group_commands(&plugin);
        let grouped = !groups.is_empty();

        if plugin.ui_presentation == rustcom_plugin_host::UiPresentation::EmbeddedWindow {
            return self.embedded_plugin_view(plugin, window, cx);
        }
        if plugin.contributes.is_some() || plugin.ui.is_some() {
            return self.schema_plugin_view(plugin, window, cx);
        }

        let header = col()
            .gap_1()
            .child(
                row()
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
                    .child(div().flex_1())
                    .child(Self::button(
                        cx,
                        "open-plugin-manager",
                        "插件管理",
                        false,
                        |s, _, cx| s.navigate(Page::Plugins, cx),
                    )),
            )
            .child(
                muted(format!(
                    "ID  {}    ·    导航标签  {}    ·    来源  {}",
                    plugin.id,
                    plugin.tab.as_deref().unwrap_or("无独立页"),
                    plugin.source
                ))
                .truncate(),
            );

        let mut connection_card = col()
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
                                    .child(status_label),
                            ),
                    ),
            );
        if has_serial || observe {
            let choice = self.plugin_port_choice(&plugin.id);
            let options = self.plugin_port_options(&plugin.id);
            let can_choose = !busy && !own_running;
            let mut port_row = row()
                .flex_wrap()
                .gap_1()
                .child(muted("插件端口").w(px(60.)).flex_shrink_0())
                .child({
                    let id = plugin.id.clone();
                    Self::segment(
                        cx,
                        SharedString::from(format!("plugin-port-follow-{}", plugin.id)),
                        "跟随串口页",
                        matches!(choice, ports::PortChoice::Follow),
                        can_choose,
                        move |s, _, cx| s.select_plugin_port(&id, None, cx),
                    )
                });
            for (index, port) in options.iter().enumerate() {
                let selected = matches!(&choice, ports::PortChoice::Port(chosen) if uart::same_port(chosen, port));
                let id = plugin.id.clone();
                let chosen = port.clone();
                port_row = port_row.child(Self::segment(
                    cx,
                    SharedString::from(format!("plugin-port-{}-{index}", plugin.id)),
                    self.discovery.label(port),
                    selected,
                    can_choose,
                    move |s, _, cx| {
                        s.select_plugin_port(&id, Some(chosen.clone()), cx);
                    },
                ));
            }
            connection_card = connection_card.child(port_row);
            if port_info.follow {
                connection_card = connection_card.child(muted(if connected {
                    "跟随串口页当前端口：串口命令与只读观察使用这一共享会话。"
                } else if observe {
                    "串口页当前端口未连接：请先到“串口”页连接设备或模拟回环，也可改选独立端口。"
                } else {
                    "串口页当前端口未连接：请在“串口”页连接设备或模拟回环，串口命令才可用。"
                }));
            } else if port_info.leased {
                if let Some(shared) = &port_info.shared_note {
                    connection_card = connection_card.child(muted(shared.clone()));
                }
                connection_card = connection_card.child(match &status {
                    Status::Connected => muted(
                        "插件已打开所选端口；同一端口上的串口页、观察和其他插件共享会话与事务调度。",
                    ),
                    Status::Opening => muted("正在打开所选端口…"),
                    Status::Failed(error) => muted(format!("连接异常：{error}")),
                    Status::Closed => muted("所选端口当前未连接。"),
                });
                match &status {
                    Status::Failed(_) | Status::Closed => {
                        let id = plugin.id.clone();
                        connection_card = connection_card.child(
                            Self::segment(
                                cx,
                                SharedString::from(format!("plugin-port-reconnect-{}", plugin.id)),
                                if matches!(status, Status::Failed(_)) {
                                    "重连端口"
                                } else {
                                    "打开端口"
                                },
                                true,
                                !busy && !own_running,
                                move |s, _, cx| s.reconnect_plugin_port(&id, cx),
                            )
                            .h(px(30.))
                            .px_3(),
                        );
                    }
                    Status::Opening | Status::Connected => {}
                }
            } else {
                let id = plugin.id.clone();
                connection_card = connection_card
                    .child(muted(format!(
                        "所选端口 {} 尚未打开（将使用 {} baud）。与串口页或其他插件选择同一端口时自动共享同一会话。",
                        port_info.port, port_info.config.baud
                    )))
                    .child(
                        Self::segment(
                            cx,
                            SharedString::from(format!("plugin-port-open-{}", plugin.id)),
                            "打开所选端口",
                            true,
                            !busy && !own_running,
                            move |s, _, cx| s.open_plugin_port(&id, cx),
                        )
                        .h(px(30.))
                        .px_3(),
                    );
            }
        } else {
            connection_card = connection_card.child(muted("离线插件不访问串口。"));
        }

        let hints_card = col()
            .gap_1()
            .p_4()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(muted(format!(
                "权限  {}",
                permission_labels(&plugin).join("  ·  ")
            )))
            .child(muted(
                "执行引擎与设备结果由插件返回的面板字段实时展示，界面不硬编码后端实现或芯片结论。",
            ))
            .when(observe || exchange, |d| {
                d.child(muted(
                    "串口控制线（DTR/RTS）仅在命令事务内按清单权限变更，事务结束后恢复；只读观察不会向设备写入。",
                ))
            })
            .when(flash, |d| {
                d.child(muted(
                    "擦写 Flash 属于长操作，破坏性命令需二次确认，执行期间可取消运行。",
                ))
            })
            .when(stream, |d| {
                d.child(muted(
                    "串口流式读写占用当前事务并按块收发二进制数据，期间人工发送排队。取消、断开或超时后不会重放数据。",
                ))
            })
            .when(plugin.capabilities.iter().any(|c| c == "serial.configure"), |d| {
                d.child(muted("同一串口按提交顺序排队，最多等待 30 秒。事务可临时调速、清空接收缓冲区，结束后恢复原波特率和控制线。离线命令无需连接。"))
            })
            .when(!observe && !exchange && accepts_legacy_hex, |d| {
                d.child(muted("离线命令不访问串口，使用下方 HEX 输入运行。"))
            });

        let mut controls = col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(if grouped {
                "观察与运行"
            } else {
                "命令与观察"
            }));
        if accepts_legacy_hex {
            controls = controls.child(
                row().child(muted("HEX 输入")).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.plugins.input)),
                ),
            );
        }
        let observe_button = |plugin_id: String, cx: &Context<Self>| {
            Self::segment(
                cx,
                SharedString::from(format!("plugin-observe-{plugin_id}")),
                if observing {
                    "只读观察中 · 停止"
                } else {
                    "开始只读观察"
                },
                observing,
                !busy && (connected || observing),
                move |s, _, _| s.toggle_observer(&plugin_id),
            )
            .h(px(32.))
            .px_3()
        };
        if grouped {
            if observe {
                controls = controls.child(row().child(observe_button(plugin.id.clone(), cx)));
            } else if plugin.commands.is_empty() {
                controls = controls.child(muted("该插件未声明可执行命令。"));
            }
        } else {
            let mut flat_row = row().flex_wrap().gap_2();
            let simple: Vec<&Command> = plugin
                .commands
                .iter()
                .filter(|command| command.fields.is_empty())
                .collect();
            if simple.is_empty() && !observe && plugin.commands.is_empty() {
                flat_row = flat_row.child(muted("该插件未声明可执行命令。"));
            }
            for command in simple {
                flat_row = flat_row.child(self.compact_command(&plugin, command, cx));
            }
            if observe {
                flat_row = flat_row.child(observe_button(plugin.id.clone(), cx));
            }
            controls = controls.child(flat_row);
            let forms: Vec<&Command> = plugin
                .commands
                .iter()
                .filter(|command| !command.fields.is_empty())
                .collect();
            if !forms.is_empty() {
                controls = controls.child(
                    col().gap_2().children(
                        forms
                            .into_iter()
                            .map(|command| self.form_command(&plugin, command, cx)),
                    ),
                );
            }
        }
        if !connected {
            let mut unavailable = Vec::new();
            if has_serial {
                unavailable.push("串口命令已禁用");
            }
            if observe && !observing {
                unavailable.push("只读观察暂不可用");
            }
            if !unavailable.is_empty() {
                controls = controls.child(muted(format!(
                    "串口 {} 未连接：{}。{}",
                    port_info.port,
                    unavailable.join("，"),
                    if port_info.follow {
                        "请先在“串口”页连接设备或模拟回环，或为插件选择端口。"
                    } else if port_info.leased {
                        "请等待或重连所选端口。"
                    } else {
                        "请在插件端口区打开所选端口。"
                    }
                )));
            }
        }
        if demo_blocked {
            controls = controls.child(muted("部分命令仅允许在模拟回环端口使用。"));
        }
        if own_running {
            let cancel_id = plugin.id.clone();
            controls = controls.child(row().child(muted("当前插件运行中…")).child(Self::button(
                cx,
                SharedString::from(format!("cancel-plugin-{}", plugin.id)),
                "取消运行",
                false,
                move |s, _, _| {
                    s.plugins.cancel_running_for(&cancel_id);
                },
            )));
        }
        if let Some(other) = self
            .plugins
            .running()
            .filter(|running| *running != plugin.id)
            .map(str::to_owned)
        {
            controls = controls.child(muted(format!("其他插件在独立端口运行中…  {other}")));
        }
        if let Some(error) = self.plugins.error.clone() {
            controls = controls.child(feedback("plugin-error", Err(error)));
        }
        if let Some(result) = self.plugins.outputs.get(&plugin.id) {
            controls = controls.child(feedback("plugin-output", result.clone()));
        }

        let mut content = col()
            .gap_3()
            .child(header)
            .child(connection_card)
            .child(hints_card)
            .child(controls);
        if let Some(pending) = pending_for_plugin {
            content = content.child(self.confirm_panel(&pending, cx));
        }
        if let Some(tools) = self.plugins.tools.render(&plugin.id) {
            content = content.child(tools);
        } else {
            content = content.child(
                col()
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(muted(
                        "暂无设备信息或日志面板。运行命令或开始只读观察后，插件返回的面板会显示在这里。",
                    )),
            );
        }
        if grouped {
            for (index, group) in groups.iter().enumerate() {
                content = content.child(self.group_card(&plugin, index, group, cx));
            }
        }

        col().flex_1().min_w_0().min_h_0().child(
            col()
                .id(SharedString::from(format!("plugin-view-{}", plugin.id)))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_6()
                .child(content),
        )
    }

    pub(super) fn command_eligible(&self, plugin: &Plugin, command: &Command) -> bool {
        let info = self.plugin_port_info(plugin);
        !self.plugins.busy
            && !self.plugins.running_for(&plugin.id)
            && self.plugins.pending_confirm.is_none()
            && (!command.serial || info.connected)
            && (!command.demo_only || info.config.port == uart::DEMO)
    }

    fn compact_command(&self, plugin: &Plugin, command: &Command, cx: &Context<Self>) -> Div {
        let eligible = self.command_eligible(plugin, command);
        let plugin_id = plugin.id.clone();
        let command_id = command.id.clone();
        row()
            .gap_2()
            .items_center()
            .child(
                Self::segment(
                    cx,
                    SharedString::from(format!("plugin-cmd-{}-{}", plugin.id, command.id)),
                    command.title.clone(),
                    true,
                    eligible,
                    move |s, window, cx| {
                        s.request_plugin_command_with_window(&plugin_id, &command_id, window, cx)
                    },
                )
                .h(px(32.))
                .px_3(),
            )
            .when_some(command_timeout_hint(command), |d, hint| {
                d.child(muted(hint))
            })
            .when(
                command
                    .confirm
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty()),
                |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(0xf1c27d))
                            .child("需确认"),
                    )
                },
            )
    }

    pub(super) fn form_command(&self, plugin: &Plugin, command: &Command, cx: &Context<Self>) -> Div {
        let eligible = self.command_eligible(plugin, command);
        let plugin_id = plugin.id.clone();
        let command_id = command.id.clone();
        col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .children(
                command
                    .fields
                    .iter()
                    .map(|field| self.render_field(plugin, command, field, cx)),
            )
            .child(
                row()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Self::segment(
                            cx,
                            SharedString::from(format!("plugin-cmd-{}-{}", plugin.id, command.id)),
                            command.title.clone(),
                            true,
                            eligible,
                            move |s, window, cx| {
                                s.request_plugin_command_with_window(
                                    &plugin_id,
                                    &command_id,
                                    window,
                                    cx,
                                )
                            },
                        )
                        .h(px(32.))
                        .px_3(),
                    )
                    .when_some(command_timeout_hint(command), |d, hint| {
                        d.child(muted(hint))
                    })
                    .when(
                        command
                            .confirm
                            .as_deref()
                            .is_some_and(|text| !text.trim().is_empty()),
                        |d| {
                            d.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(0xf1c27d))
                                    .child("需确认"),
                            )
                        },
                    ),
            )
    }

    pub(super) fn render_field(
        &self,
        plugin: &Plugin,
        command: &Command,
        field: &Field,
        cx: &Context<Self>,
    ) -> Div {
        let key = FieldKey::new(&plugin.id, &command.id, &field.id);
        let control = match field.kind {
            FieldKind::Text | FieldKind::Hex => {
                let input = self
                    .plugins
                    .fields
                    .get(&key)
                    .and_then(|state| state.input.clone());
                if let Some(input) = input {
                    div().flex_1().min_w_0().child(Input::new(&input))
                } else {
                    let value = self
                        .plugins
                        .fields
                        .get(&key)
                        .map(|state| state.value.clone())
                        .unwrap_or_else(|| field.default.clone());
                    muted(if value.is_empty() {
                        if field.placeholder.is_empty() {
                            "（空）".to_string()
                        } else {
                            field.placeholder.clone()
                        }
                    } else {
                        value
                    })
                    .flex_1()
                    .min_w_0()
                    .truncate()
                }
            }
            FieldKind::File | FieldKind::Folder => {
                let value = self
                    .plugins
                    .fields
                    .get(&key)
                    .map(|state| state.value.clone())
                    .unwrap_or_else(|| field.default.clone());
                let is_file = matches!(field.kind, FieldKind::File);
                let plugin_id = plugin.id.clone();
                let command_id = command.id.clone();
                let field_id = field.id.clone();
                let field_label = field.label.clone();
                let display = if value.trim().is_empty() {
                    div()
                        .text_color(rgb(DIM))
                        .text_size(px(12.))
                        .truncate()
                        .child(if field.placeholder.trim().is_empty() {
                            "未选择路径".to_string()
                        } else {
                            field.placeholder.clone()
                        })
                } else {
                    div()
                        .font_family("Consolas")
                        .text_color(rgb(TEXT))
                        .truncate()
                        .child(value.clone())
                };
                row()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(LINE))
                            .child(display),
                    )
                    .child(
                        Self::button(
                            cx,
                            SharedString::from(format!(
                                "pick-{}-{}-{}",
                                plugin.id, command.id, field.id
                            )),
                            if is_file {
                                "选择文件"
                            } else {
                                "选择文件夹"
                            },
                            false,
                            move |_, _, cx| {
                                let picker = cx.prompt_for_paths(PathPromptOptions {
                                    files: is_file,
                                    directories: !is_file,
                                    multiple: false,
                                    prompt: Some(SharedString::from(format!(
                                        "选择{}",
                                        field_label
                                    ))),
                                });
                                let plugin_id = plugin_id.clone();
                                let command_id = command_id.clone();
                                let field_id = field_id.clone();
                                cx.spawn(async move |weak, cx| {
                                    let selection = picker.await;
                                    let _ = weak.update(cx, |s, cx| match selection {
                                        Ok(Ok(Some(mut paths))) => {
                                            if let Some(path) = paths.pop() {
                                                s.set_plugin_field_path(
                                                    &plugin_id,
                                                    &command_id,
                                                    &field_id,
                                                    &path.display().to_string(),
                                                );
                                                cx.notify();
                                            }
                                        }
                                        Ok(Ok(None)) => {}
                                        Ok(Err(error)) => {
                                            s.plugins.error = Some(error.to_string());
                                            cx.notify();
                                        }
                                        Err(_) => {
                                            s.plugins.error = Some("无法打开路径选择器".into());
                                            cx.notify();
                                        }
                                    });
                                })
                                .detach();
                            },
                        )
                        .h(px(30.)),
                    )
            }
        };
        row()
            .gap_2()
            .items_center()
            .child(muted(field.label.clone()).w(px(132.)).flex_shrink_0())
            .child(control)
    }

    fn group_card(
        &self,
        plugin: &Plugin,
        index: usize,
        group: &CommandGroup,
        cx: &Context<Self>,
    ) -> Div {
        let mut card = col()
            .gap_2()
            .p_4()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(group.title.clone()),
                    )
                    .when(group.fallback, |d| d.child(muted("未分组命令"))),
            )
            .when(!group.hint.trim().is_empty(), |d| {
                d.child(muted(group.hint.clone()))
            });
        let simple: Vec<&Command> = group
            .commands
            .iter()
            .filter(|command| command.fields.is_empty())
            .collect();
        if !simple.is_empty() {
            card = card.child(
                row().flex_wrap().gap_2().children(
                    simple
                        .into_iter()
                        .map(|command| self.compact_command(plugin, command, cx)),
                ),
            );
        }
        let forms: Vec<&Command> = group
            .commands
            .iter()
            .filter(|command| !command.fields.is_empty())
            .collect();
        if !forms.is_empty() {
            card = card.child(
                col().gap_2().children(
                    forms
                        .into_iter()
                        .map(|command| self.form_command(plugin, command, cx)),
                ),
            );
        }
        if group.commands.is_empty() && group.planned.is_empty() && group.hint.trim().is_empty() {
            card = card.child(muted("该分组暂无可用命令。"));
        }
        if !group.planned.is_empty() {
            let mut planned = row().flex_wrap().gap_2();
            for (planned_index, item) in group.planned.iter().enumerate() {
                planned = planned.child(Self::segment(
                    cx,
                    SharedString::from(format!("planned-{}-{index}-{planned_index}", plugin.id)),
                    format!("{item}  ·  规划中"),
                    false,
                    false,
                    |_, _, _| {},
                ));
            }
            card = card.child(muted("规划中")).child(planned);
        }
        card
    }

    pub(super) fn confirm_panel(&self, pending: &PendingConfirm, cx: &Context<Self>) -> Div {
        let mut card = col()
            .gap_2()
            .p_4()
            .rounded_lg()
            .bg(rgb(0x26231d))
            .border_1()
            .border_color(rgb(0x805b32))
            .child(
                row()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(0xf1c27d))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("二次确认"),
                    )
                    .when_some(pending.timeout_secs, |d, seconds| {
                        d.child(muted(format!("最长 {seconds} 秒")))
                    }),
            )
            .child(
                row()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(TEXT))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{}（{}）", pending.title, pending.command)),
                    )
                    .child(muted(if pending.serial {
                        "串口命令"
                    } else {
                        "离线命令"
                    })),
            )
            .child(
                div()
                    .text_color(rgb(0xf1c27d))
                    .child(pending.confirm.clone()),
            );
        if !pending.input.is_empty() {
            card = card.child(
                div()
                    .text_color(rgb(DIM))
                    .text_size(px(12.))
                    .font_family("Consolas")
                    .whitespace_normal()
                    .child(format!("参数  {}", pending.input)),
            );
        }
        card.child(
            row()
                .gap_2()
                .child(Self::button(
                    cx,
                    "cancel-confirm",
                    "取消",
                    false,
                    |s, _, _| s.cancel_plugin_command(),
                ))
                .child(
                    Self::segment(cx, "confirm-run", "确认执行", true, true, |s, _, cx| {
                        s.confirm_plugin_command(cx)
                    })
                    .h(px(30.))
                    .px_3(),
                ),
        )
    }

    fn plugin_unavailable(&self, cx: &Context<Self>) -> Div {
        col()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_center()
            .gap_3()
            .child("该插件未启用或已移除")
            .child(muted("插件已禁用或移除后不再提供专属工具页。"))
            .child(Self::button(
                cx,
                "plugin-unavailable-manage",
                "前往插件管理",
                true,
                |s, _, cx| s.navigate(Page::Plugins, cx),
            ))
    }
}
