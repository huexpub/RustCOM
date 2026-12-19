//! Per-plugin serial port choice and shared port leases.
//! A plugin can follow the terminal port or pin another port; same-port choices
//! acquire a consumer lease on the SessionHub and therefore share its scheduler.
use super::*;
use rustcom_core::PortConsumer;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PortChoice {
    Follow,
    Port(String),
}

#[derive(Clone, Debug)]
pub(super) struct PluginPortState {
    pub choice: PortChoice,
    pub lease: Option<String>,
}

impl Default for PluginPortState {
    fn default() -> Self {
        Self {
            choice: PortChoice::Follow,
            lease: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PluginPortInfo {
    pub follow: bool,
    pub selected_port: Option<String>,
    pub port: String,
    pub config: Config,
    pub status: Status,
    pub connected: bool,
    pub leased: bool,
    pub shared_note: Option<String>,
}

fn add_port(names: &mut Vec<String>, name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    if !names
        .iter()
        .any(|existing| super::ports::same_port(existing, name))
    {
        names.push(name.to_owned());
    }
}

pub(super) use rustcom_core::same_port;

impl Desktop {
    pub(super) fn plugin_requires_serial(plugin: &Plugin) -> bool {
        plugin.commands.iter().any(|command| command.serial)
            || plugin.capabilities.iter().any(|capability| {
                matches!(
                    capability.as_str(),
                    "serial.observe"
                        | "serial.exchange"
                        | "serial.control"
                        | "serial.flash"
                        | "serial.stream"
                )
            })
    }

    pub(super) fn plugin_port_choice(&self, id: &str) -> PortChoice {
        self.plugins
            .ports
            .get(id)
            .map_or(PortChoice::Follow, |state| state.choice.clone())
    }

    pub(crate) fn plugin_port_info(&self, plugin: &Plugin) -> PluginPortInfo {
        let state = self.plugins.ports.get(&plugin.id);
        match state.map(|state| (&state.choice, &state.lease)) {
            Some((PortChoice::Port(port), Some(lease))) if same_port(lease, port) => {
                if let Some(snapshot) = self.hub.snapshot(port) {
                    let connected = snapshot.status == Status::Connected;
                    let mut others = Vec::new();
                    if snapshot.terminal {
                        others.push("串口页".to_string());
                    }
                    for id in &snapshot.plugins {
                        if id != &plugin.id {
                            others.push(
                                self.plugins
                                    .entries
                                    .iter()
                                    .find(|other| &other.id == id)
                                    .map(|other| {
                                        if other.tab.trim().is_empty() {
                                            other.name.clone()
                                        } else {
                                            other.tab.clone()
                                        }
                                    })
                                    .unwrap_or_else(|| id.clone()),
                            );
                        }
                    }
                    let shared_note = (!others.is_empty())
                        .then(|| format!("与 {} 共享该端口的同一会话与调度", others.join("、")));
                    return PluginPortInfo {
                        follow: false,
                        selected_port: Some(port.clone()),
                        port: snapshot.config.port.clone(),
                        config: snapshot.config,
                        status: snapshot.status,
                        connected,
                        leased: true,
                        shared_note,
                    };
                }
            }
            Some((PortChoice::Port(port), _)) => {
                let config = self.profiles.get(port).cloned().unwrap_or_else(|| Config {
                    port: port.clone(),
                    ..Config::default()
                });
                return PluginPortInfo {
                    follow: false,
                    selected_port: Some(port.clone()),
                    port: config.port.clone(),
                    config,
                    status: Status::Closed,
                    connected: false,
                    leased: false,
                    shared_note: None,
                };
            }
            _ => {}
        }
        PluginPortInfo {
            follow: true,
            selected_port: None,
            port: self.config.port.clone(),
            config: self.config.clone(),
            status: self.status.clone(),
            connected: self.status == Status::Connected && !self.closing,
            leased: false,
            shared_note: None,
        }
    }

    pub(super) fn plugin_port_options(&self, id: &str) -> Vec<String> {
        let mut names = Vec::new();
        if let Ok(list) = self.filtered_ports() {
            for port in list {
                add_port(&mut names, &port.name);
            }
        }
        for snapshot in self.hub.snapshots() {
            add_port(&mut names, &snapshot.config.port);
        }
        add_port(&mut names, &self.config.port);
        if let PortChoice::Port(port) = self.plugin_port_choice(id) {
            add_port(&mut names, &port);
        }
        add_port(&mut names, uart::DEMO);
        names
    }

    pub(super) fn plugin_session_busy(&self, plugin: &Plugin) -> bool {
        let info = self.plugin_port_info(plugin);
        if info.follow {
            self.owner.is_some() || self.pending != 0
        } else if info.leased {
            self.hub
                .session(&info.port)
                .is_some_and(|session| session.owner().is_some() || session.pending() != 0)
        } else {
            false
        }
    }

    pub(crate) fn select_plugin_port(
        &mut self,
        id: &str,
        port: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.busy || self.plugins.running_for(id) {
            return;
        }
        let unchanged = match (&self.plugin_port_choice(id), port.as_deref()) {
            (PortChoice::Follow, None) => true,
            (PortChoice::Port(current), Some(next)) => same_port(current, next),
            _ => false,
        };
        if unchanged {
            return;
        }
        if let Some(old) = self
            .plugins
            .ports
            .get(id)
            .and_then(|state| state.lease.clone())
        {
            self.hub.release(&old, &PortConsumer::Plugin(id.to_owned()));
        }
        let choice = port.map_or(PortChoice::Follow, PortChoice::Port);
        self.plugins.ports.insert(
            id.to_owned(),
            PluginPortState {
                choice,
                lease: None,
            },
        );
        self.plugins.error = None;
        if self
            .plugins
            .pending_confirm
            .as_ref()
            .is_some_and(|pending| pending.plugin == id)
        {
            self.plugins.pending_confirm = None;
        }
        self.plugins.clear_plugin_output(id);
        self.bind_plugins();
        cx.notify();
    }

    pub(crate) fn open_plugin_port(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.plugins.busy || self.plugins.running_for(id) {
            return;
        }
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == id)
            .cloned()
        else {
            return;
        };
        let crop = self.plugin_port_info(&plugin);
        if crop.follow || crop.leased {
            return;
        }
        let Some(port) = crop.selected_port.clone() else {
            return;
        };
        let config = self
            .hub
            .config(&port)
            .cloned()
            .unwrap_or_else(|| crop.config.clone());
        match self
            .hub
            .acquire(config, PortConsumer::Plugin(id.to_owned()))
        {
            Ok(_) => {
                if let Some(state) = self.plugins.ports.get_mut(id)
                    && matches!(&state.choice, PortChoice::Port(chosen) if same_port(chosen, &port))
                {
                    state.lease = Some(port.clone());
                }
                if let Some(session) = self.hub.session(&port)
                    && matches!(session.read(0).status, Status::Failed(_))
                    && let Err(error) = self.hub.reconnect(&port)
                {
                    self.plugins.error = Some(error.clone());
                    self.notify_event("插件", error, None);
                } else {
                    self.plugins.error = None;
                }
                self.bind_plugins();
                cx.notify();
            }
            Err(error) => {
                self.plugins.error = Some(error.clone());
                self.notify_event("插件", error, None);
                cx.notify();
            }
        }
    }

    pub(crate) fn reconnect_plugin_port(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.plugins.busy || self.plugins.running_for(id) {
            return;
        }
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == id)
            .cloned()
        else {
            return;
        };
        let info = self.plugin_port_info(&plugin);
        if !info.leased {
            return;
        }
        match self.hub.reconnect(&info.port) {
            Ok(_) => {
                self.plugins.error = None;
                self.bind_plugins();
                cx.notify();
            }
            Err(error) => {
                self.plugins.error = Some(error.clone());
                self.notify_event("插件", error, None);
                cx.notify();
            }
        }
    }

    /// Reconcile per-plugin Hub leases with enabled plugins and real open ports.
    /// Called before binding Host accesses. It never opens a new port by itself:
    /// a pinned plugin opens a port only after an explicit click, but automatically
    /// attaches when the terminal or another plugin already opened that same port.
    pub(super) fn sync_plugin_leases(&mut self) {
        let enabled: BTreeSet<String> = self
            .plugins
            .entries
            .iter()
            .filter(|plugin| plugin.enabled && Self::plugin_requires_serial(plugin))
            .map(|plugin| plugin.id.clone())
            .collect();
        let known: BTreeSet<String> = self
            .plugins
            .entries
            .iter()
            .map(|plugin| plugin.id.clone())
            .collect();
        let stale: Vec<String> = self
            .plugins
            .ports
            .keys()
            .filter(|id| !known.contains(*id))
            .cloned()
            .collect();
        for id in stale {
            if let Some(state) = self.plugins.ports.remove(&id)
                && let Some(port) = state.lease
            {
                self.hub.release(&port, &PortConsumer::Plugin(id));
            }
        }
        let release: Vec<(String, String)> = self
            .plugins
            .ports
            .iter()
            .filter(|(id, _)| !enabled.contains(*id))
            .filter_map(|(id, state)| state.lease.clone().map(|port| (id.clone(), port)))
            .collect();
        for (id, port) in release {
            self.hub.release(&port, &PortConsumer::Plugin(id.clone()));
            if let Some(state) = self.plugins.ports.get_mut(&id) {
                state.lease = None;
            }
        }
        let mut attach = Vec::new();
        for id in &enabled {
            let state = self.plugins.ports.entry(id.clone()).or_default();
            if let PortChoice::Port(port) = &state.choice
                && state.lease.is_none()
                && let Some(config) = self.hub.config(port).cloned()
            {
                attach.push((id.clone(), port.clone(), config));
            }
        }
        for (id, port, config) in attach {
            match self.hub.acquire(config, PortConsumer::Plugin(id.clone())) {
                Ok(_) => {
                    if let Some(state) = self.plugins.ports.get_mut(&id) {
                        state.lease = Some(port);
                    }
                }
                Err(error) => {
                    self.plugins.error = Some(error.clone());
                }
            }
        }
    }
}
