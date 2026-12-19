//! Serial-page controls come only from the negotiated extension descriptors.
//! Labels and previews come from the plugin manifest; no product-specific IDs.
use super::*;
use rustcom_plugin_host::{SerialAction, SerialEffect, SerialExtensions, SerialUpdate};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Request {
    plugin: String,
    panel: Option<String>,
    action: String,
    generation: u64,
    epoch: u64,
}

impl Request {
    fn effect(&self) -> SerialEffect {
        if self.panel.is_some() {
            SerialEffect::Query
        } else {
            SerialEffect::Control
        }
    }

    fn accepts(&self, call_id: u64, update: &SerialUpdate) -> bool {
        self.plugin == update.plugin
            && self.generation == update.generation
            && self.panel.as_deref() == Some(&update.panel)
            && call_id == update.call_id
    }
}

#[derive(Default)]
pub(super) struct Extensions {
    pub(super) pending: Option<Request>,
    running: Option<(Request, u64)>,
    values: BTreeMap<FieldKey, String>,
    message: Option<String>,
}

fn title<'a>(plugin: &'a Plugin, action: &'a SerialAction) -> &'a str {
    plugin
        .commands
        .iter()
        .find(|command| command.id == action.command)
        .map_or(action.id.as_str(), |command| command.title.as_str())
}

impl PluginPage {
    fn extensions(&self) -> impl Iterator<Item = (&Plugin, &SerialExtensions)> {
        self.entries
            .iter()
            .filter(|p| p.enabled)
            .filter_map(|p| Some((p, p.serial_extensions.as_ref()?)))
    }

    // Keep extension output out of the plugin's own tab, even if the worker was
    // already finishing when the user cancelled it. Other plugins on other ports
    // keep running.
    pub(super) fn cancel_running(&mut self) {
        if let Some(plugin) = self
            .extensions
            .running
            .as_ref()
            .map(|(request, _)| request.plugin.clone())
            && let Some(host) = &mut self.host
        {
            host.cancel_plugin(&plugin);
        }
        if let Some((request, _)) = self.extensions.running.take() {
            self.discard_extension_result = Some(request.plugin);
            self.extensions.message = Some("已取消串口操作".into());
        }
    }

    pub(super) fn finish_extension(&mut self, result: &(String, Result<String, String>)) -> bool {
        let Some(host) = &mut self.host else {
            return false;
        };
        if self.discard_extension_result.as_deref() == Some(result.0.as_str()) {
            self.discard_extension_result = None;
            let _ = host.drain_serial();
            return true;
        }
        let Some((request, _)) = self.extensions.running.as_ref() else {
            return false;
        };
        if request.plugin != result.0 {
            // A different plugin finishing on an independent port must still reach
            // its own page and must not consume the extension caller's tracking.
            return false;
        }
        let (request, call_id) = self.extensions.running.take().unwrap();
        let updates = host.drain_serial();
        if request.epoch != self.load_epoch
            || !host.serial_granted(&request.plugin, request.effect())
        {
            return true;
        }
        let Some((_, ext)) = self.extensions().find(|(p, _)| p.id == request.plugin) else {
            return true;
        };
        let fields = ext
            .panels
            .iter()
            .find(|p| Some(&p.id) == request.panel.as_ref())
            .map(|p| p.fields.clone());
        self.extensions.message = Some(match &result.1 {
            Err(error) => format!("{} · {error}", request.plugin),
            Ok(_) => {
                for update in updates.into_iter().filter(|u| request.accepts(call_id, u)) {
                    for [name, value] in update.fields {
                        if fields.as_ref().is_some_and(|f| f.contains(&name)) {
                            self.extensions
                                .values
                                .insert(FieldKey::new(&update.plugin, &update.panel, &name), value);
                        }
                    }
                }
                format!("{} · 操作完成", request.plugin)
            }
        });
        true
    }
}

impl Desktop {
    /// Serial-page extensions belong to the port currently shown on the serial page.
    /// A plugin pinned to a different port exposes its operations in its own tab instead.
    fn extension_visible(&self, plugin: &Plugin) -> bool {
        let terminal = self
            .terminal_port
            .as_deref()
            .unwrap_or(self.config.port.as_str());
        ports::same_port(&self.plugin_port_info(plugin).port, terminal)
    }

    pub(crate) fn has_extensions(&self) -> bool {
        self.plugins
            .extensions()
            .any(|(plugin, _)| self.extension_visible(plugin))
    }

    pub(crate) fn reset_extensions(&mut self) {
        if self.plugins.extensions.running.is_some() {
            self.plugins.cancel_running();
        }
        self.plugins.extensions = Extensions::default();
    }

    /// Clear only this plugin's extension state. Rebinding one plugin must not
    /// cancel or erase a different plugin's action on another port.
    pub(crate) fn reset_extensions_for(&mut self, plugin: &str) {
        if self
            .plugins
            .extensions
            .pending
            .as_ref()
            .is_some_and(|request| request.plugin == plugin)
        {
            self.plugins.extensions.pending = None;
        }
        if self
            .plugins
            .extensions
            .running
            .as_ref()
            .is_some_and(|(request, _)| request.plugin == plugin)
        {
            self.plugins.cancel_running();
        }
        self.plugins
            .extensions
            .values
            .retain(|key, _| key.plugin != plugin);
    }

    fn extension_generation(&self, plugin: &str) -> Option<u64> {
        self.plugin_access_for(plugin)
            .filter(|access| access.connected())
            .map(|access| access.generation())
    }

    fn grant_extension(
        &mut self,
        plugin: &str,
        effect: SerialEffect,
        grant: bool,
        generation: u64,
        epoch: u64,
    ) {
        self.bind_plugins();
        if self.extension_generation(plugin) != Some(generation) || self.plugins.load_epoch != epoch
        {
            return;
        }
        let page = &mut self.plugins;
        if !grant {
            let affected = |r: &Request| r.plugin == plugin && r.effect() == effect;
            if page.extensions.pending.as_ref().is_some_and(affected) {
                page.extensions.pending = None;
            }
            if page
                .extensions
                .running
                .as_ref()
                .is_some_and(|(r, _)| affected(r))
            {
                page.cancel_running();
            }
        }
        if let Some(host) = &mut page.host {
            page.extensions.message = host.set_serial_grant(plugin, effect, grant).err();
        }
    }

    fn extension_ready(&self, request: &Request) -> bool {
        let page = &self.plugins;
        if self.extension_generation(&request.plugin) != Some(request.generation)
            || request.epoch != page.load_epoch
            || page.busy
            || page.running_for(&request.plugin)
            || page.pending_confirm.is_some()
            || !page
                .host
                .as_ref()
                .is_some_and(|h| h.serial_granted(&request.plugin, request.effect()))
        {
            return false;
        }
        page.extensions().any(|(plugin, ext)| {
            if plugin.id != request.plugin || !self.extension_visible(plugin) {
                return false;
            }
            let Some(action) = ext
                .actions
                .iter()
                .find(|a| a.id == request.action && a.effect == request.effect())
            else {
                return false;
            };
            let listed = match &request.panel {
                Some(id) => ext
                    .panels
                    .iter()
                    .any(|p| &p.id == id && p.actions.contains(&action.id)),
                None => ext.toolbar.contains(&action.id),
            };
            listed
                && !self.plugin_session_busy(plugin)
                && plugin
                    .commands
                    .iter()
                    .any(|c| c.id == action.command && self.check_command_ready(plugin, c).is_ok())
        })
    }

    fn request_extension(&mut self, request: Request) {
        self.bind_plugins();
        if self.plugins.extensions.pending.is_none() && self.extension_ready(&request) {
            self.plugins.extensions.message = None;
            self.plugins.extensions.pending = Some(request);
        }
    }

    fn confirm_extension(&mut self, request: &Request) {
        self.bind_plugins();
        if self.plugins.extensions.pending.as_ref() != Some(request) {
            return;
        }
        self.plugins.extensions.pending = None;
        if !self.extension_ready(request) {
            self.plugins.extensions.message =
                Some("设备忙、连接或授权已变化，请重新选择操作".into());
            return;
        }
        let page = &mut self.plugins;
        let Some(host) = &mut page.host else { return };
        match host.invoke_serial(
            &request.plugin,
            request.panel.as_deref(),
            &request.action,
            request.generation,
        ) {
            Ok(call_id) => page.extensions.running = Some((request.clone(), call_id)),
            Err(e) => page.extensions.message = Some(e),
        }
    }

    fn extension_action(
        &self,
        plugin: &Plugin,
        panel: Option<&str>,
        action: &SerialAction,
        cx: &Context<Self>,
    ) -> Div {
        let request = Request {
            plugin: plugin.id.clone(),
            panel: panel.map(str::to_owned),
            action: action.id.clone(),
            generation: self.extension_generation(&plugin.id).unwrap_or_default(),
            epoch: self.plugins.load_epoch,
        };
        let state = &self.plugins.extensions;
        let key = SharedString::from(format!(
            "extension/{}/{}/{}",
            plugin.id,
            panel.unwrap_or_default(),
            action.id
        ));
        let title = title(plugin, action);
        let label = if panel.is_some() {
            title.to_owned()
        } else {
            let hint = if self
                .plugins
                .host
                .as_ref()
                .is_some_and(|h| h.serial_granted(&plugin.id, action.effect))
            {
                ""
            } else {
                "（在右栏「扩展」授权）"
            };
            format!("{} · {}{hint}", plugin.name, title)
        };
        if state.pending.as_ref() == Some(&request) {
            let prompt = if panel.is_some() {
                "确认执行查询并刷新面板"
            } else {
                "将临时接管串口"
            };
            let confirm = plugin
                .commands
                .iter()
                .find(|c| c.id == action.command)
                .and_then(|c| c.confirm.clone())
                .unwrap_or_default();
            let container = if panel.is_some() {
                col().gap_1()
            } else {
                row()
            };
            return container
                .child(muted(format!("{label} · {prompt} {confirm}")).text_color(rgb(0xf1c27d)))
                .child(
                    row()
                        .child(Self::button(
                            cx,
                            "extension-dismiss",
                            "取消",
                            false,
                            |s, _, _| s.plugins.extensions.pending = None,
                        ))
                        .child(Self::segment(
                            cx,
                            "extension-confirm",
                            "确认执行",
                            true,
                            self.extension_ready(&request),
                            move |s, _, _| s.confirm_extension(&request),
                        )),
                );
        }
        if state
            .running
            .as_ref()
            .is_some_and(|(active, _)| *active == request)
        {
            return row().child(muted(label)).child(Self::segment(
                cx,
                "extension-cancel",
                "取消运行",
                false,
                true,
                |s, _, _| s.plugins.cancel_running(),
            ));
        }
        row().child(Self::segment(
            cx,
            key,
            label,
            false,
            state.pending.is_none() && self.extension_ready(&request),
            move |s, _, _| s.request_extension(request.clone()),
        ))
    }

    pub(crate) fn extension_panel(&self, cx: &Context<Self>) -> Div {
        let epoch = self.plugins.load_epoch;
        let mut body = col().gap_3();
        if let Some(message) = &self.plugins.extensions.message {
            body = body.child(muted(message.clone()));
        }
        for (plugin, ext) in self.plugins.extensions() {
            if !self.extension_visible(plugin) {
                continue;
            }
            let generation = self.extension_generation(&plugin.id);
            let mut card = col()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(plugin.name.clone()),
                )
                .child(muted(plugin.id.clone()));
            if !ext.actions.is_empty() {
                card = card.child(muted(if generation.is_some() {
                    "仅授权本次连接，点击并确认后执行"
                } else {
                    "连接串口后可授权操作"
                }));
            }
            for (effect, name) in [
                (SerialEffect::Query, "查询"),
                (SerialEffect::Control, "控制"),
            ] {
                if !ext.actions.iter().any(|a| a.effect == effect) {
                    continue;
                }
                let id = plugin.id.clone();
                let granted = self
                    .plugins
                    .host
                    .as_ref()
                    .is_some_and(|h| h.serial_granted(&id, effect));
                card = card.child(Self::segment(
                    cx,
                    SharedString::from(format!("grant/{id}/{name}")),
                    format!("{}{name}", if granted { "撤销" } else { "允许" }),
                    granted,
                    generation.is_some() && !self.plugins.busy,
                    move |s, _, _| {
                        if let Some(generation) = generation {
                            s.grant_extension(&id, effect, !granted, generation, epoch);
                        }
                    },
                ));
            }
            for panel in &ext.panels {
                let mut view = col()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(BG))
                    .child(panel.title.clone());
                for name in &panel.fields {
                    let value = self
                        .plugins
                        .extensions
                        .values
                        .get(&FieldKey::new(&plugin.id, &panel.id, name))
                        .or_else(|| {
                            panel
                                .initial
                                .iter()
                                .find(|[k, _]| k == name)
                                .map(|[_, v]| v)
                        })
                        .map_or("—", String::as_str);
                    view = view.child(
                        col()
                            .child(muted(name.clone()))
                            .child(div().text_color(rgb(BLUE)).child(value.to_owned())),
                    );
                }
                for id in &panel.actions {
                    if let Some(action) = ext.actions.iter().find(|a| &a.id == id) {
                        view =
                            view.child(self.extension_action(plugin, Some(&panel.id), action, cx));
                    }
                }
                card = card.child(view);
            }
            body = body.child(card);
        }
        body
    }

    pub(crate) fn extension_toolbar(&self, cx: &Context<Self>) -> Div {
        let mut controls = row().flex_none();
        for (plugin, ext) in self.plugins.extensions() {
            if !self.extension_visible(plugin) {
                continue;
            }
            for id in &ext.toolbar {
                if let Some(action) = ext.actions.iter().find(|a| &a.id == id) {
                    controls = controls.child(self.extension_action(plugin, None, action, cx));
                }
            }
        }
        if let Some(message) = &self.plugins.extensions.message {
            controls = controls.child(muted(message.clone()).max_w(px(300.)).truncate());
        }
        div().min_w_0().child(
            div()
                .id("serial-shortcuts")
                .overflow_x_scroll()
                .child(controls),
        )
    }
}

#[cfg(test)]
impl Desktop {
    pub(crate) fn smoke_query_ready(&mut self, cx: &mut Context<Self>) -> bool {
        const DEMO: &str = "test.extension";
        assert!(self.plugin_access().is_some_and(|a| a.is_demo()));
        self.update_plugins(cx);
        if !self
            .plugins
            .extensions()
            .any(|(plugin, _)| plugin.id == DEMO)
        {
            return true;
        }
        if self.plugins.extensions.running.is_some() {
            return false;
        }
        let generation = self.extension_generation(DEMO).expect("connected demo");
        let epoch = self.plugins.load_epoch;
        if self
            .plugins
            .host
            .as_ref()
            .unwrap()
            .serial_granted(DEMO, SerialEffect::Query)
        {
            let state = &self.plugins.extensions;
            assert_eq!(
                state
                    .values
                    .get(&FieldKey::new(DEMO, "device", "status"))
                    .map(String::as_str),
                Some("运行"),
                "{:?}",
                state.message
            );
            self.grant_extension(DEMO, SerialEffect::Query, false, generation, epoch);
            return true;
        }
        self.exercise_extension_smoke(cx);
        self.grant_extension(DEMO, SerialEffect::Query, true, generation, epoch);
        let request = Request {
            plugin: DEMO.into(),
            panel: Some("device".into()),
            action: "refresh".into(),
            generation,
            epoch,
        };
        self.request_extension(request.clone());
        self.confirm_extension(&request);
        assert_eq!(
            self.plugins.running(),
            Some(DEMO),
            "{:?}",
            self.plugins.extensions.message
        );
        false
    }

    pub(crate) fn exercise_extension_smoke(&mut self, cx: &mut Context<Self>) {
        self.bind_plugins();
        let access = self.plugin_access().expect("connected demo");
        assert!(access.is_demo());
        assert!(self.plugins.running().is_none());
        let _ = self.extension_panel(cx);
        let _ = self.extension_toolbar(cx);
        assert!(self.plugins.running().is_none());
        let Some((plugin, ext)) = self
            .plugins
            .extensions()
            .find(|(p, _)| p.id == "test.extension")
            .map(|(p, e)| (p.id.clone(), e.clone()))
        else {
            return;
        };
        let generation = access.generation();
        let epoch = self.plugins.load_epoch;
        for action in &ext.actions {
            let panel = ext
                .panels
                .iter()
                .find(|p| p.actions.contains(&action.id))
                .map(|p| p.id.clone());
            let request = Request {
                plugin: plugin.clone(),
                panel,
                action: action.id.clone(),
                generation,
                epoch,
            };
            assert!(!self.extension_ready(&request));
            self.grant_extension(&plugin, action.effect, true, generation, epoch);
            assert!(self.extension_ready(&request));
            assert!(!self.extension_ready(&Request {
                generation: generation.wrapping_add(1),
                ..request.clone()
            }));
            assert!(!self.extension_ready(&Request {
                epoch: epoch.wrapping_add(1),
                ..request.clone()
            }));
            assert!(!self.extension_ready(&Request {
                action: "erase".into(),
                ..request.clone()
            }));
            self.request_extension(request.clone());
            assert_eq!(self.plugins.extensions.pending.as_ref(), Some(&request));
            let _ = self.extension_panel(cx);
            let _ = self.extension_toolbar(cx);
            assert!(self.plugins.running().is_none());
            self.grant_extension(&plugin, action.effect, false, generation, epoch);
            assert!(self.plugins.extensions.pending.is_none());
            self.confirm_extension(&request);
            assert!(!self.extension_ready(&request));
            assert!(self.plugins.running().is_none());
        }
    }
}

#[core::prelude::v1::test]
fn extension_results_are_scoped_to_call_session_plugin_and_panel() {
    let request = Request {
        plugin: "a".into(),
        panel: Some("device".into()),
        action: "identify".into(),
        generation: 2,
        epoch: 3,
    };
    let result = SerialUpdate {
        plugin: "a".into(),
        panel: "device".into(),
        generation: 2,
        call_id: 4,
        fields: vec![],
    };
    assert!(request.accepts(4, &result));
    assert!(!request.accepts(5, &result));
    assert!(!request.accepts(
        4,
        &SerialUpdate {
            generation: 1,
            ..result.clone()
        }
    ));
    assert!(!request.accepts(
        4,
        &SerialUpdate {
            plugin: "b".into(),
            ..result.clone()
        }
    ));
    assert!(!request.accepts(
        4,
        &SerialUpdate {
            panel: "other".into(),
            ..result
        }
    ));
}
