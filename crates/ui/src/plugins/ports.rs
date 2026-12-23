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
    pub config: Option<Config>,
}

impl Default for PluginPortState {
    fn default() -> Self {
        Self {
            choice: PortChoice::Follow,
            lease: None,
            config: None,
        }
    }
}

fn same_serial_config(left: &Config, right: &Config) -> bool {
    same_port(&left.port, &right.port)
        && left.baud == right.baud
        && left.bits == right.bits
        && left.parity == right.parity
        && left.stop == right.stop
        && left.flow == right.flow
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
        if self
            .plugins
            .entries
            .iter()
            .any(|plugin| plugin.id == id && plugin.tab.is_none())
        {
            return PortChoice::Follow;
        }
        self.plugins
            .ports
            .get(id)
            .map_or(PortChoice::Follow, |state| state.choice.clone())
    }

    pub(crate) fn plugin_port_info(&self, plugin: &Plugin) -> PluginPortInfo {
        // Plugins without an own page cannot choose a port in-app.
        let state = if plugin.tab.is_some() {
            self.plugins.ports.get(&plugin.id)
        } else {
            None
        };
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
                                        other
                                            .tab
                                            .clone()
                                            .unwrap_or_else(|| other.name.clone())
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
                let config = state
                    .and_then(|state| state.config.clone())
                    .filter(|config| same_port(&config.port, port))
                    .or_else(|| self.profiles.get(port).cloned())
                    .unwrap_or_else(|| Config {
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
        let following = port.is_none();
        let choice = port.map_or(PortChoice::Follow, PortChoice::Port);
        let config = match &choice {
            PortChoice::Port(port) => self
                .hub
                .config(port)
                .cloned()
                .or_else(|| self.profiles.get(port).cloned())
                .or_else(|| {
                    self.plugins.ports.get(id).and_then(|state| {
                        state
                            .config
                            .clone()
                            .filter(|config| same_port(&config.port, port))
                    })
                })
                .or_else(|| {
                    Some(Config {
                        port: port.clone(),
                        ..Config::default()
                    })
                }),
            PortChoice::Follow => None,
        };
        self.plugins.ports.insert(
            id.to_owned(),
            PluginPortState {
                choice,
                lease: None,
                config,
            },
        );
        if following {
            // Explicitly following the serial page: do not retain any earlier plugin-only
            // config so the next independent selection starts from the live host profile.
            if let Some(state) = self.plugins.ports.get_mut(id) {
                state.config = None;
            }
        }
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
        let config = crop.config.clone();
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

    /// Select and configure an independent plugin-owned port, optionally opening it.
    pub(crate) fn configure_plugin_port(
        &mut self,
        id: &str,
        config: Config,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if self.plugins.busy || self.plugins.running_for(id) {
            return Err("插件忙或正在运行，请稍后再试".into());
        }
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == id)
            .cloned()
        else {
            return Err("插件未启用".into());
        };
        if !Self::plugin_requires_serial(&plugin) {
            return Err("插件未获串口权限".into());
        }
        let port = config.port.trim();
        if port.is_empty() || port.len() > 512 || port.chars().any(char::is_control) {
            return Err("端口名称无效".into());
        }
        if !(50..=4_000_000).contains(&config.baud) {
            return Err("波特率需在 50-4000000 之间".into());
        }
        if !self
            .plugin_port_options(id)
            .iter()
            .any(|option| same_port(option, port))
        {
            return Err("未找到可选串口".into());
        }

        let existing = self.plugins.ports.get(id).cloned().unwrap_or_default();
        if let Some(lease) = existing.lease.clone() {
            if same_port(&lease, &config.port) {
                let active = self
                    .hub
                    .config(&lease)
                    .cloned()
                    .or_else(|| existing.config.clone());
                if !active
                    .as_ref()
                    .is_some_and(|active| same_serial_config(active, &config))
                {
                    return Err("串口已打开，请先关闭串口再修改配置".into());
                }
                if open {
                    self.plugins.error = None;
                    return Ok(format!("{} 已打开", config.port));
                }
                if let Some(state) = self.plugins.ports.get_mut(id) {
                    state.config = Some(config);
                }
                self.plugins.error = None;
                cx.notify();
                return Ok("配置未变化".into());
            }
            self.hub
                .release(&lease, &PortConsumer::Plugin(id.to_owned()));
        }

        let normalized = Config {
            port: port.to_owned(),
            ..config
        };
        self.plugins.ports.insert(
            id.to_owned(),
            PluginPortState {
                choice: PortChoice::Port(normalized.port.clone()),
                lease: None,
                config: Some(normalized.clone()),
            },
        );
        if self
            .plugins
            .pending_confirm
            .as_ref()
            .is_some_and(|pending| pending.plugin == id)
        {
            self.plugins.pending_confirm = None;
        }
        self.plugins.clear_plugin_output(id);
        self.plugins.error = None;

        if open {
            match self
                .hub
                .acquire(normalized.clone(), PortConsumer::Plugin(id.to_owned()))
            {
                Ok(_) => {
                    if let Some(state) = self.plugins.ports.get_mut(id) {
                        state.lease = Some(normalized.port.clone());
                    }
                    self.bind_plugins();
                    cx.notify();
                    return Ok(format!(
                        "已打开 {} @ {} bps",
                        normalized.port, normalized.baud
                    ));
                }
                Err(error) => {
                    self.bind_plugins();
                    self.plugins.error = Some(error.clone());
                    cx.notify();
                    return Err(error);
                }
            }
        }
        self.bind_plugins();
        cx.notify();
        Ok(format!("已保存 {} 的串口配置", normalized.port))
    }

    /// Close or detach the plugin's independent pinned port.
    pub(crate) fn close_plugin_port(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if self.plugins.busy || self.plugins.running_for(id) {
            return Err("插件忙或正在运行，请稍后再试".into());
        }
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == id)
            .cloned()
        else {
            return Err("插件未启用".into());
        };
        if !Self::plugin_requires_serial(&plugin) {
            return Err("插件未获串口权限".into());
        }
        let state = self.plugins.ports.get(id).cloned().unwrap_or_default();
        let PortChoice::Port(port) = state.choice else {
            return Err("当前跟随 RustCOM 串口页，请在主串口页关闭".into());
        };
        let Some(lease) = state.lease else {
            return Ok(format!("{port} 已关闭"));
        };
        let closed = self
            .hub
            .release(&lease, &PortConsumer::Plugin(id.to_owned()));
        if let Some(state) = self.plugins.ports.get_mut(id) {
            state.lease = None;
        }
        if self
            .plugins
            .pending_confirm
            .as_ref()
            .is_some_and(|pending| pending.plugin == id)
        {
            self.plugins.pending_confirm = None;
        }
        self.plugins.clear_plugin_output(id);
        self.plugins.error = None;
        self.bind_plugins();
        cx.notify();
        if closed {
            Ok(format!("已关闭 {lease}"))
        } else {
            Ok(format!("已离开 {lease}（其他会话保持连接）"))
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
        let follow_only: BTreeSet<String> = self
            .plugins
            .entries
            .iter()
            .filter(|plugin| plugin.tab.is_none())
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
            .filter(|(id, _)| !enabled.contains(*id) || follow_only.contains(*id))
            .filter_map(|(id, state)| state.lease.clone().map(|port| (id.clone(), port)))
            .collect();
        for (id, port) in release {
            self.hub.release(&port, &PortConsumer::Plugin(id.clone()));
            if let Some(state) = self.plugins.ports.get_mut(&id) {
                state.lease = None;
            }
        }
        for id in follow_only {
            if let Some(state) = self.plugins.ports.get_mut(&id) {
                state.choice = PortChoice::Follow;
                state.config = None;
            }
        }
        let mut attach = Vec::new();
        for id in &enabled {
            let state = self.plugins.ports.entry(id.clone()).or_default();
            if let PortChoice::Port(port) = state.choice.clone()
                && state.lease.is_none()
            {
                let desired = state
                    .config
                    .clone()
                    .filter(|config| same_port(&config.port, &port))
                    .or_else(|| self.profiles.get(&port).cloned())
                    .unwrap_or_else(|| Config {
                        port: port.clone(),
                        ..Config::default()
                    });
                if state.config.is_none() {
                    state.config = Some(desired.clone());
                }
                if let Some(config) = self.hub.config(&port).cloned()
                    && same_serial_config(&config, &desired)
                {
                    attach.push((id.clone(), port.clone(), desired));
                }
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
