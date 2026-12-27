use super::*;

impl Desktop {
    /// Access for plugins choosing "跟随串口页" (and legacy extension tests).
    pub(super) fn plugin_access(&self) -> Option<uart::Access> {
        if self.closing || self.status != Status::Connected {
            return None;
        }
        self.terminal_session().map(Session::access)
    }

    /// Access resolved from this plugin's own port choice, independent of other plugins.
    pub(super) fn plugin_access_for(&self, id: &str) -> Option<uart::Access> {
        let plugin = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == id)?;
        if !Self::plugin_requires_serial(plugin) {
            return None;
        }
        let state = if plugin.tab.is_some() {
            self.plugins.ports.get(id)
        } else {
            None
        };
        match state.map(|state| (&state.choice, &state.lease)) {
            Some((ports::PortChoice::Port(port), Some(lease))) if ports::same_port(lease, port) => {
                self.hub
                    .session(port)
                    .map(Session::access)
                    .filter(|access| access.connected())
            }
            Some((ports::PortChoice::Port(_), _)) => None,
            _ => self.plugin_access(),
        }
    }

    fn reset_plugin_state_on_bind(&mut self, id: &str) {
        self.plugins.fields.retain(|key, _| key.plugin != id);
        if self
            .plugins
            .pending_confirm
            .as_ref()
            .is_some_and(|pending| pending.plugin == id)
        {
            self.plugins.pending_confirm = None;
        }
        self.plugins.clear_plugin_output(id);
    }

    /// Reconcile Hub leases and bind each plugin's Host/Tools generation to its
    /// resolved port. Returns true when any binding or visible tool data changed.
    pub(crate) fn bind_plugins(&mut self) -> bool {
        self.sync_plugin_leases();
        let entries = self.plugins.entries.clone();
        let mut changed = false;
        for plugin in entries {
            let access = if plugin.enabled && Self::plugin_requires_serial(&plugin) {
                self.plugin_access_for(&plugin.id)
            } else {
                None
            };
            let generation = access.as_ref().map(uart::Access::generation);
            let host_changed = self
                .plugins
                .host
                .as_mut()
                .is_some_and(|host| host.bind_plugin(&plugin.id, access));
            let tools_changed = self.plugins.tools.bind_plugin(&plugin.id, generation);
            if host_changed {
                self.reset_plugin_state_on_bind(&plugin.id);
                if plugin.serial_extensions.is_some() {
                    self.reset_extensions_for(&plugin.id);
                }
                changed = true;
            }
            if tools_changed {
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn update_plugins(&mut self, cx: &mut Context<Self>) {
        let mut changed = self.bind_plugins();
        let done = self.plugins.poll();
        let outcomes = std::mem::take(&mut self.plugins.pending_extension_outcomes);
        changed |= self.apply_extension_outcomes(outcomes);

        let mut actions: Vec<(String, u64, rustcom_plugin_host::UiHostAction)> = Vec::new();
        let mut new_windows: Vec<String> = Vec::new();
        let mut host = self.plugins.host.take();
        if let Some(host) = host.as_mut() {
            let embedded: std::collections::BTreeSet<String> = self
                .plugins
                .entries
                .iter()
                .filter(|plugin| {
                    plugin.enabled
                        && plugin.ui_presentation
                            == rustcom_plugin_host::UiPresentation::EmbeddedWindow
                })
                .map(|plugin| plugin.id.clone())
                .collect();
            for update in host.drain() {
                let enabled = self
                    .plugins
                    .entries
                    .iter()
                    .any(|plugin| plugin.enabled && plugin.id == update.plugin);
                if !enabled {
                    continue;
                }
                changed |= self.receive_observer_panel(&update);
                let panel_for_ui =
                    embedded.contains(&update.plugin).then(|| update.panel.clone());
                self.plugins
                    .tools
                    .push(update.plugin.clone(), update.generation, update.panel);
                if let Some(panel) = panel_for_ui
                    && host.ui_running(&update.plugin)
                {
                    let _ = host.ui_panel(&update.plugin, &panel);
                }
            }
            for event in host.drain_ui() {
                changed = true;
                match event {
                    rustcom_plugin_host::RuntimeUiEvent::Schema {
                        plugin,
                        registration,
                        schema,
                    } => {
                        if self
                            .plugins
                            .entries
                            .iter()
                            .any(|p| p.enabled && p.id == plugin)
                        {
                            self.plugins.ui_runtime.insert((plugin, registration), schema);
                            self.plugins.ui_runtime_error = None;
                        }
                    }
                    rustcom_plugin_host::RuntimeUiEvent::Window { plugin, handle } => {
                        if self
                            .plugins
                            .entries
                            .iter()
                            .any(|p| p.enabled && p.id == plugin)
                        {
                            self.plugins
                                .embedded_handles
                                .insert(plugin.clone(), handle as isize);
                            self.plugins.embedded_windows.remove(&plugin);
                            self.plugins.embedded_rects.remove(&plugin);
                            self.plugins.embedded_visible.remove(&plugin);
                            self.plugins.embedded_states.remove(&plugin);
                            self.plugins.ui_runtime_error = None;
                            if !new_windows.contains(&plugin) {
                                new_windows.push(plugin);
                            }
                        }
                    }
                    rustcom_plugin_host::RuntimeUiEvent::Command {
                        plugin,
                        request,
                        command,
                        input,
                    } => {
                        let enabled = self
                            .plugins
                            .entries
                            .iter()
                            .any(|p| p.enabled && p.id == plugin);
                        if enabled {
                            if let Err(error) =
                                host.invoke_ui(&plugin, &command, &input, request)
                            {
                                let _ = host.ui_command_result(&plugin, request, false, error);
                            }
                        } else {
                            let _ = host.ui_command_result(
                                &plugin,
                                request,
                                false,
                                "插件未启用".into(),
                            );
                        }
                    }
                    rustcom_plugin_host::RuntimeUiEvent::HostAction {
                        plugin,
                        request,
                        action,
                    } => {
                        let enabled = self
                            .plugins
                            .entries
                            .iter()
                            .any(|p| p.enabled && p.id == plugin);
                        if enabled {
                            actions.push((plugin, request, action));
                        } else {
                            let _ = host.ui_host_result(
                                &plugin,
                                request,
                                false,
                                "插件未启用".into(),
                            );
                        }
                    }
                    rustcom_plugin_host::RuntimeUiEvent::SearchResult {
                        plugin,
                        request,
                        total,
                        hits,
                        error,
                    } => {
                        self.find
                            .apply_plugin_result(plugin, request, total, hits, error);
                    }
                    rustcom_plugin_host::RuntimeUiEvent::Error { plugin, message } => {
                        let embedded = self.plugins.entries.iter().any(|p| {
                            p.id == plugin
                                && p.ui_presentation
                                    == rustcom_plugin_host::UiPresentation::EmbeddedWindow
                        });
                        if embedded {
                            if let Some(window) = self.plugins.embedded_windows.remove(&plugin) {
                                window.set_visible(false);
                            }
                            self.plugins.embedded_handles.remove(&plugin);
                            self.plugins.embedded_rects.remove(&plugin);
                            self.plugins.embedded_visible.remove(&plugin);
                            self.plugins.embedded_states.remove(&plugin);
                            host.stop_ui(&plugin);
                        }
                        if self
                            .plugins
                            .entries
                            .iter()
                            .any(|p| p.enabled && p.id == plugin)
                        {
                            self.plugins.ui_runtime_error = Some(message);
                        }
                    }
                }
            }
        }
        self.plugins.host = host;

        // Replaying retained panels into a freshly registered or restarted window.
        for id in &new_windows {
            let sections = self.plugins.tools.sections(id).to_vec();
            if sections.is_empty() {
                continue;
            }
            if let Some(host) = self.plugins.host.as_ref() {
                for panel in &sections {
                    let _ = host.ui_panel(id, panel);
                }
            }
        }

        // Host actions need exclusive access to `Desktop`, so run them once the
        // host is back inside the page.
        let mut forced_states = new_windows.clone();
        for (plugin, request, action) in actions {
            let (ok, message) = self.apply_embedded_host_action(&plugin, action, cx);
            let message: String = message.chars().take(512).collect();
            if let Some(host) = self.plugins.host.as_ref() {
                let _ = host.ui_host_result(&plugin, request, ok, message);
            }
            if !forced_states.contains(&plugin) {
                forced_states.push(plugin);
            }
        }
        self.refresh_embedded_states(&forced_states);

        changed |= self.drive_extensions();

        changed |= self.plugins.tools.refresh(std::time::Instant::now());
        if done || changed {
            self.remeasure_annotations();
        }
        let redirected = self.sync_plugin_selection();
        if done || changed || redirected {
            cx.notify();
        }
    }

    pub(super) fn remeasure_annotations(&self) {
        // Recompute only expanded rows. A block can contain several open lines.
        for &(seq, _) in &self.hex_rows.0 {
            if let Some(index) = self.find_block_index(seq) {
                self.hex_scroll.remeasure_items(index..index + 1);
            }
        }
        let mut previous = None;
        for &(seq, line) in &self.text_rows.0 {
            if let Ok(i) = self.find.rows.binary_search(&(seq, line)) {
                self.find.scroll.remeasure_items(i..i + 1);
            }
            if previous != Some(seq)
                && let Ok(index) = self.blocks.blocks().binary_search_by_key(&seq, |b| b.seq)
            {
                self.block_scroll.remeasure_items(index..index + 1);
            }
            previous = Some(seq);
        }
    }

    pub(crate) fn annotation(&self, seq: u64, offset: usize, len: usize) -> Option<Div> {
        let generation = self.plugin_access()?.generation();
        let first = self.events.binary_search_by_key(&seq, |e| e.seq).ok()?;
        self.plugins.tools.inline_for(
            generation,
            offset,
            len,
            self.events.range(first..).map(|e| (e.seq, e.bytes.len())),
            // A fragmented RX frame may span unrelated manual TX events.
            |start| {
                self.events
                    .binary_search_by_key(&start, |e| e.seq)
                    .is_ok_and(|i| self.events[i].dir == self.events[first].dir)
            },
        )
    }

    pub(super) fn toggle_observer(&mut self, id: &str) {
        self.bind_plugins();
        let page = &mut self.plugins;
        let Some(host) = &mut page.host else { return };
        page.error = None;
        if host.observing(id) {
            host.unobserve(id);
        } else {
            page.error = host.observe(id).err();
        }
    }
}
