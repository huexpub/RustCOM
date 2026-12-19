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
        let state = self.plugins.ports.get(id);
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
        let page = &mut self.plugins;
        let done = page.poll();
        if let Some(host) = &mut page.host {
            for update in host.drain() {
                if page
                    .entries
                    .iter()
                    .any(|p| p.enabled && p.id == update.plugin)
                {
                    page.tools
                        .push(update.plugin, update.generation, update.panel);
                }
            }
        }
        changed |= page.tools.refresh(std::time::Instant::now());
        if changed {
            self.remeasure_annotations();
        }
        let redirected = self.sync_plugin_selection();
        if done || changed || redirected {
            cx.notify();
        }
    }

    pub(super) fn remeasure_annotations(&self) {
        // Recompute only expanded rows. A text block can contain several open lines.
        for &(seq, _) in &self.hex_rows.0 {
            if let Ok(index) = self.events.binary_search_by_key(&seq, |e| e.seq) {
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
