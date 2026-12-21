//! Serial-page controls come only from the negotiated extension descriptors.
//! Labels and previews come from the plugin manifest; no product-specific IDs.
use super::*;
use rustcom_plugin_host::{
    SerialAction, SerialEffect, SerialExtensions, SerialSurface, SerialUpdate,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Surface {
    Panel(String),
    Toolbar,
    Floating,
}
impl Surface {
    fn key(&self) -> &str {
        match self {
            Self::Panel(id) => id,
            Self::Toolbar => "toolbar",
            Self::Floating => "floating",
        }
    }
    fn panel(&self) -> Option<&str> {
        match self {
            Self::Panel(id) => Some(id),
            Self::Toolbar | Self::Floating => None,
        }
    }
    fn host(&self) -> SerialSurface<'_> {
        match self {
            Self::Panel(id) => SerialSurface::Panel(id),
            Self::Toolbar => SerialSurface::Toolbar,
            Self::Floating => SerialSurface::Floating,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Request {
    plugin: String,
    surface: Surface,
    action: String,
    effect: SerialEffect,
    generation: u64,
    epoch: u64,
}

impl Request {
    fn effect(&self) -> SerialEffect {
        self.effect
    }

    fn accepts(&self, call_id: u64, update: &SerialUpdate) -> bool {
        self.plugin == update.plugin
            && self.generation == update.generation
            && self.surface.panel() == Some(update.panel.as_str())
            && call_id == update.call_id
    }
}

#[derive(Default)]
pub(super) struct Extensions {
    pub(super) active: Option<String>,
    running: Option<(Request, u64)>,
    values: BTreeMap<FieldKey, String>,
    pub(super) message: Option<String>,
    outcomes: BTreeMap<String, String>,
}

fn title<'a>(plugin: &'a Plugin, action: &'a SerialAction) -> &'a str {
    plugin
        .commands
        .iter()
        .find(|command| command.id == action.command)
        .map_or(action.id.as_str(), |command| command.title.as_str())
}

fn has_content(ext: &SerialExtensions) -> bool {
    !ext.actions.is_empty()
        || !ext.panels.is_empty()
        || !ext.toolbar.is_empty()
        || !ext.floating.is_empty()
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
        let plugin = self
            .extensions
            .running
            .as_ref()
            .map(|(request, _)| request.plugin.clone());
        if let Some(plugin) = &plugin
            && let Some(host) = &mut self.host
        {
            host.cancel_plugin(plugin);
        }
        if let Some((request, _)) = self.extensions.running.take() {
            let plugin = request.plugin;
            self.discard_extension_result = Some(plugin.clone());
            self.extensions.message = Some("已取消串口操作".into());
            self.extensions.outcomes.insert(plugin, "已取消".into());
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
            .find(|p| request.surface.panel() == Some(p.id.as_str()))
            .map(|p| p.fields.clone());
        let mut queried = None;
        let (outcome, message) = match &result.1 {
            Err(error) => (
                format!("错误 · {error}"),
                format!("{} · {error}", request.plugin),
            ),
            Ok(output) => {
                for update in updates.into_iter().filter(|u| request.accepts(call_id, u)) {
                    for [name, value] in update.fields {
                        if fields.as_ref().is_some_and(|f| f.contains(&name)) {
                            queried.get_or_insert_with(|| value.clone());
                            self.extensions
                                .values
                                .insert(FieldKey::new(&update.plugin, &update.panel, &name), value);
                        }
                    }
                }
                let text: String = output
                    .chars()
                    .map(|ch| if ch.is_control() { ' ' } else { ch })
                    .take(240)
                    .collect();
                let outcome = queried.unwrap_or_else(|| {
                    if text.trim().is_empty() {
                        "操作完成".into()
                    } else {
                        text.trim().to_owned()
                    }
                });
                (outcome, format!("{} · 操作完成", request.plugin))
            }
        };
        self.extensions
            .outcomes
            .insert(request.plugin.clone(), outcome);
        self.extensions.message = Some(message);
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

    fn extension_available(&self, id: &str) -> bool {
        self.plugins.extensions().any(|(plugin, ext)| {
            plugin.id == id && self.extension_visible(plugin) && has_content(ext)
        })
    }

    pub(crate) fn has_extensions(&self) -> bool {
        self.plugins
            .extensions()
            .any(|(plugin, ext)| self.extension_visible(plugin) && has_content(ext))
    }

    pub(crate) fn reset_extensions(&mut self) {
        if self.plugins.extensions.running.is_some() {
            self.plugins.cancel_running();
        }
        self.plugins.extensions = Extensions::default();
    }

    /// Clear this plugin's per-connection extension state. Rebinding one plugin
    /// must not cancel or erase a different plugin's action on another port.
    pub(crate) fn reset_extensions_for(&mut self, plugin: &str) {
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
        self.plugins.extensions.outcomes.remove(plugin);
    }

    fn extension_generation(&self, plugin: &str) -> Option<u64> {
        self.plugin_access_for(plugin)
            .filter(|access| access.connected())
            .map(|access| access.generation())
    }

    fn extension_ready(&self, request: &Request) -> bool {
        let page = &self.plugins;
        if self.extension_generation(&request.plugin) != Some(request.generation)
            || request.epoch != page.load_epoch
            || page.busy
            || page.running_for(&request.plugin)
            || page.pending_confirm.is_some()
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
            let listed = match &request.surface {
                Surface::Panel(id) => ext
                    .panels
                    .iter()
                    .any(|p| &p.id == id && p.actions.contains(&action.id)),
                Surface::Toolbar => ext.toolbar.contains(&action.id),
                Surface::Floating => ext.floating.contains(&action.id),
            };
            listed
                && !self.plugin_session_busy(plugin)
                && plugin
                    .commands
                    .iter()
                    .any(|c| c.id == action.command && self.check_command_ready(plugin, c).is_ok())
        })
    }

    /// Execute an extension action directly in the current serial context. The host
    /// still validates the negotiated descriptor, session generation and command
    /// permissions; the per-connection grant is established by this explicit click.
    fn invoke_extension(&mut self, request: Request) {
        self.bind_plugins();
        if !self.extension_ready(&request) {
            self.plugins.extensions.message =
                Some("设备忙、连接或插件状态已变化，请重试".into());
            return;
        }
        let page = &mut self.plugins;
        let Some(host) = &mut page.host else {
            return;
        };
        if !host.serial_granted(&request.plugin, request.effect()) {
            if let Err(error) = host.set_serial_grant(&request.plugin, request.effect(), true) {
                page.extensions.message = Some(error);
                return;
            }
        }
        page.extensions.outcomes.remove(&request.plugin);
        page.extensions.message = None;
        match host.invoke_serial_at(
            &request.plugin,
            request.surface.host(),
            &request.action,
            request.generation,
        ) {
            Ok(call_id) => page.extensions.running = Some((request, call_id)),
            Err(error) => page.extensions.message = Some(error),
        }
    }

    pub(crate) fn activate_detected_extensions(&mut self, detected: &[String]) -> bool {
        let mut active = None;
        for id in detected {
            if self.extension_available(id) {
                active = Some(id.clone());
            }
        }
        let Some(id) = active else {
            return false;
        };
        if self.plugins.extensions.active.as_deref() != Some(id.as_str()) {
            self.plugins.extensions.active = Some(id);
            self.plugins.extensions.message = None;
        }
        self.auto_open_extensions();
        true
    }

    fn activate_extension(&mut self, id: &str) {
        if self.extension_available(id) && self.plugins.extensions.active.as_deref() != Some(id) {
            self.plugins.extensions.active = Some(id.to_owned());
            self.plugins.extensions.message = None;
        }
    }

    fn extension_action(
        &self,
        plugin: &Plugin,
        surface: Surface,
        action: &SerialAction,
        cx: &Context<Self>,
    ) -> Div {
        let request = Request {
            plugin: plugin.id.clone(),
            surface: surface.clone(),
            action: action.id.clone(),
            effect: action.effect,
            generation: self.extension_generation(&plugin.id).unwrap_or_default(),
            epoch: self.plugins.load_epoch,
        };
        let state = &self.plugins.extensions;
        let key = SharedString::from(format!(
            "extension/{}/{}/{}",
            plugin.id,
            surface.key(),
            action.id
        ));
        let label = title(plugin, action).to_owned();
        if state
            .running
            .as_ref()
            .is_some_and(|(active, _)| *active == request)
        {
            return row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(muted(label))
                .child(Self::segment(
                    cx,
                    SharedString::from(format!("extension-cancel/{}", plugin.id)),
                    "取消运行",
                    false,
                    true,
                    |s, _, _| s.plugins.cancel_running(),
                ));
        }
        let enabled = self.extension_ready(&request);
        let action_request = request.clone();
        let button = if let Some(icon_name) = action.icon.as_deref() {
            Self::segment_icon(
                cx,
                key,
                icon_name,
                label,
                false,
                enabled,
                move |s, _, _| s.invoke_extension(action_request.clone()),
            )
        } else {
            Self::segment(
                cx,
                key,
                label,
                false,
                enabled,
                move |s, _, _| s.invoke_extension(action_request.clone()),
            )
        };
        row().child(button)
    }

    pub(crate) fn extension_panel(&self, cx: &Context<Self>) -> Div {
        let available: Vec<(&Plugin, &SerialExtensions)> = self
            .plugins
            .extensions()
            .filter(|(plugin, ext)| self.extension_visible(plugin) && has_content(ext))
            .collect();
        let mut body = col().gap_3();
        if let Some(message) = &self.plugins.extensions.message {
            body = body.child(muted(message.clone()));
        }
        if available.is_empty() {
            return body.child(muted("当前串口没有可用的扩展插件。"));
        }
        let active = self.plugins.extensions.active.as_deref().and_then(|id| {
            available
                .iter()
                .copied()
                .find(|(plugin, _)| plugin.id == id)
        });
        let Some((plugin, ext)) = active else {
            body = body
                .child(div().font_weight(FontWeight::BOLD).child("选择要激活的扩展"))
                .child(muted("当前串口尚未识别到扩展插件，请选择要激活的插件。"));
            for (plugin, ext) in &available {
                let id = plugin.id.clone();
                let subtitle = ext
                    .detection
                    .as_ref()
                    .map(|detection| detection.title.clone())
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| plugin.name.clone());
                body = body.child(
                    col()
                        .gap_1()
                        .p_3()
                        .rounded_md()
                        .bg(rgb(BG))
                        .border_1()
                        .border_color(rgb(LINE))
                        .child(
                            row()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(plugin.name.clone()),
                                )
                                .child(div().flex_1())
                                .child(Self::segment(
                                    cx,
                                    SharedString::from(format!("extension-activate-{}", plugin.id)),
                                    "激活",
                                    false,
                                    !self.plugins.busy,
                                    move |s, _, _| s.activate_extension(&id),
                                )),
                        )
                        .child(muted(format!("{} · {}", subtitle, plugin.id)))
                        .when(!ext.actions.is_empty(), |d| {
                            d.child(muted(format!("可用操作 {} 个", ext.actions.len())))
                        }),
                );
            }
            return body;
        };

        let generation = self.extension_generation(&plugin.id);
        let association = self
            .device
            .associations
            .iter()
            .find(|association| association.plugin == plugin.id);
        let mut card = col()
            .gap_3()
            .child(
                row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(plugin.name.clone()),
                    )
                    .child(div().flex_1())
                    .when(available.len() > 1, |d| {
                        d.child(muted(format!("{} 个扩展", available.len())))
                    }),
            )
            .child(muted(plugin.id.clone()));
        let (status, color) = if let Some(association) = association {
            (
                format!("已识别 · {} · {}", association.title, association.evidence),
                GREEN,
            )
        } else if generation.is_none() {
            ("连接串口后可执行扩展操作".to_string(), DIM)
        } else {
            ("已激活 · 操作与当前串口共享事务队列".to_string(), BLUE)
        };
        card = card.child(muted(status).text_color(rgb(color)));

        let mut quick_actions = Vec::new();
        for action in &ext.actions {
            if action.effect != SerialEffect::Control {
                continue;
            }
            let surface = if ext.toolbar.contains(&action.id) {
                Surface::Toolbar
            } else if ext.floating.contains(&action.id) {
                Surface::Floating
            } else {
                continue;
            };
            quick_actions.push((surface, action));
        }
        if !quick_actions.is_empty() {
            let mut operations = row().flex_wrap().items_center().gap_2();
            for (surface, action) in quick_actions {
                operations = operations.child(self.extension_action(plugin, surface, action, cx));
            }
            card = card.child(
                col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("快捷操作"),
                    )
                    .child(operations),
            );
        }

        for panel in &ext.panels {
            let mut view = col()
                .gap_2()
                .p_3()
                .rounded_md()
                .bg(rgb(BG))
                .border_1()
                .border_color(rgb(LINE))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(panel.title.clone()),
                );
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
                    view = view.child(self.extension_action(
                        plugin,
                        Surface::Panel(panel.id.clone()),
                        action,
                        cx,
                    ));
                }
            }
            card = card.child(view);
        }

        if let Some(outcome) = self.plugins.extensions.outcomes.get(&plugin.id) {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(TEXT))
                    .whitespace_normal()
                    .child(outcome.clone()),
            );
        }

        if available.len() > 1 {
            let mut switches = row().flex_wrap().items_center().gap_1();
            for (candidate, _) in &available {
                let id = candidate.id.clone();
                switches = switches.child(Self::segment(
                    cx,
                    SharedString::from(format!("extension-switch-{}", candidate.id)),
                    candidate.name.clone(),
                    candidate.id == plugin.id,
                    !self.plugins.busy,
                    move |s, _, _| s.activate_extension(&id),
                ));
            }
            card = card
                .child(col().gap_1().child(muted("切换扩展")).child(switches));
        }
        body = body.child(card);
        body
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
        self.exercise_extension_smoke(cx);
        let generation = self.extension_generation(DEMO).expect("connected demo");
        let epoch = self.plugins.load_epoch;
        let queried = self
            .plugins
            .extensions
            .values
            .get(&FieldKey::new(DEMO, "device", "status"))
            .is_some_and(|value| value == "运行");
        if !queried {
            self.activate_extension(DEMO);
            let request = Request {
                plugin: DEMO.into(),
                surface: Surface::Panel("device".into()),
                action: "refresh".into(),
                effect: SerialEffect::Query,
                generation,
                epoch,
            };
            assert!(self.extension_ready(&request));
            self.invoke_extension(request);
            assert_eq!(
                self.plugins.running(),
                Some(DEMO),
                "{:?}",
                self.plugins.extensions.message
            );
            return false;
        }
        if !self
            .plugins
            .extensions
            .outcomes
            .get(DEMO)
            .is_some_and(|outcome| outcome.contains("[模拟] 重启设备完成"))
        {
            let request = Request {
                plugin: DEMO.into(),
                surface: Surface::Toolbar,
                action: "restart".into(),
                effect: SerialEffect::Control,
                generation,
                epoch,
            };
            assert!(self.extension_ready(&request));
            self.invoke_extension(request);
            assert_eq!(
                self.plugins.running(),
                Some(DEMO),
                "{:?}",
                self.plugins.extensions.message
            );
            return false;
        }
        true
    }

    pub(crate) fn exercise_extension_smoke(&mut self, cx: &mut Context<Self>) {
        self.bind_plugins();
        let access = self.plugin_access().expect("connected demo");
        assert!(access.is_demo());
        assert!(self.plugins.running().is_none());
        let Some((plugin, ext)) = self
            .plugins
            .extensions()
            .find(|(p, _)| p.id == "test.extension")
            .map(|(p, e)| (p.id.clone(), e.clone()))
        else {
            return;
        };
        self.activate_extension(&plugin);
        assert_eq!(
            self.plugins.extensions.active.as_deref(),
            Some(plugin.as_str())
        );
        let _ = self.extension_panel(cx);
        assert!(self.plugins.running().is_none());
        let generation = access.generation();
        let epoch = self.plugins.load_epoch;
        for action in &ext.actions {
            let panel = ext
                .panels
                .iter()
                .find(|p| p.actions.contains(&action.id))
                .map(|p| p.id.clone());
            let surface = if let Some(panel) = panel {
                Surface::Panel(panel)
            } else if ext.toolbar.contains(&action.id) {
                Surface::Toolbar
            } else {
                Surface::Floating
            };
            let request = Request {
                plugin: plugin.clone(),
                surface,
                action: action.id.clone(),
                effect: action.effect,
                generation,
                epoch,
            };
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
            let _ = self.extension_panel(cx);
            assert!(self.plugins.running().is_none());
        }
    }
}

#[core::prelude::v1::test]
fn extension_results_are_scoped_to_call_session_plugin_and_panel() {
    let request = Request {
        plugin: "a".into(),
        surface: Surface::Panel("device".into()),
        action: "identify".into(),
        effect: SerialEffect::Query,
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
