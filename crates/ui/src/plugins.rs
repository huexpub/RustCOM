use super::*;
use rustcom_plugin_host::{
    Command, Field, FieldKind, Host, PackagePreview, PermissionChanges, Plugin, UiDocument,
};
use std::collections::BTreeMap;

mod extensions;
mod decode;
pub(super) mod embedded;
mod live;
mod ports;
#[cfg(test)]
mod smoke;
mod schema;
mod view;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FieldKey {
    pub(crate) plugin: String,
    pub(crate) command: String,
    pub(crate) field: String,
}

impl FieldKey {
    pub(crate) fn new(plugin: &str, command: &str, field: &str) -> Self {
        Self {
            plugin: plugin.to_owned(),
            command: command.to_owned(),
            field: field.to_owned(),
        }
    }
}

pub(crate) struct FieldState {
    pub(crate) value: String,
    pub(crate) default: String,
    pub(crate) kind: FieldKind,
    pub(crate) input: Option<Entity<InputState>>,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingConfirm {
    pub(crate) plugin: String,
    pub(crate) command: String,
    pub(crate) title: String,
    pub(crate) input: String,
    pub(crate) confirm: String,
    pub(crate) serial: bool,
    pub(crate) timeout_secs: Option<u64>,
}

#[derive(Clone, Debug)]
pub(crate) struct CommandGroup {
    pub(crate) title: String,
    pub(crate) hint: String,
    pub(crate) planned: Vec<String>,
    pub(crate) commands: Vec<Command>,
    pub(crate) fallback: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum PreparedRequest {
    Confirm(PendingConfirm),
    Run {
        plugin: String,
        command: String,
        input: String,
    },
}

pub(crate) fn build_command_input(
    command: &Command,
    field_values: &BTreeMap<String, String>,
    legacy_hex: &str,
) -> Result<String, String> {
    if command.fields.is_empty() {
        return Ok(if command.serial {
            String::new()
        } else {
            legacy_hex.to_owned()
        });
    }
    let mut object = serde_json::Map::new();
    for field in &command.fields {
        let value = field_values
            .get(&field.id)
            .map_or("", String::as_str)
            .trim();
        if value.is_empty() {
            return Err(format!("请填写「{}」", field.label));
        }
        object.insert(
            field.id.clone(),
            serde_json::Value::String(value.to_owned()),
        );
    }
    serde_json::to_string(&serde_json::Value::Object(object))
        .map_err(|error| format!("参数序列化失败：{error}"))
}

pub(crate) fn prepare_command_request(
    plugin: &Plugin,
    command: &Command,
    field_values: &BTreeMap<String, String>,
    legacy_hex: &str,
) -> Result<PreparedRequest, String> {
    let input = build_command_input(command, field_values, legacy_hex)?;
    if let Some(confirm) = command
        .confirm
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        Ok(PreparedRequest::Confirm(PendingConfirm {
            plugin: plugin.id.clone(),
            command: command.id.clone(),
            title: command.title.clone(),
            input,
            confirm: confirm.to_owned(),
            serial: command.serial,
            timeout_secs: command.timeout_secs,
        }))
    } else {
        Ok(PreparedRequest::Run {
            plugin: plugin.id.clone(),
            command: command.id.clone(),
            input,
        })
    }
}

pub(crate) fn group_commands(plugin: &Plugin) -> Vec<CommandGroup> {
    if plugin.groups.is_empty() {
        return Vec::new();
    }
    let mut groups: Vec<CommandGroup> = plugin
        .groups
        .iter()
        .map(|group| CommandGroup {
            title: group.title.clone(),
            hint: group.hint.clone(),
            planned: group.planned.clone(),
            commands: Vec::new(),
            fallback: false,
        })
        .collect();
    let mut fallback = Vec::new();
    for command in &plugin.commands {
        if let Some(group_id) = command.group.as_deref()
            && let Some(group) = groups.iter_mut().find(|group| group.title == group_id)
        {
            group.commands.push(command.clone());
            continue;
        }
        fallback.push(command.clone());
    }
    if !fallback.is_empty() {
        groups.push(CommandGroup {
            title: "其他操作".into(),
            hint: String::new(),
            planned: Vec::new(),
            commands: fallback,
            fallback: true,
        });
    }
    groups
}

pub(crate) fn permission_labels(plugin: &Plugin) -> Vec<&'static str> {
    let allows = |capability: &str| plugin.capabilities.iter().any(|c| c == capability);
    let mut labels = Vec::new();
    if plugin.commands.iter().any(|command| !command.serial) {
        labels.push("读取提交的输入");
    }
    if allows("serial.observe") {
        labels.push("观察原始收发");
    }
    if allows("serial.exchange") {
        labels.push("串口读写");
    }
    if allows("serial.control") {
        labels.push("控制线 DTR/RTS");
    }
    if allows("serial.flash") {
        labels.push("擦写 Flash（长操作）");
    }
    if allows("serial.stream") {
        labels.push("串口流式读写（长事务）");
    }
    if allows("serial.configure") {
        labels.push("临时调整波特率、清空接收缓冲区");
    }
    if labels.is_empty() {
        labels.push("无额外权限");
    }
    labels
}

pub(crate) fn command_timeout_hint(command: &Command) -> Option<String> {
    command
        .timeout_secs
        .map(|seconds| format!("最长 {seconds} 秒"))
}

fn describe_capability(capability: &str) -> String {
    match capability {
        "command" => "命令调用".into(),
        "serial.observe" => "观察原始收发".into(),
        "serial.exchange" => "串口读写".into(),
        "serial.control" => "控制线 DTR/RTS".into(),
        "serial.flash" => "擦写 Flash（长操作）".into(),
        "serial.stream" => "串口流式读写（长事务）".into(),
        "serial.configure" => "临时调整波特率、清空接收缓冲区".into(),
        "ui.runtime" => "运行时 UI 更新".into(),
        "ui.embedded" => "插件自有窗口 UI".into(),
        "logfs" => "写入统一日志 (logfs)".into(),
        other => other.to_string(),
    }
}

pub(crate) fn preview_permission_labels(preview: &PackagePreview) -> Vec<String> {
    let allows = |capability: &str| preview.permissions.iter().any(|c| c == capability);
    let mut labels = Vec::new();
    if preview.has_offline_commands {
        labels.push("读取提交的输入".to_string());
    }
    if allows("serial.observe") {
        labels.push("观察原始收发".into());
    }
    if allows("serial.exchange") {
        labels.push("串口读写".into());
    }
    if allows("serial.control") {
        labels.push("控制线 DTR/RTS".into());
    }
    if allows("serial.flash") {
        labels.push("擦写 Flash（长操作）".into());
    }
    if allows("serial.stream") {
        labels.push("串口流式读写（长事务）".into());
    }
    if allows("serial.configure") {
        labels.push("临时调整波特率、清空接收缓冲区".into());
    }
    if allows("logfs") {
        labels.push("写入统一日志 (logfs)".into());
    }
    if labels.is_empty() {
        labels.push("无额外权限".into());
    }
    labels
}

pub(crate) fn permission_change_lines(changes: &PermissionChanges) -> Vec<String> {
    let mut lines = Vec::new();
    if !changes.added_capabilities.is_empty() {
        let items: Vec<_> = changes
            .added_capabilities
            .iter()
            .map(|capability| describe_capability(capability))
            .collect();
        lines.push(format!("新增权限  {}", items.join("、")));
    }
    if !changes.removed_capabilities.is_empty() {
        let items: Vec<_> = changes
            .removed_capabilities
            .iter()
            .map(|capability| describe_capability(capability))
            .collect();
        lines.push(format!("移除权限  {}", items.join("、")));
    }
    if !changes.added_commands.is_empty() {
        lines.push(format!("新增命令  {}", changes.added_commands.join("、")));
    }
    if !changes.removed_commands.is_empty() {
        lines.push(format!("移除命令  {}", changes.removed_commands.join("、")));
    }
    lines
}

#[derive(Clone, Debug)]
pub(crate) struct PendingPackage {
    pub(crate) path: PathBuf,
    pub(crate) preview: PackagePreview,
}

impl PendingPackage {
    pub(crate) fn confirm_label(&self) -> &'static str {
        if self.preview.current_version.is_some() {
            "确认升级"
        } else {
            "确认安装"
        }
    }

    pub(crate) fn version_summary(&self) -> String {
        match &self.preview.current_version {
            Some(current) => format!("升级  v{current} → v{}", self.preview.version),
            None => format!("新安装  v{}", self.preview.version),
        }
    }

    pub(crate) fn permission_labels(&self) -> Vec<String> {
        preview_permission_labels(&self.preview)
    }

    pub(crate) fn change_lines(&self) -> Vec<String> {
        permission_change_lines(&self.preview.permission_changes)
    }
}

#[derive(Default)]
pub(crate) struct PackagePrompt {
    pending: Option<PendingPackage>,
}

impl PackagePrompt {
    pub(crate) fn set(&mut self, pending: PendingPackage) {
        self.pending = Some(pending);
    }

    pub(crate) fn get(&self) -> Option<&PendingPackage> {
        self.pending.as_ref()
    }

    pub(crate) fn take(&mut self) -> Option<PendingPackage> {
        self.pending.take()
    }

    pub(crate) fn cancel(&mut self) {
        self.pending = None;
    }
}

pub(super) struct PluginPage {
    pub(super) host: Option<Host>,
    pub(crate) tools: rustcom_plugin_ui::Tools,
    ports: BTreeMap<String, ports::PluginPortState>,
    extensions: extensions::Extensions,
    decodes: decode::Decodes,
    pending_extension_outcomes: Vec<rustcom_plugin_host::ExtensionOutcome>,
    pub(crate) busy: bool,
    pub(crate) load_epoch: u64,
    pub(crate) entries: Vec<Plugin>,
    pub(crate) outputs: BTreeMap<String, Result<String, String>>,
    input: Entity<InputState>,
    pub(crate) error: Option<String>,
    pub(crate) output: Option<(String, Result<String, String>)>,
    pub(crate) fields: BTreeMap<FieldKey, FieldState>,
    pub(crate) pending_confirm: Option<PendingConfirm>,
    pub(crate) pending_package: PackagePrompt,
    pub(crate) ui_tabs: BTreeMap<String, String>,
    pub(crate) ui_widgets: BTreeMap<String, String>,
    pub(crate) ui_runtime: BTreeMap<(String, String), UiDocument>,
    pub(crate) ui_runtime_error: Option<String>,
    pub(crate) embedded_handles: BTreeMap<String, isize>,
    pub(crate) embedded_windows: BTreeMap<String, embedded::EmbeddedWindow>,
    pub(crate) embedded_rects: BTreeMap<String, (i32, i32, i32, i32)>,
    pub(crate) embedded_visible: BTreeMap<String, bool>,
    pub(crate) pending_host_blur: bool,
    pub(crate) last_host_click: Option<std::time::Instant>,
    /// Last host capability state pushed to each embedded plugin UI.
    pub(crate) embedded_states: BTreeMap<String, rustcom_plugin_host::UiHostState>,
}

impl PluginPage {
    pub(crate) fn decode_highlight_span(&self, key: (u64, usize)) -> Option<(usize, usize)> {
        self.decodes.highlight_span(key)
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        Self {
            host: None,
            tools: Default::default(),
            ports: BTreeMap::new(),
            extensions: Default::default(),
            decodes: Default::default(),
            pending_extension_outcomes: Vec::new(),
            busy: false,
            load_epoch: 0,
            entries: vec![],
            outputs: BTreeMap::new(),
            input: cx.new(|cx| InputState::new(window, cx).placeholder("例如  01 03 00 00 00 0A")),
            error: None,
            output: None,
            fields: BTreeMap::new(),
            pending_confirm: None,
            pending_package: PackagePrompt::default(),
            ui_tabs: BTreeMap::new(),
            ui_widgets: BTreeMap::new(),
            ui_runtime: BTreeMap::new(),
            ui_runtime_error: None,
            embedded_handles: BTreeMap::new(),
            embedded_windows: BTreeMap::new(),
            embedded_rects: BTreeMap::new(),
            embedded_visible: BTreeMap::new(),
            pending_host_blur: false,
            last_host_click: None,
            embedded_states: BTreeMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn active_extension(&self) -> Option<&str> {
        self.extensions.active.iter().next().map(String::as_str)
    }

    #[cfg(test)]
    pub(crate) fn detected_extensions(&self) -> Vec<&str> {
        self.extensions.detected.iter().map(String::as_str).collect()
    }

    pub(crate) fn ui_tab_index(
        &self,
        plugin: &str,
        tabs: &[rustcom_plugin_host::UiTabContribution],
    ) -> usize {        let Some(selected) = self.ui_tabs.get(plugin) else {
            return 0;
        };
        tabs.iter()
            .position(|tab| tab.id == *selected)
            .unwrap_or(0)
    }

    pub(crate) fn set_ui_tab(&mut self, plugin: &str, id: &str) {
        self.ui_tabs.insert(plugin.to_owned(), id.to_owned());
    }

    pub(crate) fn ui_widget(&self, key: &str, fallback: &str) -> String {
        self.ui_widgets
            .get(key)
            .cloned()
            .unwrap_or_else(|| fallback.to_owned())
    }

    pub(crate) fn set_ui_widget(&mut self, key: String, value: String) {
        self.ui_widgets.insert(key, value);
    }

    pub(crate) fn runtime_schema(
        &self,
        plugin: &str,
        registration: &str,
    ) -> Option<&UiDocument> {
        self.ui_runtime
            .get(&(plugin.to_owned(), registration.to_owned()))
    }

    pub(super) fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Some(result) = self.host.as_mut().and_then(Host::poll) {
            changed = true;
            if self.entries.iter().any(|p| p.enabled && p.id == result.0) {
                let id = result.0.clone();
                self.outputs.insert(id.clone(), result.1.clone());
                self.output = Some(result);
            }
        }
        if let Some(host) = self.host.as_mut() {
            self.pending_extension_outcomes
                .extend(host.drain_extensions());
        }
        let Self {
            host,
            entries,
            decodes,
            extensions,
            ..
        } = self;
        if let Some(host) = host.as_mut() {
            for outcome in host.drain_decodes() {
                changed = true;
                decodes.finish(outcome, &extensions.active, entries);
            }
            decodes.dispatch(host, entries);
        }
        changed
    }

    pub(super) fn update_sources(&self) -> Vec<rustcom_plugin_host::PluginUpdateSource> {
        self.host
            .as_ref()
            .map(Host::update_sources)
            .unwrap_or_default()
    }
    pub(super) fn running(&self) -> Option<&str> {
        self.host.as_ref().and_then(Host::running)
    }

    pub(super) fn running_for(&self, id: &str) -> bool {
        self.host.as_ref().is_some_and(|host| host.running_for(id))
    }

    pub(super) fn clear_plugin_output(&mut self, id: &str) {
        self.outputs.remove(id);
        if self
            .output
            .as_ref()
            .is_some_and(|(output_id, _)| output_id == id)
        {
            self.output = None;
        }
    }

    pub(super) fn store_plugin_output(&mut self, id: &str, result: Result<String, String>) {
        self.outputs.insert(id.to_owned(), result.clone());
        self.output = Some((id.to_owned(), result));
    }

    pub(super) fn cancel_running_for(&mut self, id: &str) {
        if let Some(host) = &mut self.host {
            host.cancel_plugin(id);
        }
    }

    pub(super) fn reconcile_fields(&mut self) {
        let mut expected: BTreeMap<FieldKey, (FieldKind, String)> = BTreeMap::new();
        for plugin in self.entries.iter().filter(|plugin| plugin.enabled) {
            for command in &plugin.commands {
                for field in &command.fields {
                    expected.insert(
                        FieldKey::new(&plugin.id, &command.id, &field.id),
                        (field.kind, field.default.clone()),
                    );
                }
            }
        }
        self.fields.retain(|key, state| {
            expected
                .get(key)
                .is_some_and(|(kind, default)| state.kind == *kind && state.default == *default)
        });
    }
}

impl Desktop {
    pub(super) fn open_plugins(&mut self, cx: &mut Context<Self>) {
        if self.plugins.host.is_none() {
            self.edit_plugins(cx, |_| Ok(()));
        }
    }

    #[allow(dead_code)]
    pub(super) fn enabled_plugin_tabs(&self) -> Vec<(String, String)> {
        self.plugins
            .entries
            .iter()
            .filter(|plugin| plugin.enabled && plugin.tab.is_some())
            .map(|plugin| {
                let label = plugin.tab.clone().unwrap_or_else(|| plugin.name.clone());
                (plugin.id.clone(), label)
            })
            .collect()
    }

    pub(super) fn sync_plugin_selection(&mut self) -> bool {
        let id = match &self.page {
            Page::Plugin(id) => id.clone(),
            _ => return false,
        };
        if self
            .plugins
            .entries
            .iter()
            .any(|plugin| plugin.enabled && plugin.id == id && plugin.tab.is_some())
        {
            return false;
        }
        self.plugins.tools.remove(&id);
        self.plugins.fields.retain(|key, _| key.plugin != id);
        if self
            .plugins
            .pending_confirm
            .as_ref()
            .is_some_and(|pending| pending.plugin == id)
        {
            self.plugins.pending_confirm = None;
        }
        self.plugins.clear_plugin_output(&id);
        self.plugins.ui_tabs.remove(&id);
        self.plugins.ui_runtime.retain(|(plugin, _), _| plugin != &id);
        self.plugins
            .ui_widgets
            .retain(|key, _| key.split('/').next() != Some(id.as_str()));
        self.plugins.embedded_handles.remove(&id);
        self.plugins.embedded_windows.remove(&id);
        self.plugins.embedded_rects.remove(&id);
        self.plugins.embedded_visible.remove(&id);
        self.plugins.embedded_states.remove(&id);
        self.page = Page::Plugins;
        true
    }

    // The host has a single owner. Keep filesystem work off the window thread.
    fn edit_plugins(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Host) -> Result<(), String> + Send + 'static,
    ) {
        self.edit_plugins_with(cx, None, edit);
    }

    fn edit_plugins_with(
        &mut self,
        cx: &mut Context<Self>,
        success: Option<String>,
        edit: impl FnOnce(&mut Host) -> Result<(), String> + Send + 'static,
    ) {
        if self.plugins.busy {
            return;
        }
        self.reset_extensions();
        self.plugins.busy = true;
        self.plugins.error = None;
        self.plugins.pending_package.cancel();
        self.plugins.load_epoch = self.plugins.load_epoch.wrapping_add(1);
        let epoch = self.plugins.load_epoch;
        let editing = self.plugins.host.is_some();
        let host = self.plugins.host.take();
        let task = cx.background_spawn(async move {
            let mut host = host.map_or_else(Host::open, Ok)?;
            let result = edit(&mut host);
            let entries = host.list();
            Ok::<_, String>((host, entries, result))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |s, cx| {
                if s.plugins.load_epoch != epoch {
                    return;
                }
                let page = &mut s.plugins;
                page.busy = false;
                match result {
                    Ok((host, entries, result)) => {
                        page.host = Some(host);
                        let changed: Vec<String> = page
                            .entries
                            .iter()
                            .filter(|old| {
                                !entries.iter().any(|p| {
                                    p.id == old.id
                                        && p.enabled
                                        && p.version == old.version
                                        && p.source == old.source
                                })
                            })
                            .map(|p| p.id.clone())
                            .collect();
                        for id in &changed {
                            page.tools.remove(id);
                            page.outputs.remove(id);
                        }
                        page.entries = entries;
                        let now_active: std::collections::BTreeSet<String> = page
                            .entries
                            .iter()
                            .filter(|plugin| plugin.enabled)
                            .map(|plugin| plugin.id.clone())
                            .collect();
                        page.ui_tabs.retain(|id, _| now_active.contains(id));
                        page.ui_runtime.retain(|(id, _), _| {
                            now_active.contains(id) && !changed.contains(id)
                        });
                        page.ui_widgets.retain(|key, _| {
                            key.split('/')
                                .next()
                                .is_some_and(|id| now_active.contains(id))
                        });
                        page.embedded_handles.retain(|id, _| now_active.contains(id));
                        page.embedded_windows.retain(|id, _| now_active.contains(id));
                        page.embedded_rects.retain(|id, _| now_active.contains(id));
                        page.embedded_visible.retain(|id, _| now_active.contains(id));
                        page.embedded_states.retain(|id, _| now_active.contains(id));
                        page.ui_runtime_error = None;
                        let active: std::collections::BTreeSet<String> = page
                            .entries
                            .iter()
                            .filter(|plugin| plugin.enabled)
                            .map(|plugin| plugin.id.clone())
                            .collect();
                        page.outputs.retain(|id, _| active.contains(id));
                        if page
                            .output
                            .as_ref()
                            .is_some_and(|(id, _)| changed.contains(id) || !active.contains(id))
                        {
                            page.output = None;
                        }
                        page.error = result.err();
                        page.reconcile_fields();
                        page.pending_confirm = None;
                    }
                    Err(error) => page.error = Some(error),
                }
                if let Some(e) = page.error.clone() {
                    s.notify_event("插件", e, None);
                } else if let Some(message) = success {
                    s.notify_event("插件", message, None);
                } else if editing {
                    s.notify_event("插件", "插件配置已更新".into(), None);
                }
                s.invalidate_plugin_updates();
                if !s.updates.started && !cfg!(test) {
                    s.updates.started = true;
                    if s.updates.automatic {
                        s.check_updates(None, cx);
                    }
                }
                let _ = s.sync_plugin_selection();
                s.update_plugins(cx);
                s.remeasure_annotations();
                cx.notify();
            });
        })
        .detach();
    }

    fn import_package(&mut self, cx: &mut Context<Self>) {
        if self.plugins.busy {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择离线插件包".into()),
        });
        cx.spawn(async move |weak, cx| {
            let selection = picker.await;
            let _ = weak.update(cx, |s, cx| {
                match selection {
                    Ok(Ok(Some(mut paths))) => {
                        if let Some(path) = paths.pop() {
                            s.inspect_package(path, cx);
                        }
                    }
                    Ok(Ok(None)) => return,
                    Ok(Err(error)) => {
                        let message = error.to_string();
                        s.plugins.error = Some(message.clone());
                        s.notify_event("插件", message, None);
                    }
                    Err(_) => {
                        let message = "无法打开文件选择器".to_string();
                        s.plugins.error = Some(message.clone());
                        s.notify_event("插件", message, None);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn inspect_package(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.plugins.busy {
            return;
        }
        self.plugins.busy = true;
        self.plugins.error = None;
        self.plugins.pending_package.cancel();
        self.plugins.load_epoch = self.plugins.load_epoch.wrapping_add(1);
        let epoch = self.plugins.load_epoch;
        let host = self.plugins.host.take();
        let task = cx.background_spawn(async move {
            let host = host.map_or_else(Host::open, Ok)?;
            let preview = host.inspect_package(&path);
            let entries = host.list();
            Ok::<_, String>((host, entries, preview, path))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |s, cx| {
                if s.plugins.load_epoch != epoch {
                    return;
                }
                let mut notify = None;
                match result {
                    Ok((host, entries, preview, path)) => {
                        let page = &mut s.plugins;
                        page.busy = false;
                        page.host = Some(host);
                        for old in &page.entries {
                            if !entries.iter().any(|p| {
                                p.id == old.id
                                    && p.enabled
                                    && p.version == old.version
                                    && p.source == old.source
                            }) {
                                page.tools.remove(&old.id);
                                page.outputs.remove(&old.id);
                            }
                        }
                        page.entries = entries;
                        let now_active: std::collections::BTreeSet<String> = page
                            .entries
                            .iter()
                            .filter(|plugin| plugin.enabled)
                            .map(|plugin| plugin.id.clone())
                            .collect();
                        page.ui_tabs.retain(|id, _| now_active.contains(id));
                        page.ui_runtime.retain(|(id, _), _| now_active.contains(id));
                        page.ui_widgets.retain(|key, _| {
                            key.split('/')
                                .next()
                                .is_some_and(|id| now_active.contains(id))
                        });
                        page.embedded_handles.retain(|id, _| now_active.contains(id));
                        page.embedded_windows.retain(|id, _| now_active.contains(id));
                        page.embedded_rects.retain(|id, _| now_active.contains(id));
                        page.embedded_visible.retain(|id, _| now_active.contains(id));
                        page.embedded_states.retain(|id, _| now_active.contains(id));
                        page.ui_runtime_error = None;
                        match preview {
                            Ok(preview) => {
                                page.error = None;
                                page.pending_package.set(PendingPackage { path, preview });
                            }
                            Err(error) => {
                                page.error = Some(error.clone());
                                notify = Some(error);
                            }
                        }
                    }
                    Err(error) => {
                        let page = &mut s.plugins;
                        page.busy = false;
                        page.error = Some(error.clone());
                        notify = Some(error);
                    }
                }
                if let Some(error) = notify {
                    s.notify_event("插件", error, None);
                }
                s.update_plugins(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn confirm_pending_package(&mut self, cx: &mut Context<Self>) {
        if self.plugins.busy {
            return;
        }
        if let Some(running) = self.plugins.running().map(str::to_owned) {
            let message = format!("请等待当前插件命令结束（{running}）");
            self.plugins.error = Some(message.clone());
            self.notify_event("插件", message, None);
            cx.notify();
            return;
        }
        let Some(pending) = self.plugins.pending_package.take() else {
            return;
        };
        let message = if pending.preview.current_version.is_some() {
            "离线插件已升级".to_string()
        } else {
            "离线插件已安装".to_string()
        };
        let path = pending.path;
        self.edit_plugins_with(cx, Some(message), move |host| {
            host.install_package(&path, true).map(|_| ())
        });
    }

    pub(super) fn cancel_pending_package(&mut self) {
        self.plugins.pending_package.cancel();
        self.plugins.error = None;
    }

    fn command_context(&self, id: &str, command_id: &str) -> Result<(Plugin, Command), String> {
        let plugin = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == id)
            .ok_or_else(|| "插件未启用或已移除".to_string())?;
        let command = plugin
            .commands
            .iter()
            .find(|command| command.id == command_id)
            .ok_or_else(|| "未声明的命令".to_string())?;
        Ok((plugin.clone(), command.clone()))
    }

    fn check_command_ready(&self, plugin: &Plugin, command: &Command) -> Result<(), String> {
        if self.plugins.busy {
            return Err("插件列表正在更新，请稍候".into());
        }
        if self.plugins.running_for(&plugin.id) {
            return Err("请等待当前插件命令结束".into());
        }
        if self.plugins.host.is_none() {
            return Err("本地插件尚未就绪".into());
        }
        if command.serial {
            let info = self.plugin_port_info(plugin);
            if !info.connected {
                return Err(format!(
                    "请先连接插件所选串口 {}（可在插件页选择端口并打开）",
                    info.port
                ));
            }
            if command.demo_only && info.config.port != uart::DEMO {
                return Err("该命令仅允许在模拟回环使用".into());
            }
        }
        Ok(())
    }

    fn collect_field_values(
        &self,
        plugin: &Plugin,
        command: &Command,
        cx: &Context<Self>,
    ) -> BTreeMap<String, String> {
        let mut values = BTreeMap::new();
        for field in &command.fields {
            let key = FieldKey::new(&plugin.id, &command.id, &field.id);
            let value = match self.plugins.fields.get(&key) {
                Some(state) => match &state.input {
                    Some(input) => input.read(cx).value().to_string(),
                    None => state.value.clone(),
                },
                None => field.default.clone(),
            };
            values.insert(field.id.clone(), value);
        }
        values
    }

    fn prepare_plugin_request(
        &self,
        id: &str,
        command_id: &str,
        cx: &Context<Self>,
    ) -> Result<PreparedRequest, String> {
        let (plugin, command) = self.command_context(id, command_id)?;
        self.check_command_ready(&plugin, &command)?;
        let values = if command.fields.is_empty() {
            BTreeMap::new()
        } else {
            self.collect_field_values(&plugin, &command, cx)
        };
        let legacy_hex = if !command.serial && command.fields.is_empty() {
            self.plugins.input.read(cx).value().to_string()
        } else {
            String::new()
        };
        prepare_command_request(&plugin, &command, &values, &legacy_hex)
    }

    fn apply_prepared_request(&mut self, prepared: Result<PreparedRequest, String>) {
        match prepared {
            Ok(PreparedRequest::Confirm(pending)) => {
                self.plugins.error = None;
                self.plugins.clear_plugin_output(&pending.plugin);
                self.plugins.pending_confirm = Some(pending);
            }
            Ok(PreparedRequest::Run {
                plugin,
                command,
                input,
            }) => {
                self.plugins.pending_confirm = None;
                self.run_plugin_with_input(&plugin, &command, &input);
            }
            Err(error) => {
                self.plugins.error = Some(error);
                self.plugins.output = None;
            }
        }
    }

    pub(super) fn request_plugin_command(
        &mut self,
        id: &str,
        command: &str,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.pending_confirm.is_some() {
            self.plugins.error = Some("请先确认或取消当前操作".into());
            return;
        }
        let prepared = self.prepare_plugin_request(id, command, cx);
        self.apply_prepared_request(prepared);
    }

    pub(super) fn request_plugin_command_with_window(
        &mut self,
        id: &str,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_fields_for_plugin(id, window, cx);
        self.request_plugin_command(id, command, cx);
    }

    #[allow(dead_code)]
    pub(super) fn run_plugin(&mut self, id: &str, command: &str, cx: &Context<Self>) {
        if self.plugins.pending_confirm.is_some() {
            self.plugins.error = Some("请先确认或取消当前操作".into());
            return;
        }
        let prepared = self.prepare_plugin_request(id, command, cx);
        self.apply_prepared_request(prepared);
    }

    pub(super) fn run_plugin_with_input(&mut self, id: &str, command: &str, input: &str) {
        if self.plugins.pending_confirm.is_some() {
            self.plugins.error = Some("请先确认或取消当前操作".into());
            return;
        }
        self.bind_plugins();
        let page = &mut self.plugins;
        let Some(host) = &mut page.host else {
            page.error = Some("本地插件尚未就绪".into());
            return;
        };
        page.error = None;
        page.pending_confirm = None;
        let outcome = host.invoke(id, command, input);
        match outcome {
            Ok(()) => page.clear_plugin_output(id),
            Err(error) => page.store_plugin_output(id, Err(error)),
        }
    }

    pub(super) fn confirm_plugin_command(&mut self, _cx: &mut Context<Self>) {
        let Some(pending) = self.plugins.pending_confirm.take() else {
            return;
        };
        let ready = self
            .command_context(&pending.plugin, &pending.command)
            .and_then(|(plugin, command)| self.check_command_ready(&plugin, &command));
        if let Err(error) = ready {
            self.plugins.error = Some(error);
            return;
        }
        self.run_plugin_with_input(&pending.plugin, &pending.command, &pending.input);
    }

    pub(super) fn cancel_plugin_command(&mut self) {
        self.plugins.pending_confirm = None;
    }

    pub(super) fn set_plugin_field_path(
        &mut self,
        plugin: &str,
        command: &str,
        field: &str,
        path: &str,
    ) {
        let key = FieldKey::new(plugin, command, field);
        if let Some(state) = self.plugins.fields.get_mut(&key) {
            state.value = path.to_owned();
            return;
        }
        let spec = self
            .plugins
            .entries
            .iter()
            .find(|entry| entry.id == plugin)
            .and_then(|entry| entry.commands.iter().find(|item| item.id == command))
            .and_then(|item| item.fields.iter().find(|item| item.id == field))
            .cloned();
        if let Some(spec) = spec {
            self.plugins.fields.insert(
                key,
                FieldState {
                    value: path.to_owned(),
                    default: spec.default,
                    kind: spec.kind,
                    input: None,
                },
            );
        }
    }

    #[allow(dead_code)]
    pub(super) fn set_plugin_field_value(
        &mut self,
        plugin: &str,
        command: &str,
        field: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_fields_for_plugin(plugin, window, cx);
        let key = FieldKey::new(plugin, command, field);
        let input = self
            .plugins
            .fields
            .get(&key)
            .and_then(|state| state.input.clone());
        if let Some(input) = input {
            input.update(cx, |input, cx| {
                input.set_value(value.to_owned(), window, cx);
            });
        }
        if let Some(state) = self.plugins.fields.get_mut(&key) {
            state.value = value.to_owned();
        }
    }

    pub(super) fn ensure_fields_for_plugin(
        &mut self,
        plugin_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self
            .plugins
            .entries
            .iter()
            .find(|plugin| plugin.enabled && plugin.id == plugin_id)
            .cloned()
        else {
            return;
        };
        let mut specs: Vec<(FieldKey, Field)> = Vec::new();
        for command in &plugin.commands {
            for field in &command.fields {
                specs.push((
                    FieldKey::new(&plugin.id, &command.id, &field.id),
                    field.clone(),
                ));
            }
        }
        for (key, field) in specs {
            let reset = match self.plugins.fields.get(&key) {
                Some(state) => state.kind != field.kind || state.default != field.default,
                None => true,
            };
            if reset {
                self.plugins.fields.insert(
                    key.clone(),
                    FieldState {
                        value: field.default.clone(),
                        default: field.default.clone(),
                        kind: field.kind,
                        input: None,
                    },
                );
            }
            let needs_input = matches!(field.kind, FieldKind::Text | FieldKind::Hex)
                && self
                    .plugins
                    .fields
                    .get(&key)
                    .is_some_and(|state| state.input.is_none());
            if needs_input {
                let current = self
                    .plugins
                    .fields
                    .get(&key)
                    .map(|state| state.value.clone())
                    .unwrap_or_else(|| field.default.clone());
                let placeholder = if field.placeholder.trim().is_empty() {
                    field.default.clone()
                } else {
                    field.placeholder.clone()
                };
                let initial = current.clone();
                let entity = cx.new(|cx| {
                    let mut input = InputState::new(window, cx).placeholder(placeholder);
                    if !initial.is_empty() {
                        input.set_value(initial, window, cx);
                    }
                    input
                });
                let key_clone = key.clone();
                cx.subscribe(&entity, move |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().to_string();
                        if let Some(state) = this.plugins.fields.get_mut(&key_clone) {
                            state.value = value;
                        }
                    }
                })
                .detach();
                if let Some(state) = self.plugins.fields.get_mut(&key) {
                    state.input = Some(entity);
                }
            }
        }
    }

    pub(super) fn plugin_page(&self, cx: &Context<Self>) -> Div {
        let page = &self.plugins;
        let running_ids: Vec<String> = page
            .entries
            .iter()
            .filter(|plugin| page.running_for(&plugin.id))
            .map(|plugin| plugin.id.clone())
            .collect();
        let any_running = page.running().is_some();
        let enabled = page.entries.iter().filter(|p| p.enabled).count();
        let header = row()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child("本地插件"),
            )
            .child(muted(format!("已启用 {enabled} / {}", page.entries.len())))
            .child(div().flex_1())
            .when(page.busy, |d| d.child(muted("正在更新…")))
            .when(!page.busy && page.host.is_none(), |d| {
                d.child(Self::button(
                    cx,
                    "retry-plugins",
                    "重试",
                    true,
                    |s, _, cx| s.open_plugins(cx),
                ))
            })
            .when(page.host.is_some() && !any_running, |d| {
                d.child(Self::button(
                    cx,
                    "import-package",
                    "＋  安装签名包",
                    true,
                    |s, _, cx| s.import_package(cx),
                ))
            });
        let trust = col().gap_1().p_3().rounded_md().bg(rgb(0x26231d))
            .child(div().text_color(rgb(0xf1c27d)).child("仅启用来源可信的插件。原生进程拥有当前用户的系统权限，未在沙箱中运行。"))
            .child(muted("启用后不会自动订阅。开始观察会共享当前连接的原始收发数据。标有“发送”的命令会向当前设备写入数据。"));
        let pane = col()
            .flex_1()
            .min_w_0()
            .p_6()
            .gap_3()
            .child(header)
            .child(trust)
            .when_some(page.error.clone(), |d, error| {
                d.child(feedback("plugin-error", Err(error)))
            })
            .children(running_ids.into_iter().enumerate().map(|(index, run_id)| {
                let cancel_id = run_id.clone();
                row()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(muted(format!("插件运行中…  {run_id}")))
                    .child(div().flex_1())
                    .child(Self::button(
                        cx,
                        ("cancel-plugin", index),
                        "取消运行",
                        false,
                        move |s, _, _| {
                            s.plugins.cancel_running_for(&cancel_id);
                        },
                    ))
            }));
        let pane = pane.when_some(page.pending_package.get(), |d, pending| {
            d.child(self.pending_package_panel(pending, cx))
        });
        if page.entries.is_empty() {
            return pane.when(page.host.is_some(), |d| {
                d.child(
                    col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(
                            svg()
                                .data(include_bytes!("../assets/plugins.svg").as_slice())
                                .size(px(36.))
                                .text_color(rgb(GREEN)),
                        )
                        .child("还没有本地插件")
                        .child(muted(
                            "选择 .rcom-plugin 签名包。新安装的插件默认禁用，不会自动执行。",
                        )),
                )
            });
        }
        pane.child(
            div()
                .id("plugin-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(
                    page.entries
                        .iter()
                        .enumerate()
                        .map(|(i, plugin)| self.plugin_card(i, plugin, cx)),
                ),
        )
        .child(muted("移除仅取消登记，保留本地文件。"))
    }

    fn pending_package_panel(&self, pending: &PendingPackage, cx: &Context<Self>) -> Div {
        let preview = &pending.preview;
        let can_confirm =
            !self.plugins.busy && self.plugins.running().is_none() && self.plugins.host.is_some();
        let labels = pending.permission_labels().join("  ·  ");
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
                            .child("离线插件包确认"),
                    )
                    .child(muted(pending.version_summary())),
            )
            .when_some(preview.update_url.as_ref(), |d, url| {
                d.child(muted(format!("启用后检查更新 · {url}")))
            })
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .child(format!("{}（{}）", preview.name, preview.id)),
            )
            .child(muted(format!(
                "版本  v{}    ·    平台  {}    ·    签名  已通过 Ed25519 校验",
                preview.version, preview.platform
            )))
            .child(
                div()
                    .text_size(px(11.))
                    .font_family("Consolas")
                    .text_color(rgb(DIM))
                    .whitespace_normal()
                    .child(format!("发布者指纹  {}", preview.publisher_fingerprint)),
            )
            .child(muted(format!("权限  {labels}")));
        if preview.current_version.is_some() {
            let changes = pending.change_lines();
            if changes.is_empty() {
                card = card.child(muted("权限与命令未变更。"));
            } else {
                card = card.child(
                    div()
                        .text_color(rgb(0xf1c27d))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("权限已变更，需要确认："),
                );
                for line in changes {
                    card = card.child(
                        div()
                            .text_color(rgb(0xf1c27d))
                            .text_size(px(12.))
                            .child(line),
                    );
                }
            }
        } else {
            card = card.child(muted("新安装插件默认保持禁用，启用前不会运行。"));
        }
        card.child(
            row()
                .gap_2()
                .child(Self::button(
                    cx,
                    "cancel-package",
                    "取消",
                    false,
                    |s, _, cx| {
                        s.cancel_pending_package();
                        cx.notify();
                    },
                ))
                .child(
                    Self::segment(
                        cx,
                        "confirm-package",
                        pending.confirm_label(),
                        true,
                        can_confirm,
                        |s, _, cx| s.confirm_pending_package(cx),
                    )
                    .h(px(30.))
                    .px_3(),
                ),
        )
    }

    fn plugin_card(&self, i: usize, plugin: &Plugin, cx: &Context<Self>) -> Div {
        let page = &self.plugins;
        let enabled = plugin.enabled;
        let id = plugin.id.clone();
        let remove_id = id.clone();
        let open_id = id.clone();
        let open_extension_id = id.clone();
        let open_extension = enabled
            && plugin.tab.is_none()
            && plugin
                .serial_extensions
                .as_ref()
                .is_some_and(|ext| ext.valid())
            && self.extension_visible(plugin);
        let rollback_id_base = id.clone();
        let rollback_target = page
            .host
            .as_ref()
            .and_then(|host| host.rollback_version(&plugin.id));
        let editable = !page.busy && (page.running().is_none() || page.running_for(&plugin.id));
        let mut header = row()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .truncate()
                    .child(plugin.name.clone()),
            )
            .child(muted(format!("v{}", plugin.version)))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(if enabled { GREEN } else { DIM }))
                    .child(if enabled { "已启用" } else { "已禁用" }),
            )
            .child(div().flex_1());
        if let Some(rel) = self.updates.plugin_release(&plugin.id) {
            let pid = plugin.id.clone();
            let downloading = self.updates.plugin_downloading(&pid);
            let label = if downloading {
                "下载中…".to_string()
            } else {
                format!("更新至 v{}", rel.version)
            };
            header = header.child(Self::segment(
                cx,
                ("plugin-row-update", i),
                label,
                true,
                !downloading && editable,
                move |s, _, cx| s.download_plugin_update(pid.clone(), cx),
            ));
        }
        if enabled && plugin.tab.is_some() {
            header = header.child(Self::segment(
                cx,
                ("open-tool", i),
                "打开工具页",
                false,
                !page.busy,
                move |s, _, cx| s.navigate(Page::Plugin(open_id.clone()), cx),
            ));
        } else if open_extension {
            header = header.child(Self::segment(
                cx,
                ("open-extension", i),
                "打开扩展页",
                false,
                !page.busy,
                move |s, _, cx| {
                    s.select_extension_tab(&open_extension_id);
                    if s.page != Page::Terminal {
                        s.navigate(Page::Terminal, cx);
                    }
                    s.auto_open_extensions();
                    cx.notify();
                },
            ));
        }
        let blocked = page
            .host
            .as_ref()
            .is_some_and(|host| host.requires_signed_package(&id));
        if !blocked {
            header = header.child(Self::segment(
                cx,
                ("enable-plugin", i),
                if enabled { "禁用" } else { "信任并启用" },
                !enabled,
                editable,
                move |s, _, cx| {
                    let id = id.clone();
                    s.edit_plugins(cx, move |host| host.set_enabled(&id, !enabled));
                },
            ));
        }
        if let Some(target) = rollback_target {
            let rollback_id = rollback_id_base;
            let current_version = plugin.version.clone();
            header = header.child(Self::segment(
                cx,
                ("rollback-plugin", i),
                format!("回滚至 v{target}"),
                false,
                editable,
                move |s, _, cx| {
                    let id = rollback_id.clone();
                    let current = current_version.clone();
                    let target = target.clone();
                    s.edit_plugins_with(
                        cx,
                        Some(format!("插件已回滚 v{current} → v{target}")),
                        move |host| host.rollback(&id).map(|_| ()),
                    );
                },
            ));
        }
        header = header.child(Self::segment(
            cx,
            ("remove-plugin", i),
            "移除",
            false,
            editable,
            move |s, _, cx| {
                let id = remove_id.clone();
                s.edit_plugins(cx, move |host| host.remove(&id));
            },
        ));
        col()
            .gap_2()
            .p_4()
            .mb_3()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(header)
            .when(blocked, |card| {
                card.child(muted(
                    "此登记无法验证为受管插件，已禁用。请安装同 ID 的签名包替换，原文件会保留。",
                ))
            })
            .child(muted(format!(
                "{}    ·    来源  {}",
                plugin.id, plugin.source
            )))
            .child(muted(format!(
                "权限  {}",
                permission_labels(plugin).join("  ·  ")
            )))
    }
}

fn feedback(id: &'static str, result: Result<String, String>) -> impl IntoElement {
    let (color, text) = match result {
        Ok(value) => (BLUE, format!("结果   {value}")),
        Err(error) => (0xff938b, format!("错误   {error}")),
    };
    div()
        .id(id)
        .max_h(px(120.))
        .overflow_y_scroll()
        .rounded_md()
        .p_3()
        .bg(rgb(BG))
        .text_color(rgb(color))
        .child(text)
}
