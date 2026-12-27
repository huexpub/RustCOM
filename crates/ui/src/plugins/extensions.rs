//! Plugin-described serial extensions rendered by the host.
//!
//! The host owns activation, tab selection, drafts, validation feedback,
//! asynchronous preview/execute lifecycles and display. Plugins own page
//! descriptions, protocol framing, validation and execution semantics.
use super::*;
use gpui::ScrollHandle;
use rustcom_plugin_host::{
    ExtensionOutcome, SERIAL_EXTENSION_INPUT_VERSION, SerialExecuteResult, SerialExtensionInput,
    SerialExtensionKind, SerialExtensions, SerialFieldKind, SerialPage, SerialPreviewResult,
    SerialQuickAction, SerialRequestAction, SerialRequestField, SerialRequestTable,
    SerialRequestTemplate, SerialTableRowUpdate,
};
use std::time::{Duration, Instant};

const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(180);

/// Left navigation tabs are optional; extension-only plugins use their page title
/// instead, falling back to the manifest name until `describe` finishes.
fn extension_tab_label(plugin: &Plugin, page: Option<&PageState>) -> String {
    if let Some(tab) = plugin.tab.as_deref() {
        return tab.to_owned();
    }
    if let Some(name) = plugin.short_name.as_deref() {
        return name.to_owned();
    }
    if let Some(PageState::Ready(page)) = page {
        if !page.title.trim().is_empty() {
            return page.title.clone();
        }
    }
    plugin.name.clone()
}

// Preferred widths, not minimums. GPUI wraps against the actual card content
// box, then distributes spare space among the items on each line.
const QUICK_WIDTH: f32 = 124.;

fn field_width(kind: SerialFieldKind) -> f32 {
    match kind {
        SerialFieldKind::Select | SerialFieldKind::Text => 204.,
        SerialFieldKind::Bytes | SerialFieldKind::File | SerialFieldKind::Folder => 300.,
        _ => 112.,
    }
}

fn quick_icon(name: Option<&str>) -> String {
    let name = match name {
        Some("grid") => "layout-grid",
        Some(name) => name,
        None => "zap",
    };
    let path = format!("icons/{name}.svg");
    if matches!(
        gpui::AssetSource::load(&crate::AppAssets, &path),
        Ok(Some(_))
    ) {
        path
    } else {
        "icons/zap.svg".into()
    }
}

fn request_card_key(request: &SerialRequestTemplate) -> String {
    request.card.clone().unwrap_or_default()
}

/// Find a request-level action, nested table action, or per-row action by id.
fn find_request_action(
    request: &SerialRequestTemplate,
    action_id: &str,
) -> Option<SerialRequestAction> {
    request
        .actions
        .iter()
        .chain(request.table.iter().flat_map(|table| table.actions.iter()))
        .chain(
            request
                .table
                .iter()
                .flat_map(|table| table.rows.iter().flat_map(|row| row.actions.iter())),
        )
        .find(|action| action.id == action_id)
        .cloned()
}

/// Apply optional execute-result table patches so row-only changes (for
/// example toggling a rule) update the visible page without re-describing it.
fn apply_table_updates(page: &mut SerialPage, updates: &[SerialTableRowUpdate]) -> bool {
    let mut changed = false;
    for update in updates {
        for request in &mut page.requests {
            if request.id != update.request {
                continue;
            }
            let Some(table) = request.table.as_mut() else {
                continue;
            };
            for row in &mut table.rows {
                if row.id != update.row {
                    continue;
                }
                if let Some(disabled) = update.disabled
                    && row.disabled != disabled
                {
                    row.disabled = disabled;
                    changed = true;
                }
                if !update.cells.is_empty()
                    && update.cells.len() == row.cells.len()
                    && row.cells != update.cells
                {
                    row.cells = update.cells.clone();
                    changed = true;
                }
                for state in &update.actions {
                    for action in &mut row.actions {
                        if action.id == state.id && action.selected != state.selected {
                            action.selected = state.selected;
                            changed = true;
                        }
                    }
                }
            }
        }
    }
    changed
}

/// Group requests by optional card title in first-declaration order. Pages
/// without card titles keep the original single-card tabbed layout.
fn request_groups(page: &SerialPage) -> Vec<(Option<String>, Vec<&SerialRequestTemplate>)> {
    let mut groups: Vec<(Option<String>, Vec<&SerialRequestTemplate>)> = Vec::new();
    for request in &page.requests {
        let title = request.card.clone();
        if let Some((_, items)) = groups.iter_mut().find(|(existing, _)| *existing == title) {
            items.push(request);
        } else {
            groups.push((title, vec![request]));
        }
    }
    groups
}

fn selected_request_templates(
    page: &SerialPage,
    selected: &BTreeMap<String, String>,
) -> Vec<SerialRequestTemplate> {
    page.requests
        .iter()
        .filter_map(|request| {
            let key = request_card_key(request);
            let chosen = selected
                .get(&key)
                .map(String::as_str)
                .unwrap_or_else(|| {
                    page.requests
                        .iter()
                        .find(|other| request_card_key(other) == key)
                        .map(|other| other.id.as_str())
                        .unwrap_or("")
                });
            (chosen == request.id).then(|| request.clone())
        })
        .collect()
}

#[derive(Default)]
enum PageState {
    #[default]
    Unloaded,
    Loading {
        token: u64,
    },
    Ready(SerialPage),
    Failed {
        error: String,
    },
}

struct PreviewInflight {
    token: u64,
    revision: u64,
}

struct RequestDraft {
    values: BTreeMap<String, String>,
    inputs: BTreeMap<String, Entity<InputState>>,
    revision: u64,
    preview_due: Option<Instant>,
    preview_inflight: Option<PreviewInflight>,
    preview_result: Option<SerialPreviewResult>,
    preview_error: Option<String>,
}

impl RequestDraft {
    fn new(request: &SerialRequestTemplate) -> Self {
        Self {
            values: request.initial_values(),
            inputs: BTreeMap::new(),
            revision: 0,
            preview_due: None,
            preview_inflight: None,
            preview_result: None,
            preview_error: None,
        }
    }

    fn schedule_preview(&mut self, now: Instant, immediate: bool) {
        if immediate {
            self.preview_due = Some(now + PREVIEW_DEBOUNCE);
        } else {
            self.preview_due = Some(now);
        }
    }
}

struct ExecuteRunning {
    reload_page: bool,
    dialog: Option<String>,
    token: u64,
    generation: u64,
    label: String,
}

#[derive(Clone)]
struct PendingExtension {
    label: String,
    confirm: String,
    input: SerialExtensionInput,
    reload_page: bool,
    dialog: Option<String>,
}

#[derive(Default)]
struct ObserverState {
    // Attempt once per terminal session. A failed worker must not respawn every tick.
    generation: Option<u64>,
    error: Option<String>,
    panel: Option<rustcom_plugin_host::Panel>,
}

#[derive(Default)]
struct PluginExtState {
    observer: ObserverState,
    page: PageState,
    scroll: ScrollHandle,
    selected_requests: BTreeMap<String, String>,
    drafts: BTreeMap<String, RequestDraft>,
    open_select: Option<(String, String)>,
    open_dialog: Option<String>,
    execute: Option<ExecuteRunning>,
    outcome: Option<Result<SerialExecuteResult, String>>,
    pending_confirm: Option<PendingExtension>,
    message: Option<String>,
    /// Observer extensions refresh page data in place after a successful
    /// reload action without showing the full-page loading card.
    refresh_requested: bool,
    refresh_token: Option<u64>,
}

impl PluginExtState {
    fn owns_job(&self) -> bool {
        matches!(self.page, PageState::Loading { .. })
            || self.execute.is_some()
            || self.refresh_token.is_some()
            || self
                .drafts
                .values()
                .any(|draft| draft.preview_inflight.is_some())
    }
}

#[derive(Default)]
pub(super) struct Extensions {
    pub(super) active: BTreeSet<String>,
    pub(super) detected: BTreeSet<String>,
    pub(super) selected: Option<String>,
    states: BTreeMap<String, PluginExtState>,
    next_token: u64,
    pub(super) message: Option<String>,
}

impl Extensions {
    pub(super) fn is_active(&self, id: &str) -> bool {
        self.active.contains(id)
    }

    fn allocate_token(&mut self) -> u64 {
        self.next_token = self.next_token.wrapping_add(1).max(1);
        self.next_token
    }

    fn state(&self, id: &str) -> Option<&PluginExtState> {
        self.states.get(id)
    }

    fn state_mut(&mut self, id: &str) -> &mut PluginExtState {
        self.states.entry(id.to_owned()).or_default()
    }

    fn initialize_page(&mut self, plugin: &str, page: SerialPage, has_preview: bool) {
        let now = Instant::now();
        let state = self.state_mut(plugin);
        let mut selected_requests = BTreeMap::new();
        for request in &page.requests {
            let key = request_card_key(request);
            if selected_requests.contains_key(&key) {
                continue;
            }
            let chosen = state
                .selected_requests
                .get(&key)
                .filter(|id| {
                    page.requests.iter().any(|other| {
                        request_card_key(other) == key && &other.id == *id
                    })
                })
                .cloned()
                .unwrap_or_else(|| request.id.clone());
            selected_requests.insert(key, chosen);
        }
        state.selected_requests = selected_requests;
        state.open_dialog = state
            .open_dialog
            .take()
            .filter(|id| page.dialogs.iter().any(|dialog| &dialog.id == id));
        state.drafts = page
            .requests
            .iter()
            .chain(page.dialogs.iter())
            .map(|request| (request.id.clone(), RequestDraft::new(request)))
            .collect();
        if has_preview {
            let selected = selected_request_templates(&page, &state.selected_requests);
            for request in selected {
                if request.preview
                    && let Some(draft) = state.drafts.get_mut(&request.id)
                {
                    draft.schedule_preview(now, false);
                }
            }
        }
        state.open_select = None;
        state.execute = None;
        // Preserve the successful offline result while loading fresh rule defaults.
        state.pending_confirm = None;
        state.message = None;
        state.refresh_requested = false;
        state.refresh_token = None;
        state.page = PageState::Ready(page);
    }

    /// Replace page data after a successful observer action while keeping the
    /// existing page on screen, preserving input drafts, scroll position and
    /// the latest outcome card instead of flashing a full-page loading state.
    fn apply_quiet_page(&mut self, plugin: &str, page: SerialPage, has_preview: bool) {
        let now = Instant::now();
        let Some(state) = self.states.get_mut(plugin) else {
            return;
        };
        let mut old_drafts = std::mem::take(&mut state.drafts);
        let mut drafts = BTreeMap::new();
        for request in page.requests.iter().chain(page.dialogs.iter()) {
            let mut draft = old_drafts
                .remove(&request.id)
                .unwrap_or_else(|| RequestDraft::new(request));
            let allowed: BTreeSet<&str> = request
                .fields
                .iter()
                .map(|field| field.id.as_str())
                .collect();
            for field in &request.fields {
                draft
                    .values
                    .entry(field.id.clone())
                    .or_insert_with(|| field.default_value());
            }
            draft.values.retain(|key, _| allowed.contains(key.as_str()));
            draft.inputs.retain(|key, _| allowed.contains(key.as_str()));
            drafts.insert(request.id.clone(), draft);
        }
        state.drafts = drafts;
        let mut selected_requests = BTreeMap::new();
        for request in &page.requests {
            let key = request_card_key(request);
            if selected_requests.contains_key(&key) {
                continue;
            }
            let chosen = state
                .selected_requests
                .get(&key)
                .filter(|id| {
                    page.requests.iter().any(|other| {
                        request_card_key(other) == key && &other.id == *id
                    })
                })
                .cloned()
                .unwrap_or_else(|| request.id.clone());
            selected_requests.insert(key, chosen);
        }
        state.selected_requests = selected_requests;
        state.open_select = None;
        state.open_dialog = state
            .open_dialog
            .take()
            .filter(|id| page.dialogs.iter().any(|dialog| &dialog.id == id));
        state.refresh_requested = false;
        state.refresh_token = None;
        if has_preview {
            let selected = selected_request_templates(&page, &state.selected_requests);
            for request in selected {
                if request.preview
                    && let Some(draft) = state.drafts.get_mut(&request.id)
                    && draft.preview_result.is_none()
                    && draft.preview_inflight.is_none()
                    && draft.preview_due.is_none()
                {
                    draft.schedule_preview(now, false);
                }
            }
        }
        state.page = PageState::Ready(page);
    }
}

impl PluginPage {
    fn extension_plugins(&self) -> impl Iterator<Item = (&Plugin, &SerialExtensions)> {
        self.entries
            .iter()
            .filter(|plugin| plugin.enabled)
            .filter_map(|plugin| Some((plugin, plugin.serial_extensions.as_ref()?)))
    }
}

impl Desktop {
    /// Serial-page extensions belong to the port currently shown on the serial page.
    /// A plugin pinned to a different port exposes its operations in its own tab instead.
    pub(super) fn extension_visible(&self, plugin: &Plugin) -> bool {
        let terminal = self
            .terminal_port
            .as_deref()
            .unwrap_or(self.config.port.as_str());
        ports::same_port(&self.plugin_port_info(plugin).port, terminal)
    }

    fn extension_available(&self, id: &str) -> bool {
        self.plugins.extension_plugins().any(|(plugin, ext)| {
            plugin.id == id && self.extension_visible(plugin) && ext.valid()
        })
    }

    pub(crate) fn has_extensions(&self) -> bool {
        self.plugins
            .extension_plugins()
            .any(|(plugin, ext)| self.extension_visible(plugin) && ext.valid())
    }

    pub(crate) fn reset_extensions(&mut self) {
        let owned: Vec<String> = self
            .plugins
            .extensions
            .states
            .iter()
            .filter(|(_, state)| state.owns_job())
            .map(|(id, _)| id.clone())
            .collect();
        let active: Vec<String> = self.plugins.extensions.active.iter().cloned().collect();
        if let Some(host) = self.plugins.host.as_mut() {
            for id in owned {
                host.cancel_plugin(&id);
            }
            for id in active {
                let _ = host.set_serial_grant(&id, false);
            }
        }
        self.plugins.extensions = Extensions::default();
        self.plugins.decodes.clear();
    }

    /// Reset connection-scoped extension results after a plugin's serial binding
    /// changes. Page descriptors and form drafts survive; previews and execution
    /// outcomes are regenerated for the new session.
    pub(crate) fn reset_extensions_for(&mut self, plugin: &str) {
        if self.observer_extension(plugin) {
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                state.observer = ObserverState::default();
            }
            self.plugins.decodes.remove_plugin(plugin);
            return;
        }
        if self
            .plugins
            .extensions
            .state(plugin)
            .is_some_and(PluginExtState::owns_job)
            && let Some(host) = self.plugins.host.as_mut()
        {
            host.cancel_plugin(plugin);
        }
        let now = Instant::now();
        if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
            state.open_dialog = None;
            state.execute = None;
            state.pending_confirm = None;
            state.outcome = None;
            state.message = None;
            state.refresh_requested = false;
            state.refresh_token = None;
            let selected: BTreeSet<String> = state.selected_requests.values().cloned().collect();
            let page_ready = matches!(state.page, PageState::Ready(_));
            for (request_id, draft) in &mut state.drafts {
                draft.preview_inflight = None;
                draft.preview_result = None;
                draft.preview_error = None;
                draft.preview_due = (page_ready && selected.contains(request_id)).then_some(now);
            }
        }
        self.plugins.decodes.remove_plugin(plugin);
    }

    fn clear_extension_plugin(&mut self, plugin: &str) {
        let owned = self
            .plugins
            .extensions
            .state(plugin)
            .is_some_and(PluginExtState::owns_job);
        if owned && let Some(host) = self.plugins.host.as_mut() {
            host.cancel_plugin(plugin);
        }
        self.plugins.extensions.states.remove(plugin);
        self.plugins.decodes.remove_plugin(plugin);
    }

    fn observer_extension(&self, id: &str) -> bool {
        self.plugins.extension_plugins().any(|(plugin, ext)| plugin.id == id && ext.observe)
    }

    fn extension_generation(&self, plugin: &str) -> Option<u64> {
        if self.observer_extension(plugin) {
            // Offline invocations use a stable correlation value across reconnects.
            return Some(0);
        }
        self.plugin_access_for(plugin)
            .filter(|access| access.connected())
            .map(|access| access.generation())
    }

    fn extension_preview_available(&self, plugin: &str) -> bool {
        self.plugins
            .entries
            .iter()
            .find(|entry| entry.enabled && entry.id == plugin)
            .and_then(|entry| entry.serial_extensions.as_ref())
            .is_some_and(|ext| ext.preview.is_some())
    }

    fn sanitize_extension_selection(&mut self) -> bool {
        let available: Vec<String> = self
            .plugins
            .extension_plugins()
            .filter(|(plugin, ext)| self.extension_visible(plugin) && ext.valid())
            .map(|(plugin, _)| plugin.id.clone())
            .collect();
        let previous = self.plugins.extensions.selected.clone();
        let next = previous
            .clone()
            .filter(|id| available.iter().any(|item| item == id))
            .or_else(|| available.first().cloned());
        if next != previous {
            self.plugins.extensions.selected = next;
            true
        } else {
            false
        }
    }

    /// Toggle one extension's activation. Selecting a tab and activating a plugin
    /// are independent states: inactive tabs remain browsable and activation can
    /// be changed from either the tab status dot or the detail header.
    fn toggle_extension(&mut self, id: &str) -> bool {
        if self.plugins.busy || !self.extension_available(id) {
            return false;
        }
        self.plugins.extensions.message = None;
        let active = if self.plugins.extensions.active.remove(id) {
            self.clear_extension_plugin(id);
            if let Some(host) = self.plugins.host.as_mut() {
                let _ = host.set_serial_grant(id, false);
            }
            false
        } else {
            self.plugins.extensions.active.insert(id.to_owned());
            self.plugins.extensions.state_mut(id);
            if let Some(host) = self.plugins.host.as_mut()
                && let Err(error) = host.set_serial_grant(id, true)
            {
                self.plugins.extensions.message = Some(error);
            }
            self.request_decode_for_open_rows();
            true
        };
        self.drive_extensions();
        active
    }

    pub(super) fn select_extension_tab(&mut self, id: &str) {
        if self.extension_available(id) {
            self.plugins.extensions.selected = Some(id.to_owned());
        }
    }

    fn select_extension_request(&mut self, plugin: &str, request_id: &str) {
        let has_preview = self.extension_preview_available(plugin);
        let now = Instant::now();
        let Some(state) = self.plugins.extensions.states.get_mut(plugin) else {
            return;
        };
        let Some(page) = (match &state.page {
            PageState::Ready(page) => Some(page.clone()),
            _ => None,
        }) else {
            return;
        };
        let Some(request) = page
            .requests
            .iter()
            .find(|request| request.id == request_id)
            .cloned()
        else {
            return;
        };
        state
            .selected_requests
            .insert(request_card_key(&request), request_id.to_owned());
        state.open_select = None;
        if has_preview
            && request.preview
            && let Some(draft) = state.drafts.get_mut(request_id)
            && draft.preview_result.is_none()
            && draft.preview_inflight.is_none()
        {
            draft.schedule_preview(now, false);
        }
    }

    fn retry_extension_page(&mut self, plugin: &str) {
        if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
            state.page = PageState::Unloaded;
            state.message = None;
            state.refresh_requested = false;
            state.refresh_token = None;
        }
        self.drive_extensions();
    }

    fn extension_value_changed(
        &mut self,
        plugin: &str,
        request_id: &str,
        field_id: &str,
        value: String,
    ) -> bool {
        let now = Instant::now();
        let Some(state) = self.plugins.extensions.states.get_mut(plugin) else {
            return false;
        };
        let dialog_open = state.open_dialog.as_deref() == Some(request_id);
        if dialog_open {
            if matches!(state.outcome.as_ref(), Some(Err(_))) {
                state.outcome = None;
            }
            state.message = None;
        }
        let Some(draft) = state.drafts.get_mut(request_id) else {
            return false;
        };
        if draft.values.get(field_id) == Some(&value) {
            return false;
        }
        draft.values.insert(field_id.to_owned(), value);
        draft.revision = draft.revision.wrapping_add(1).max(1);
        draft.preview_result = None;
        draft.preview_error = None;
        if !dialog_open {
            draft.schedule_preview(now, true);
        }
        true
    }

    fn set_extension_option(
        &mut self,
        plugin: &str,
        request_id: &str,
        field_id: &str,
        value: String,
    ) {
        if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
            state.open_select = None;
        }
        self.extension_value_changed(plugin, request_id, field_id, value);
    }

    fn toggle_extension_bool(&mut self, plugin: &str, request_id: &str, field_id: &str) {
        let current = self
            .plugins
            .extensions
            .states
            .get(plugin)
            .and_then(|state| state.drafts.get(request_id))
            .and_then(|draft| draft.values.get(field_id))
            .is_some_and(|value| value == "true");
        self.extension_value_changed(
            plugin,
            request_id,
            field_id,
            (!current).to_string(),
        );
    }

    fn request_input(request: &SerialRequestTemplate, draft: &RequestDraft) -> SerialExtensionInput {
        Self::request_input_with_action(request, draft, None)
    }

    fn request_input_with_action(
        request: &SerialRequestTemplate,
        draft: &RequestDraft,
        action: Option<String>,
    ) -> SerialExtensionInput {
        let values = request
            .visible_fields(&draft.values)
            .map(|field| {
                (
                    field.id.clone(),
                    draft
                        .values
                        .get(&field.id)
                        .cloned()
                        .unwrap_or_else(|| field.default_value()),
                )
            })
            .collect();
        SerialExtensionInput {
            version: SERIAL_EXTENSION_INPUT_VERSION,
            kind: SerialExtensionKind::Request,
            id: request.id.clone(),
            action,
            values,
        }
    }

    fn quick_input(action: &SerialQuickAction) -> SerialExtensionInput {
        SerialExtensionInput {
            version: SERIAL_EXTENSION_INPUT_VERSION,
            kind: SerialExtensionKind::Quick,
            id: action.id.clone(),
            action: None,
            values: BTreeMap::new(),
        }
    }

    fn request_extension_quick(&mut self, plugin: &str, action_id: &str) {
        let Some(state) = self.plugins.extensions.states.get(plugin) else {
            return;
        };
        let Some(action) = (match &state.page {
            PageState::Ready(page) => page
                .quick_actions
                .iter()
                .find(|action| action.id == action_id)
                .cloned(),
            _ => None,
        }) else {
            return;
        };
        let input = Self::quick_input(&action);
        if let Some(confirm) = action.confirm.clone() {
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                state.message = None;
                state.pending_confirm = Some(PendingExtension {
                    label: action.label,
                    confirm,
                    input,
                    reload_page: false,
                    dialog: None,
                });
            }
        } else {
            self.start_extension_execute(plugin, input, action.label, false, None);
        }
    }

    fn request_extension_action(&mut self, plugin: &str, request_id: &str, action_id: &str) {
        let Some((page, request_id, action)) = self
            .plugins
            .extensions
            .states
            .get(plugin)
            .and_then(|state| match &state.page {
                PageState::Ready(page) => {
                    let request_id = request_id.to_owned();
                    let action = page
                        .requests
                        .iter()
                        .find(|request| request.id == request_id)
                        .and_then(|request| find_request_action(request, action_id));
                    Some((page.clone(), request_id, action?))
                }
                _ => None,
            })
        else {
            return;
        };
        if let Some(dialog_id) = action.dialog.clone() {
            let Some(dialog) = page
                .dialogs
                .iter()
                .find(|dialog| dialog.id == dialog_id)
                .cloned()
            else {
                return;
            };
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                if matches!(state.outcome.as_ref(), Some(Err(_))) {
                    state.outcome = None;
                }
                state.pending_confirm = None;
                state.message = None;
                state.open_select = None;
                state.drafts.insert(dialog.id.clone(), RequestDraft::new(&dialog));
                state.open_dialog = Some(dialog.id);
            }
            return;
        }
        let Some(request) = page
            .requests
            .iter()
            .find(|request| request.id == request_id)
            .cloned()
        else {
            return;
        };
        let Some(input) = self
            .plugins
            .extensions
            .states
            .get(plugin)
            .and_then(|state| state.drafts.get(&request.id))
            .map(|draft| {
                Self::request_input_with_action(&request, draft, Some(action.id.clone()))
            })
        else {
            return;
        };
        if let Some(confirm_text) = action.confirm.clone() {
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                state.message = None;
                state.pending_confirm = Some(PendingExtension {
                    label: action.label,
                    confirm: confirm_text,
                    input,
                    reload_page: action.reload,
                    dialog: None,
                });
            }
        } else {
            self.start_extension_execute(plugin, input, action.label, action.reload, None);
        }
    }

    fn request_extension_dialog_submit(&mut self, plugin: &str, dialog_id: &str) {
        let Some((dialog, input)) = self
            .plugins
            .extensions
            .states
            .get(plugin)
            .and_then(|state| match &state.page {
                PageState::Ready(page) => {
                    let dialog = page
                        .dialogs
                        .iter()
                        .find(|dialog| dialog.id == dialog_id)
                        .cloned()?;
                    let draft = state.drafts.get(dialog_id)?;
                    Some((dialog.clone(), Self::request_input(&dialog, draft)))
                }
                _ => None,
            })
        else {
            return;
        };
        self.start_extension_execute(
            plugin,
            input,
            dialog.label,
            true,
            Some(dialog.id),
        );
    }

    fn cancel_extension_dialog(&mut self, plugin: &str) {
        if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
            state.open_dialog = None;
            if matches!(state.outcome, Some(Err(_))) {
                state.outcome = None;
            }
            state.message = None;
            state.pending_confirm = None;
        }
    }

    fn request_extension_submit(&mut self, plugin: &str, request_id: &str) {
        let Some((page, request_id)) = self
            .plugins
            .extensions
            .states
            .get(plugin)
            .and_then(|state| match &state.page {
                PageState::Ready(page) => Some((page.clone(), request_id.to_owned())),
                _ => None,
            })
        else {
            return;
        };
        let Some(request) = page
            .requests
            .iter()
            .find(|request| request.id == request_id)
            .cloned()
        else {
            return;
        };
        let has_preview = self.extension_preview_available(plugin);
        let requires_preview = has_preview && request.preview;
        let Some((input, preview_waiting, preview_valid, preview_error, preview_confirm)) = self
            .plugins
            .extensions
            .states
            .get(plugin)
            .and_then(|state| state.drafts.get(&request.id))
            .map(|draft| {
                let waiting = draft.preview_inflight.is_some() || draft.preview_due.is_some();
                let preview_valid = draft
                    .preview_result
                    .as_ref()
                    .is_some_and(|preview| preview.valid);
                let preview_error = draft.preview_error.clone().or_else(|| {
                    draft.preview_result.as_ref().and_then(|preview| {
                        (!preview.valid).then(|| preview.error.clone())
                    })
                });
                let preview_confirm = draft
                    .preview_result
                    .as_ref()
                    .filter(|preview| preview.valid)
                    .and_then(|preview| preview.confirm.clone());
                (
                    Self::request_input(&request, draft),
                    waiting,
                    preview_valid,
                    preview_error,
                    preview_confirm,
                )
            })
        else {
            return;
        };
        let mut confirm = request.confirm.clone();
        if requires_preview {
            if preview_waiting {
                if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                    state.message = Some("请等待帧预览完成".into());
                }
                return;
            }
            if let Some(error) = preview_error {
                if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                    state.message = Some(error);
                }
                return;
            }
            if !preview_valid {
                if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                    state.message = Some("请等待有效帧预览".into());
                }
                return;
            }
            if let Some(dynamic) = preview_confirm {
                confirm = Some(dynamic);
            }
        }
        if let Some(confirm_text) = confirm {
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                state.message = None;
                state.pending_confirm = Some(PendingExtension {
                    label: request.label,
                    confirm: confirm_text,
                    input,
                    reload_page: true,
                    dialog: None,
                });
            }
        } else {
            self.start_extension_execute(plugin, input, request.label, true, None);
        }
    }

    fn start_extension_execute(
        &mut self,
        plugin: &str,
        input: SerialExtensionInput,
        label: String,
        reload_page: bool,
        dialog: Option<String>,
    ) {
        if !self.plugins.extensions.is_active(plugin) {
            return;
        }
        let busy = self
            .plugins
            .extensions
            .states
            .get(plugin)
            .is_some_and(|state| state.execute.is_some());
        if busy {
            return;
        }
        if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
            state.pending_confirm = None;
            state.open_select = None;
            state.message = None;
            // Keep the previous outcome card in place while the new action runs
            // so content height never shrinks transiently and clamps the scroll.
        }
        let Some(generation) = self.extension_generation(plugin) else {
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                state.outcome = Some(Err("请先连接串口".into()));
            }
            return;
        };
        let Ok(encoded) = serde_json::to_string(&input) else {
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                state.outcome = Some(Err("无法构造扩展执行请求".into()));
            }
            return;
        };
        let token = self.plugins.extensions.allocate_token();
        if self.plugins.host.is_none() {
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                state.outcome = Some(Err("本地插件尚未就绪".into()));
            }
            return;
        }
        let Some(host) = self.plugins.host.as_mut() else {
            return;
        };
        if !host.serial_granted(plugin)
            && let Err(error) = host.set_serial_grant(plugin, true)
        {
            if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
                state.outcome = Some(Err(error));
            }
            return;
        }
        let result = host.invoke_extension_execute(plugin, token, generation, &encoded);
        if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
            match result {
                Ok(()) => {
                    state.execute = Some(ExecuteRunning {
                        reload_page,
                        dialog,
                        token,
                        generation,
                        label,
                    });
                }
                Err(error) => state.message = Some(error),
            }
        }
    }

    fn confirm_extension_pending(&mut self, plugin: &str) {
        let Some(pending) = self
            .plugins
            .extensions
            .states
            .get_mut(plugin)
            .and_then(|state| state.pending_confirm.take())
        else {
            return;
        };
        self.start_extension_execute(plugin, pending.input, pending.label, pending.reload_page, pending.dialog);
    }

    fn cancel_extension_pending(&mut self, plugin: &str) {
        if let Some(state) = self.plugins.extensions.states.get_mut(plugin) {
            state.pending_confirm = None;
        }
    }

    fn cancel_extension_run(&mut self, plugin: &str) {
        if let Some(state) = self.plugins.extensions.states.get_mut(plugin)
            && state.execute.take().is_some()
        {
            if let Some(host) = self.plugins.host.as_mut() {
                host.cancel_plugin(plugin);
            }
            state.message = Some("已取消操作".into());
        }
    }

    pub(super) fn apply_extension_outcomes(&mut self, outcomes: Vec<ExtensionOutcome>) -> bool {
        let mut changed = false;
        for outcome in outcomes {
            match outcome {
                ExtensionOutcome::Page {
                    plugin,
                    token,
                    result,
                } => {
                    let has_preview = self.extension_preview_available(&plugin);
                    let quiet = self
                        .plugins
                        .extensions
                        .states
                        .get(&plugin)
                        .is_some_and(|state| state.refresh_token == Some(token));
                    if quiet {
                        match result {
                            Ok(page) => {
                                self.plugins
                                    .extensions
                                    .apply_quiet_page(&plugin, page, has_preview);
                            }
                            Err(error) => {
                                if let Some(state) = self.plugins.extensions.states.get_mut(&plugin) {
                                    state.refresh_token = None;
                                    state.message = Some(format!("刷新扩展页面失败：{error}"));
                                }
                            }
                        }
                        changed = true;
                        continue;
                    }
                    let Some(state) = self.plugins.extensions.states.get_mut(&plugin) else {
                        continue;
                    };
                    if !matches!(state.page, PageState::Loading { token: current } if current == token)
                    {
                        continue;
                    }
                    match result {
                        Ok(page) => {
                            self.plugins
                                .extensions
                                .initialize_page(&plugin, page, has_preview);
                            changed = true;
                        }
                        Err(error) => {
                            state.page = PageState::Failed { error };
                            changed = true;
                        }
                    }
                }
                ExtensionOutcome::Preview {
                    plugin,
                    token,
                    result,
                } => {
                    let active = self.plugins.extensions.is_active(&plugin);
                    let Some(state) = self.plugins.extensions.states.get_mut(&plugin) else {
                        continue;
                    };
                    if !active {
                        continue;
                    }
                    for draft in state.drafts.values_mut() {
                        if !draft
                            .preview_inflight
                            .as_ref()
                            .is_some_and(|inflight| inflight.token == token)
                        {
                            continue;
                        }
                        let inflight = draft.preview_inflight.take().unwrap();
                        if inflight.revision != draft.revision {
                            draft.preview_due = Some(Instant::now());
                        } else {
                            draft.preview_due = None;
                            match result {
                                Ok(preview) => {
                                    draft.preview_result = Some(preview);
                                    draft.preview_error = None;
                                }
                                Err(error) => {
                                    draft.preview_result = None;
                                    draft.preview_error = Some(error);
                                }
                            }
                        }
                        changed = true;
                        break;
                    }
                }
                ExtensionOutcome::Execute {
                    plugin,
                    token,
                    generation,
                    result,
                } => {
                    let active = self.plugins.extensions.is_active(&plugin);
                    let succeeded = result.is_ok();
                    let refresh = succeeded && self.observer_extension(&plugin);
                    let generation_matches = self.extension_generation(&plugin) == Some(generation);
                    let Some(state) = self.plugins.extensions.states.get_mut(&plugin) else {
                        continue;
                    };
                    let matches = state
                        .execute
                        .as_ref()
                        .is_some_and(|running| running.token == token && running.generation == generation);
                    if matches && active && generation_matches {
                        let running = state.execute.take().unwrap();
                        if succeeded && running.dialog.is_some() {
                            state.open_dialog = None;
                        }
                        if let Ok(result_value) = &result
                            && !result_value.table_updates.is_empty()
                            && let PageState::Ready(page) = &mut state.page
                        {
                            apply_table_updates(page, &result_value.table_updates);
                        }
                        if refresh && running.reload_page {
                            if matches!(state.page, PageState::Ready(_)) {
                                state.refresh_requested = true;
                            } else {
                                state.page = PageState::Unloaded;
                            }
                        }
                        state.outcome = Some(result);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub(super) fn receive_observer_panel(&mut self, update: &rustcom_plugin_host::Update) -> bool {
        let Some(state) = self.plugins.extensions.states.get_mut(&update.plugin) else {
            return false;
        };
        if !update.observer || state.observer.generation != Some(update.generation) {
            return false;
        }
        state.observer.panel = Some(update.panel.clone());
        true
    }

    fn drive_extension_observers(&mut self) -> bool {
        let terminal = self.plugin_access().filter(|access| access.connected()).map(|a| a.generation());
        let mut changed = false;
        let PluginPage { host, entries, extensions, .. } = &mut self.plugins;
        let Some(host) = host.as_mut() else { return false };
        for plugin in entries.iter().filter(|p| p.enabled && p.serial_extensions.as_ref().is_some_and(|e| e.observe)) {
            let id = &plugin.id;
            if !extensions.is_active(id) || !host.serial_granted(id) {
                continue;
            }
            let observer = &mut extensions.state_mut(id).observer;
            if observer.generation == terminal {
                continue;
            }
            // A pinned plugin can stay connected after the terminal moves away.
            if observer.generation.is_some() && observer.error.is_none() {
                host.unobserve(id);
            }
            *observer = ObserverState {
                generation: terminal,
                error: terminal.and_then(|generation| host.observe_extension(id, generation).err()),
                panel: None,
            };
            changed = true;
        }
        changed
    }

    /// Drive offline page/preview queries and active-extension grants. At most one
    /// job per plugin is allowed by the host; deferred queries retry on the next tick.
    pub(super) fn drive_extensions(&mut self) -> bool {
        let mut changed = self.sanitize_extension_selection();
        changed |= self.drive_extension_observers();
        let visible_info: Vec<(String, bool, bool, bool)> = self
            .plugins
            .extension_plugins()
            .filter(|(plugin, ext)| {
                self.extension_visible(plugin)
                    && ext.valid()
                    && (ext.describe.is_some()
                        || self.plugins.extensions.is_active(&plugin.id))
            })
            .map(|(plugin, ext)| {
                (
                    plugin.id.clone(),
                    ext.describe.is_some(),
                    ext.preview.is_some(),
                    self.plugins.extensions.is_active(&plugin.id),
                )
            })
            .collect();
        let now = Instant::now();
        let PluginPage {
            host,
            extensions,
            ..
        } = &mut self.plugins;
        let Some(host) = host.as_mut() else {
            return changed;
        };
        for (plugin_id, has_describe, has_preview, active) in visible_info {
            if !active {
                // Inactive tabs show a unified activation card and do not spawn
                // an offline describe process until the user activates them.
                continue;
            }
            if !host.serial_granted(&plugin_id) {
                match host.set_serial_grant(&plugin_id, true) {
                    Ok(()) => changed = true,
                    Err(error) => {
                        let state = extensions.state_mut(&plugin_id);
                        if state.message.as_deref() != Some(error.as_str()) {
                            state.message = Some(error);
                            changed = true;
                        }
                    }
                }
            }
            if !has_describe || host.running_for(&plugin_id) {
                continue;
            }
            let quiet_refresh = extensions.states.get(&plugin_id).is_some_and(|state| {
                state.refresh_requested && matches!(state.page, PageState::Ready(_))
            });
            if quiet_refresh {
                let token = extensions.next_token;
                extensions.next_token = extensions.next_token.wrapping_add(1).max(1);
                match host.invoke_extension_describe(&plugin_id, token) {
                    Ok(()) => {
                        if let Some(state) = extensions.states.get_mut(&plugin_id) {
                            state.refresh_requested = false;
                            state.refresh_token = Some(token);
                        }
                        changed = true;
                    }
                    Err(error) if error.contains("请等待") => {}
                    Err(error) => {
                        if let Some(state) = extensions.states.get_mut(&plugin_id) {
                            state.refresh_requested = false;
                            state.message = Some(format!("刷新扩展页面失败：{error}"));
                        }
                        changed = true;
                    }
                }
                continue;
            }
            let page_view = extensions.states.get(&plugin_id).map(|state| match &state.page {
                PageState::Unloaded => (0u8, Vec::new()),
                PageState::Loading { .. } => (1u8, Vec::new()),
                PageState::Failed { .. } => (3u8, Vec::new()),
                PageState::Ready(page) => (
                    2u8,
                    selected_request_templates(page, &state.selected_requests),
                ),
            });
            match page_view {
                Some((0, _)) => {
                    let token = extensions.next_token;
                    extensions.next_token = extensions.next_token.wrapping_add(1).max(1);
                    match host.invoke_extension_describe(&plugin_id, token) {
                        Ok(()) => {
                            extensions.state_mut(&plugin_id).page = PageState::Loading { token };
                            changed = true;
                        }
                        Err(error) if error.contains("请等待") => {}
                        Err(error) => {
                            extensions.state_mut(&plugin_id).page = PageState::Failed { error };
                            changed = true;
                        }
                    }
                }
                Some((2, selected)) => {
                    if !active || !has_preview {
                        continue;
                    }
                    if extensions
                        .state(&plugin_id)
                        .is_some_and(|state| state.execute.is_some())
                    {
                        continue;
                    }
                    for request in selected {
                        if !request.preview || host.running_for(&plugin_id) {
                            break;
                        }
                        let request_id = request.id.clone();
                        let prepared = {
                            let Some(draft) = extensions
                                .state_mut(&plugin_id)
                                .drafts
                                .get_mut(&request_id)
                            else {
                                continue;
                            };
                            let Some(due) = draft.preview_due else {
                                continue;
                            };
                            if now < due || draft.preview_inflight.is_some() {
                                continue;
                            }
                            let input = Self::request_input(&request, draft);
                            let revision = draft.revision;
                            match serde_json::to_string(&input) {
                                Ok(encoded) => Some((encoded, revision)),
                                Err(_) => {
                                    draft.preview_due = None;
                                    draft.preview_error = Some("无法构造帧预览请求".into());
                                    None
                                }
                            }
                        };
                        let Some((encoded, revision)) = prepared else {
                            changed = true;
                            break;
                        };
                        let token = extensions.next_token;
                        extensions.next_token = extensions.next_token.wrapping_add(1).max(1);
                        match host.invoke_extension_preview(&plugin_id, token, &encoded) {
                            Ok(()) => {
                                if let Some(draft) = extensions
                                    .state_mut(&plugin_id)
                                    .drafts
                                    .get_mut(&request_id)
                                {
                                    draft.preview_due = None;
                                    draft.preview_inflight =
                                        Some(PreviewInflight { token, revision });
                                    draft.preview_result = None;
                                    draft.preview_error = None;
                                    changed = true;
                                }
                                break;
                            }
                            Err(error) if error.contains("请等待") => break,
                            Err(error) => {
                                if let Some(draft) = extensions
                                    .state_mut(&plugin_id)
                                    .drafts
                                    .get_mut(&request_id)
                                {
                                    draft.preview_due = None;
                                    draft.preview_inflight = None;
                                    draft.preview_error = Some(error);
                                    changed = true;
                                }
                                break;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // Visible extension page states are driven only after explicit activation.
        // The page loads on demand so inactive tabs never show a pending request card.
        changed
    }

    fn ensure_extension_inputs(
        &mut self,
        plugin_id: &str,
        request: &SerialRequestTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let values = self
            .plugins
            .extensions
            .states
            .get(plugin_id)
            .and_then(|state| state.drafts.get(&request.id))
            .map(|draft| draft.values.clone())
            .unwrap_or_else(|| request.initial_values());
        for field in request.visible_fields(&values) {
            if !matches!(
                field.kind,
                SerialFieldKind::Text
                    | SerialFieldKind::Number
                    | SerialFieldKind::Hex
                    | SerialFieldKind::Bytes
            ) {
                continue;
            }
            let existing = self
                .plugins
                .extensions
                .states
                .get(plugin_id)
                .and_then(|state| state.drafts.get(&request.id))
                .and_then(|draft| draft.inputs.get(&field.id))
                .cloned();
            if existing.is_some() {
                continue;
            }
            let initial = values
                .get(&field.id)
                .cloned()
                .unwrap_or_else(|| field.default_value());
            let placeholder = if field.placeholder.trim().is_empty() {
                field.default.clone()
            } else {
                field.placeholder.clone()
            };
            let entity = cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder(placeholder);
                if !initial.is_empty() {
                    input.set_value(initial, window, cx);
                }
                input
            });
            let plugin_key = plugin_id.to_owned();
            let request_key = request.id.clone();
            let field_key = field.id.clone();
            cx.subscribe(&entity, move |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if this.extension_value_changed(
                        &plugin_key,
                        &request_key,
                        &field_key,
                        value,
                    ) {
                        cx.notify();
                    }
                }
            })
            .detach();
            if let Some(draft) = self
                .plugins
                .extensions
                .states
                .get_mut(plugin_id)
                .and_then(|state| state.drafts.get_mut(&request.id))
            {
                draft.inputs.insert(field.id.clone(), entity);
            }
        }
    }

    fn extension_tab_icon(
        &self,
        cx: &Context<Self>,
        plugin: &Plugin,
        active: bool,
        enabled: bool,
    ) -> Stateful<Div> {
        let id = plugin.id.clone();
        let base = row()
            .id(SharedString::from(format!("extension-icon-{}", plugin.id)))
            .size(px(24.))
            .flex_shrink_0()
            .rounded_md()
            .justify_center()
            .child(
                plugin_icon(plugin.icon_svg.as_deref(), plugin.icon.as_deref())
                    .size(px(17.))
                    .text_color(rgb(if active { GREEN } else { DIM })),
            );
        if enabled {
            base.cursor_pointer()
                .hover(|d| d.bg(rgb(LINE)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.toggle_extension(&id);
                    cx.notify();
                }))
        } else {
            base
        }
    }

    fn extension_tabs(
        &self,
        cx: &Context<Self>,
        available: &[(Plugin, SerialExtensions)],
    ) -> Div {
        let selected = self
            .plugins
            .extensions
            .selected
            .as_deref()
            .filter(|id| available.iter().any(|(plugin, _)| plugin.id == *id))
            .or_else(|| available.first().map(|(plugin, _)| plugin.id.as_str()));
        let mut strip = div()
            .id("extension-tabs")
            .relative()
            .flex()
            .items_end()
            .min_w_0()
            .w_full()
            .overflow_x_scroll()
            .pt_1()
            .pl_1();
        // Keep the divider behind the tabs so the selected tab covers it and
        // visually fuses with the content area like a browser tab strip.
        strip = strip.child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .h(px(1.))
                .bg(rgb(LINE)),
        );
        for (index, (plugin, _)) in available.iter().enumerate() {
            let active = self.plugins.extensions.is_active(&plugin.id);
            let is_selected = selected == Some(plugin.id.as_str());
            let previous_selected =
                index > 0 && selected == Some(available[index - 1].0.id.as_str());
            if index > 0 && !is_selected && !previous_selected {
                strip = strip.child(
                    div()
                        .w(px(1.))
                        .h(px(14.))
                        .mx_1()
                        .mb_1()
                        .flex_shrink_0()
                        .bg(rgb(LINE)),
                );
            }
            let icon = self.extension_tab_icon(cx, plugin, active, !self.plugins.busy);
            let tab_id = plugin.id.clone();
            let label = extension_tab_label(
                plugin,
                self.plugins
                    .extensions
                    .states
                    .get(&plugin.id)
                    .map(|state| &state.page),
            );
            let tab_bg = if active && is_selected {
                0x34472e
            } else if active {
                0x1b2619
            } else if is_selected {
                0x25313a
            } else {
                0x000000
            };
            let mut tab = row()
                .id(SharedString::from(format!("extension-tab-{}", plugin.id)))
                .relative()
                .h(px(34.))
                .flex_shrink_0()
                .items_center()
                .gap_0p5()
                .pl(px(3.))
                .pr(px(8.));
            if is_selected {
                // Selected tab keeps a clear border + top accent and covers the
                // bottom divider so it visually fuses with the content below.
                tab = tab
                    .bg(rgb(tab_bg))
                    .border_l_1()
                    .border_r_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .bg(rgb(if active { GREEN } else { BLUE })),
                    );
            } else if active {
                // Unselected active tabs stay muted above the bottom divider and
                // use a distinct hover tint so they never merge into the active
                // selected tab.
                tab = tab
                    .bg(rgb(tab_bg))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .hover(|d| d.bg(rgb(0x2e3947)));
            } else {
                tab = tab
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .hover(|d| d.bg(rgb(0x222832)));
            }
            strip = strip.child(
                tab.child(icon)
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "extension-tab-label-{}",
                                plugin.id
                            )))
                            .px_0p5()
                            .cursor_pointer()
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.select_extension_tab(&tab_id);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if active {
                                        GREEN
                                    } else if is_selected {
                                        BLUE
                                    } else {
                                        DIM
                                    }))
                                    .whitespace_nowrap()
                                    .child(label),
                            ),
                    ),
            );
        }
        div().flex().min_w_0().w_full().child(strip)
    }

    fn extension_detection_note(&self, plugin: &Plugin) -> Option<Div> {
        self.device
            .associations
            .iter()
            .find(|association| association.plugin == plugin.id)
            .map(|association| {
                muted(format!(
                    "已识别 · {} · {}",
                    association.title, association.evidence
                ))
                .text_color(rgb(GREEN))
            })
    }

    fn extension_no_page_view(&self, plugin: &Plugin) -> Div {
        let mut card = col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} · {}", plugin.name, plugin.version)),
            );
        if let Some(note) = self.extension_detection_note(plugin) {
            card = card.child(note);
        }
        card.child(muted(
            "该扩展不提供动态页面；点击标签上的扩展图标激活后可参与设备识别与串口日志解析。",
        ))
    }

    fn extension_quick_section(
        &self,
        cx: &Context<Self>,
        plugin: &Plugin,
        actions: &[SerialQuickAction],
        can_run: bool,
    ) -> Div {
        let plugin_id = plugin.id.clone();
        let mut buttons = row().flex_wrap().items_stretch().gap(px(6.));
        for action in actions {
            let id = plugin_id.clone();
            let action_id = action.id.clone();
            let key = SharedString::from(format!("extension-quick-{}-{}", plugin.id, action.id));
            let button = row()
                .id(key)
                .w(px(QUICK_WIDTH))
                .flex_auto()
                .min_w_0()
                .min_h(px(28.))
                .px(px(6.))
                .py(px(3.))
                .gap(px(4.))
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(rgb(LINE))
                .bg(rgb(PANEL))
                .text_color(rgb(if can_run { TEXT } else { DIM }))
                .child(
                    svg()
                        .path(quick_icon(action.icon.as_deref()))
                        .size(px(13.))
                        .flex_shrink_0()
                        .text_color(rgb(if can_run { BLUE } else { DIM })),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(12.))
                        .whitespace_normal()
                        .child(action.label.clone()),
                )
                .when(can_run, |button| {
                    button
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(0x25313a)).border_color(rgb(BLUE)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.request_extension_quick(&id, &action_id);
                            cx.notify();
                        }))
                });
            buttons = buttons.child(button);
        }
        col()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("快捷指令"))
            .child(buttons)
    }

    fn extension_field_control(
        &self,
        cx: &Context<Self>,
        plugin_id: &str,
        request_id: &str,
        field: &SerialRequestField,
        values: &BTreeMap<String, String>,
        enabled: bool,
    ) -> Div {
        let value = values
            .get(&field.id)
            .cloned()
            .unwrap_or_else(|| field.default_value());
        let input = self
            .plugins
            .extensions
            .state(plugin_id)
            .and_then(|state| state.drafts.get(request_id))
            .and_then(|draft| draft.inputs.get(&field.id))
            .cloned();
        let label = field.label.clone();
        let placeholder = field.placeholder.clone();
        let mut card = col()
            .gap_1()
            .w(px(field_width(field.kind)))
            .flex_auto()
            .min_w_0();
        match field.kind {
            SerialFieldKind::Text
            | SerialFieldKind::Number
            | SerialFieldKind::Hex
            | SerialFieldKind::Bytes => {
                let mut heading = row().flex_wrap().gap_1().child(muted(label));
                if field.kind == SerialFieldKind::Number {
                    if let (Some(min), Some(max)) = (field.min, field.max) {
                        heading = heading.child(muted(format!("{min}..{max}")));
                    }
                }
                card = card.child(heading);
                card = if let Some(entity) = input {
                    card.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .child(Input::new(&entity).h(px(26.)).disabled(!enabled)),
                    )
                } else {
                    card.child(
                        div()
                            .w_full()
                            .h(px(26.))
                            .px_2()
                            .rounded_md()
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(LINE))
                            .opacity(if enabled { 1. } else { 0.6 })
                            .child(
                                muted(if value.is_empty() {
                                    placeholder
                                } else {
                                    value
                                })
                                .truncate(),
                            ),
                    )
                };
            }
            SerialFieldKind::Select => {
                let open = enabled
                    && self
                        .plugins
                        .extensions
                        .state(plugin_id)
                        .is_some_and(|state| {
                            state.open_select.as_ref().is_some_and(|(request, field_id)| {
                                request == request_id && field_id == &field.id
                            })
                        });
                let selected_label = field
                    .options
                    .iter()
                    .find(|option| option.value == value)
                    .map(|option| option.label.clone())
                    .unwrap_or_else(|| value.clone());
                let trigger_id = plugin_id.to_owned();
                let trigger_request = request_id.to_owned();
                let trigger_field = field.id.clone();
                let current_open = open;
                let mut trigger = row()
                    .id(SharedString::from(format!(
                        "extension-select-{}-{}-{}",
                        plugin_id, request_id, field.id
                    )))
                    .w_full()
                    .min_h(px(26.))
                    .py(px(2.))
                    .px(px(6.))
                    .text_size(px(12.))
                    .rounded_md()
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(if open { BLUE } else { LINE }))
                    .when(!enabled, |d| d.opacity(0.55))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_color(rgb(if enabled { TEXT } else { DIM }))
                            .child(selected_label),
                    )
                    .child(muted(if open { "▴" } else { "▾" }));
                if enabled {
                    trigger = trigger
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(0x222832)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(state) = s.plugins.extensions.states.get_mut(&trigger_id) {
                                let key = (trigger_request.clone(), trigger_field.clone());
                                state.open_select = if current_open { None } else { Some(key) };
                            }
                            cx.notify();
                        }));
                }
                card = card.child(muted(label)).child(trigger);
                if open {
                    let mut menu = col()
                        .id(SharedString::from(format!(
                            "extension-options-{}-{}-{}",
                            plugin_id, request_id, field.id
                        )))
                        .w_full()
                        .gap_1()
                        .p_1()
                        .rounded_md()
                        .bg(rgb(BG))
                        .border_1()
                        .border_color(rgb(LINE));
                    for (index, option) in field.options.iter().enumerate() {
                        let plugin_key = plugin_id.to_owned();
                        let request_key = request_id.to_owned();
                        let field_key = field.id.clone();
                        let option_value = option.value.clone();
                        menu = menu.child(
                            Self::segment(
                                cx,
                                SharedString::from(format!(
                                    "extension-option-{}-{}-{}-{}",
                                    plugin_id, request_id, field.id, index
                                )),
                                option.label.clone(),
                                option.value == value,
                                true,
                                move |s, _, _| {
                                    s.set_extension_option(
                                        &plugin_key,
                                        &request_key,
                                        &field_key,
                                        option_value.clone(),
                                    );
                                },
                            )
                            .w_full()
                            .h_auto()
                            .min_h(px(24.))
                            .py(px(2.))
                            .whitespace_normal()
                            .justify_start(),
                        );
                    }
                    card = card.child(menu);
                }
            }
            SerialFieldKind::Checkbox => {
                let checked = value == "true";
                let plugin_key = plugin_id.to_owned();
                let request_key = request_id.to_owned();
                let field_key = field.id.clone();
                let mut check = row()
                    .id(SharedString::from(format!(
                        "extension-check-{}-{}-{}",
                        plugin_id, request_id, field.id
                    )))
                    .gap_2()
                    .when(!enabled, |d| d.opacity(0.55))
                    .child(
                        row()
                            .size(px(16.))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(if checked { GREEN } else { LINE }))
                            .bg(rgb(if checked { 0x2b4028 } else { BG }))
                            .justify_center()
                            .when(checked, |d| d.child("✓")),
                    )
                    .child(div().text_size(px(12.)).child(label));
                if enabled {
                    check = check
                        .cursor_pointer()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.toggle_extension_bool(&plugin_key, &request_key, &field_key);
                            cx.notify();
                        }));
                }
                card = card.child(check);
            }
            SerialFieldKind::Switch => {
                let on = value == "true";
                let plugin_key = plugin_id.to_owned();
                let request_key = request_id.to_owned();
                let field_key = field.id.clone();
                let mut toggle = row()
                    .id(SharedString::from(format!(
                        "extension-switch-{}-{}-{}",
                        plugin_id, request_id, field.id
                    )))
                    .gap_2()
                    .when(!enabled, |d| d.opacity(0.55))
                    .child(
                        row()
                            .w(px(28.))
                            .h(px(16.))
                            .rounded_full()
                            .p(px(2.))
                            .bg(rgb(if on { GREEN } else { 0x222832 }))
                            .justify_start()
                            .when(on, |d| d.justify_end())
                            .child(div().size(px(12.)).rounded_full().bg(rgb(if on {
                                BG
                            } else {
                                DIM
                            }))),
                    )
                    .child(div().text_size(px(12.)).child(label));
                if enabled {
                    toggle = toggle
                        .cursor_pointer()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.toggle_extension_bool(&plugin_key, &request_key, &field_key);
                            cx.notify();
                        }));
                }
                card = card.child(toggle);
            }
            SerialFieldKind::File | SerialFieldKind::Folder => {
                let is_file = field.kind == SerialFieldKind::File;
                let plugin_key = plugin_id.to_owned();
                let request_key = request_id.to_owned();
                let field_key = field.id.clone();
                let field_label = field.label.clone();
                let display = if value.trim().is_empty() {
                    muted(if placeholder.trim().is_empty() {
                        if is_file {
                            "未选择文件".to_string()
                        } else {
                            "未选择文件夹".to_string()
                        }
                    } else {
                        placeholder.clone()
                    })
                    .truncate()
                } else {
                    div()
                        .font_family("Consolas")
                        .text_color(rgb(TEXT))
                        .truncate()
                        .child(value.clone())
                };
                let mut pick = row()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .when(!enabled, |d| d.opacity(0.6))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(26.))
                            .px_2()
                            .rounded_md()
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(LINE))
                            .child(display),
                    );
                if enabled {
                    pick = pick.child(
                        Self::segment(
                            cx,
                            SharedString::from(format!(
                                "extension-pick-{}-{}-{}",
                                plugin_id, request_id, field.id
                            )),
                            if is_file { "选择文件" } else { "选择文件夹" },
                            false,
                            true,
                            move |_s, _, cx| {
                                let picker = cx.prompt_for_paths(PathPromptOptions {
                                    files: is_file,
                                    directories: !is_file,
                                    multiple: false,
                                    prompt: Some(SharedString::from(format!(
                                        "选择{}",
                                        field_label
                                    ))),
                                });
                                let plugin_id = plugin_key.clone();
                                let request_id = request_key.clone();
                                let field_id = field_key.clone();
                                cx.spawn(async move |weak, cx| {
                                    let selection = picker.await;
                                    let _ = weak.update(cx, |s, cx| match selection {
                                        Ok(Ok(Some(mut paths))) => {
                                            if let Some(path) = paths.pop() {
                                                s.extension_value_changed(
                                                    &plugin_id,
                                                    &request_id,
                                                    &field_id,
                                                    path.display().to_string(),
                                                );
                                                cx.notify();
                                            }
                                        }
                                        Ok(Ok(None)) => {}
                                        Ok(Err(error)) => {
                                            s.plugins.extensions.message =
                                                Some(error.to_string());
                                            cx.notify();
                                        }
                                        Err(_) => {
                                            s.plugins.extensions.message =
                                                Some("无法打开路径选择器".into());
                                            cx.notify();
                                        }
                                    });
                                })
                                .detach();
                            },
                        )
                        .h(px(24.))
                        .px(px(6.))
                        .text_size(px(11.)),
                    );
                }
                card = card.child(muted(label)).child(pick);
            }
        }
        card
    }

    fn extension_outcome_status(
        &self,
        cx: &Context<Self>,
        plugin_id: &str,
        executing: Option<&str>,
        show_done: bool,
    ) -> Div {
        if let Some(label) = executing {
            let cancel_id = plugin_id.to_owned();
            return row()
                .h(px(20.))
                .items_center()
                .gap_2()
                .child(
                    div()
                        .max_w(px(150.))
                        .truncate()
                        .text_size(px(11.))
                        .text_color(rgb(DIM))
                        .child(format!("正在执行… {label}")),
                )
                .child(
                    Self::segment(
                        cx,
                        SharedString::from(format!("extension-outcome-cancel-{plugin_id}")),
                        "取消",
                        false,
                        true,
                        move |s, _, _| s.cancel_extension_run(&cancel_id),
                    )
                    .h(px(20.))
                    .px_2()
                    .text_size(px(11.)),
                );
        }
        let mut row = row().h(px(20.)).items_center();
        if show_done {
            row = row.child(
                div()
                    .text_color(rgb(GREEN))
                    .text_size(px(12.))
                    .child("完成"),
            );
        }
        row
    }

    fn extension_result_card(
        &self,
        cx: &Context<Self>,
        plugin_id: &str,
        result: &SerialExecuteResult,
        executing: Option<&str>,
    ) -> Div {
        let mut card = col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .h(px(22.))
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if result.title.is_empty() {
                                "最近响应".to_string()
                            } else {
                                result.title.clone()
                            }),
                    )
                    .child(div().flex_1())
                    .child(self.extension_outcome_status(cx, plugin_id, executing, true)),
            );
        if !result.summary.trim().is_empty() {
            card = card.child(muted(result.summary.clone()).whitespace_normal());
        }
        for field in &result.fields {
            card = card.child(
                row()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .w(px(104.))
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(rgb(DIM))
                            .whitespace_normal()
                            .child(field.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(rgb(TEXT))
                            .whitespace_normal()
                            .child(field.value.clone()),
                    ),
            );
        }
        if !result.logs.is_empty() {
            card = card.child(div().h(px(1.)).bg(rgb(LINE)));
            let mut logs = col().gap_1();
            for line in result.logs.iter().take(12) {
                logs = logs.child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.))
                        .text_color(rgb(DIM))
                        .whitespace_normal()
                        .child(line.clone()),
                );
            }
            if result.logs.len() > 12 {
                logs = logs.child(muted(format!("其余 {} 条日志", result.logs.len() - 12)));
            }
            card = card.child(logs);
        }
        card
    }

    fn extension_confirm_overlay(
        &self,
        plugin: &Plugin,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let plugin_id = plugin.id.clone();
        let pending = self
            .plugins
            .extensions
            .states
            .get(&plugin_id)?
            .pending_confirm
            .as_ref()?
            .clone();
        let plugin_key = plugin_id.clone();
        let cancel_key = plugin_id.clone();
        let mut card = col()
            .gap_2()
            .w_full()
            .max_w(px(360.))
            .p_3()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .shadow_lg()
            .child(
                row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xf1c27d))
                            .child(format!("确认执行 · {}", pending.label)),
                    )
                    .child(div().flex_1()),
            )
            .child(
                div()
                    .text_color(rgb(TEXT))
                    .whitespace_normal()
                    .child(pending.confirm.clone()),
            );
        if !pending.input.values.is_empty() {
            let values = pending
                .input
                .values
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join("  ");
            card = card.child(
                muted(values)
                    .font_family("Consolas")
                    .whitespace_normal(),
            );
        }
        card = card.child(
            row()
                .w_full()
                .justify_end()
                .items_center()
                .gap_2()
                .child(
                    Self::segment(
                        cx,
                        SharedString::from(format!("extension-confirm-cancel-{}", plugin_id)),
                        "取消",
                        false,
                        true,
                        move |s, _, _| s.cancel_extension_pending(&cancel_key),
                    )
                    .h(px(26.))
                    .px(px(8.)),
                )
                .child(
                    Self::segment(
                        cx,
                        SharedString::from(format!("extension-confirm-run-{}", plugin_id)),
                        "确认执行",
                        true,
                        true,
                        move |s, _, _| s.confirm_extension_pending(&plugin_key),
                    )
                    .h(px(26.))
                    .px(px(8.)),
                ),
        );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .bg(rgba(0x000000cc))
                .occlude()
                .child(card),
        )
    }

    fn extension_request_action_button(
        &self,
        cx: &Context<Self>,
        plugin_id: &str,
        request_id: &str,
        action: &SerialRequestAction,
        can_run: bool,
        large: bool,
    ) -> Stateful<Div> {
        let selected = action.selected;
        let enabled = can_run;
        let icon_only = action.icon_only && action.icon.is_some();
        let primary = action.primary && !icon_only;
        let plugin_id_owned = plugin_id.to_owned();
        let request_id_owned = request_id.to_owned();
        let action_id_owned = action.id.clone();
        let bg = if !enabled {
            0x1c222a
        } else if selected || primary {
            0x2b4028
        } else {
            0x222832
        };
        let fg = if !enabled {
            0x667382
        } else if selected || primary {
            GREEN
        } else {
            TEXT
        };
        let large = large && !icon_only;
        let mut button = row()
            .id(SharedString::from(format!(
                "extension-action-{}-{}-{}",
                plugin_id, request_id, action.id
            )))
            .h(px(if large { 30. } else { 24. }))
            .items_center()
            .justify_center()
            .rounded_md()
            .bg(rgb(bg))
            .text_color(rgb(fg))
            .text_size(px(if large { 13. } else { 12. }));
        if icon_only {
            button = button.w(px(24.)).flex_shrink_0();
        } else if large {
            button = button.px(px(12.)).gap(px(5.));
        } else {
            button = button.px(px(6.)).gap(px(4.));
        }
        if let Some(icon) = action.icon.as_deref() {
            button = button.child(
                svg()
                    .path(quick_icon(Some(icon)))
                    .size(px(if large { 15. } else { 13. }))
                    .flex_shrink_0()
                    .text_color(rgb(if !enabled {
                        0x667382
                    } else if selected || primary {
                        GREEN
                    } else {
                        BLUE
                    })),
            );
        }
        if !icon_only {
            button = button.child(div().whitespace_nowrap().child(action.label.clone()));
        }
        if enabled {
            let hover_bg = if selected { 0x34472e } else { 0x364250 };
            button = button
                .cursor_pointer()
                .hover(move |d| d.bg(rgb(hover_bg)).text_color(rgb(TEXT)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.request_extension_action(
                        &plugin_id_owned,
                        &request_id_owned,
                        &action_id_owned,
                    );
                    cx.notify();
                }));
        }
        let tooltip_label = action.label.clone();
        button.tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
    }

    fn extension_action_rows(
        &self,
        cx: &Context<Self>,
        plugin_id: &str,
        request_id: &str,
        actions: Vec<&SerialRequestAction>,
        can_run: bool,
    ) -> Div {
        let mut groups: Vec<(Option<String>, Vec<&SerialRequestAction>)> = Vec::new();
        for action in actions {
            if let Some((_, items)) = groups
                .iter_mut()
                .find(|(row, _)| *row == action.row)
            {
                items.push(action);
            } else {
                groups.push((action.row.clone(), vec![action]));
            }
        }
        let mut block = col().w_full().gap_2();
        for (_, items) in groups {
            let (leading, trailing): (Vec<_>, Vec<_>) =
                items.into_iter().partition(|action| !action.trailing);
            let has_leading = !leading.is_empty();
            let mut leading_row = row().flex_1().min_w_0().flex_wrap().gap_1();
            for action in leading {
                leading_row = leading_row.child(self.extension_request_action_button(
                    cx, plugin_id, request_id, action, can_run, false,
                ));
            }
            let mut row_wrap = row()
                .w_full()
                .items_start()
                .gap_2()
                .when(!has_leading, |d| d.justify_end());
            if has_leading {
                row_wrap = row_wrap.child(leading_row);
            }
            if !trailing.is_empty() {
                let mut trailing_row = row().flex_shrink_0().gap_1();
                for action in trailing {
                    trailing_row = trailing_row.child(self.extension_request_action_button(
                        cx, plugin_id, request_id, action, can_run, false,
                    ));
                }
                row_wrap = row_wrap.child(trailing_row);
            }
            block = block.child(row_wrap);
        }
        block
    }

    fn extension_plugin_header(&self, plugin: &Plugin) -> Div {
        let mut description = plugin.description.trim().to_owned();
        if description.is_empty()
            && let Some(state) = self.plugins.extensions.states.get(&plugin.id)
            && let PageState::Ready(page) = &state.page
        {
            description = page.description.trim().to_owned();
        }
        let mut text = col()
            .gap_0p5()
            .px_2()
            .child(muted(format!("{} · {}", plugin.name, plugin.version)).text_size(px(11.)));
        if !description.is_empty() {
            text = text.child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(TEXT))
                    .whitespace_normal()
                    .child(description),
            );
        }
        col()
            .gap_2()
            .pt_2()
            .child(text)
            .child(div().w_full().h(px(1.)).bg(rgb(LINE)))
    }

    fn extension_inactive_card(&self, cx: &Context<Self>, plugin: &Plugin) -> Stateful<Div> {
        let id = plugin.id.clone();
        col()
            .id(SharedString::from(format!("extension-inactive-{}", plugin.id)))
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(PANEL)).border_color(rgb(BLUE)))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.toggle_extension(&id);
                cx.notify();
            }))
            .child(
                row()
                    .items_center()
                    .gap_2()
                    .child(
                        plugin_icon(plugin.icon_svg.as_deref(), plugin.icon.as_deref())
                            .size(px(18.))
                            .flex_shrink_0()
                            .text_color(rgb(DIM)),
                    )
                    .child(
                        col()
                            .gap_0p5()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("插件未激活"))
                            .child(muted("点击图标激活").text_size(px(12.)).whitespace_normal()),
                    ),
            )
    }

    fn extension_table_card(
        &self,
        cx: &Context<Self>,
        plugin_id: &str,
        request_id: &str,
        table: &SerialRequestTable,
        can_run: bool,
    ) -> Div {
        let mut card = col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE));
        if !table.title.trim().is_empty() || !table.actions.is_empty() {
            let mut header = row().w_full().items_center().gap_1();
            if !table.title.trim().is_empty() {
                header = header.child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(DIM))
                        .child(table.title.clone()),
                );
            }
            if !table.actions.is_empty() {
                header = header.child(div().flex_1());
                for action in &table.actions {
                    header = header.child(self.extension_request_action_button(
                        cx, plugin_id, request_id, action, can_run, false,
                    ));
                }
            }
            card = card.child(header);
        }
        if table.columns.is_empty() {
            return card;
        }
        let action_width = |action: &SerialRequestAction| -> f32 {
            if action.icon_only {
                24.
            } else {
                let text: f32 = action
                    .label
                    .chars()
                    .map(|ch| if ch.is_ascii() { 6. } else { 11. })
                    .sum();
                text + if action.icon.is_some() { 22. } else { 12. } + 4.
            }
        };
        let row_actions_width = table
            .rows
            .iter()
            .map(|item| {
                if item.actions.is_empty() {
                    0.
                } else {
                    item.actions
                        .iter()
                        .map(|action| action_width(action))
                        .sum::<f32>()
                        + (item.actions.len() - 1) as f32 * 4.
                }
            })
            .fold(0., f32::max);
        let mut head = row().w_full().items_center().gap_1().px(px(2.));
        for column in &table.columns {
            let mut cell = div()
                .text_size(px(11.))
                .text_color(rgb(DIM))
                .truncate();
            if let Some(width) = column.width {
                cell = cell.w(px(f32::from(width))).flex_shrink_0();
            } else {
                cell = cell.flex_1().min_w_0();
            }
            if column.mono {
                cell = cell.font_family("Consolas");
            }
            head = head.child(cell.child(column.label.clone()));
        }
        if row_actions_width > 0. {
            head = head.child(div().w(px(row_actions_width)).flex_shrink_0());
        }
        card = card
            .child(head)
            .child(div().w_full().h(px(1.)).bg(rgb(LINE)));
        if table.rows.is_empty() {
            let empty = if table.empty.trim().is_empty() {
                "暂无数据".to_string()
            } else {
                table.empty.clone()
            };
            return card.child(muted(empty).text_size(px(11.)).whitespace_normal());
        }
        for item in &table.rows {
            let mut row_card = row().w_full().items_center().gap_1().px(px(2.)).py(px(2.));
            for (index, column) in table.columns.iter().enumerate() {
                let value = item
                    .cells
                    .get(index)
                    .map(String::as_str)
                    .filter(|text| !text.is_empty())
                    .unwrap_or("—");
                let mut cell = div()
                    .text_size(px(11.))
                    .text_color(rgb(if item.disabled { DIM } else { TEXT }))
                    .truncate();
                if let Some(width) = column.width {
                    cell = cell.w(px(f32::from(width))).flex_shrink_0();
                } else {
                    cell = cell.flex_1().min_w_0();
                }
                if column.mono {
                    cell = cell.font_family("Consolas");
                }
                row_card = row_card.child(cell.child(value.to_owned()));
            }
            if !item.actions.is_empty() {
                let mut ops = row()
                    .w(px(row_actions_width))
                    .flex_shrink_0()
                    .justify_end()
                    .gap_1();
                for action in &item.actions {
                    ops = ops.child(self.extension_request_action_button(
                        cx, plugin_id, request_id, action, can_run, false,
                    ));
                }
                row_card = row_card.child(ops);
            } else if row_actions_width > 0. {
                row_card = row_card.child(div().w(px(row_actions_width)).flex_shrink_0());
            }
            card = card.child(row_card);
        }
        card
    }

    fn extension_page_view(
        &mut self,
        cx: &mut Context<Self>,
        plugin: &Plugin,
        ext: &SerialExtensions,
        window: &mut Window,
    ) -> Div {
        let plugin_id = plugin.id.clone();
        let active = self.plugins.extensions.is_active(&plugin_id);
        if !active {
            return div().child(self.extension_inactive_card(cx, plugin));
        }
        let page_state = self
            .plugins
            .extensions
            .states
            .get(&plugin_id)
            .map(|state| match &state.page {
                PageState::Unloaded => 0u8,
                PageState::Loading { .. } => 1,
                PageState::Ready(_) => 2,
                PageState::Failed { .. } => 3,
            })
            .unwrap_or(0);
        if page_state == 0 || page_state == 1 {
            return col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(BG))
                .border_1()
                .border_color(rgb(LINE))
                .child(muted("正在加载扩展页面…"));
        }
        if page_state == 3 {
            let error = self
                .plugins
                .extensions
                .states
                .get(&plugin_id)
                .and_then(|state| match &state.page {
                    PageState::Failed { error } => Some(error.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let retry_id = plugin_id.clone();
            return col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(BG))
                .border_1()
                .border_color(rgb(LINE))
                .child(
                    div()
                        .text_color(rgb(0xff8989))
                        .whitespace_normal()
                        .child(format!("扩展页面加载失败：{error}")),
                )
                .child(Self::segment(
                    cx,
                    SharedString::from(format!("extension-retry-{}", plugin.id)),
                    "重试",
                    false,
                    true,
                    move |s, _, _| s.retry_extension_page(&retry_id),
                ));
        }
        let page = match self
            .plugins
            .extensions
            .states
            .get(&plugin_id)
            .map(|state| &state.page)
        {
            Some(PageState::Ready(page)) => page.clone(),
            _ => return col(),
        };
        let selected_map = self
            .plugins
            .extensions
            .states
            .get(&plugin_id)
            .map(|state| state.selected_requests.clone())
            .unwrap_or_default();
        let selected_requests = selected_request_templates(&page, &selected_map);
        for request in &selected_requests {
            self.ensure_extension_inputs(&plugin_id, request, window, cx);
        }
        let state_snapshot = self
            .plugins
            .extensions
            .states
            .get(&plugin_id)
            .map(|state| {
                (
                    state.execute.as_ref().map(|run| run.label.clone()),
                    state.outcome.clone(),
                    state.pending_confirm.is_some(),
                    state.message.clone(),
                )
            });
        let (executing_label, outcome, pending_confirm, message) =
            state_snapshot.unwrap_or((None, None, false, None));
        let execution_available = self.extension_generation(&plugin_id).is_some();
        let host_present = self.plugins.host.is_some();
        let host_running = self.plugins.running_for(&plugin_id);
        let idle = active
            && !self.plugins.busy
            && host_present
            && !host_running
            && executing_label.is_none()
            && !pending_confirm;
        let can_run = idle && execution_available;
        let mut body = col().gap_2();
        if let Some(note) = self.extension_detection_note(plugin) {
            body = body.child(note);
        }
        if !execution_available {
            body = body.child(muted("连接串口后可执行操作；扩展页面描述和帧预览仍可用。"));
        }
        if let Some(message) = message {
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0xf1c27d))
                    .whitespace_normal()
                    .child(message),
            );
        }
        if !page.quick_actions.is_empty() {
            body = body.child(self.extension_quick_section(
                cx,
                plugin,
                &page.quick_actions,
                can_run,
            ));
        }
        for (card_title, templates) in request_groups(&page) {
            let Some(first) = templates.first().copied() else {
                continue;
            };
            let group_key = request_card_key(first);
            let request_id = selected_map
                .get(&group_key)
                .map(String::as_str)
                .filter(|id| templates.iter().any(|template| template.id == *id))
                .unwrap_or(first.id.as_str());
            let Some(request) = templates
                .iter()
                .find(|template| template.id == request_id)
                .copied()
                .cloned()
            else {
                continue;
            };
            let mut request_card = col()
                .gap_2()
                .p_2()
                .rounded_md()
                .bg(rgb(BG))
                .border_1()
                .border_color(rgb(LINE));
            let header_actions: Vec<&SerialRequestAction> = request
                .actions
                .iter()
                .filter(|action| action.header)
                .collect();
            let has_header_actions = !header_actions.is_empty();
            if card_title.is_some() || has_header_actions {
                let title = card_title
                    .clone()
                    .unwrap_or_else(|| request.label.clone());
                let mut header = row()
                    .w_full()
                    .items_center()
                    .gap_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title));
                if has_header_actions {
                    header = header.child(div().flex_1());
                    for action in header_actions.iter().copied() {
                        header = header.child(self.extension_request_action_button(
                            cx,
                            &plugin_id,
                            &request.id,
                            action,
                            can_run,
                            false,
                        ));
                    }
                }
                request_card = request_card.child(header);
            }
            if templates.len() > 1 {
                let mut selector = row().flex_wrap().items_stretch().gap_1();
                for template in templates.iter().copied() {
                    let request_key = template.id.clone();
                    let selected = template.id == request.id;
                    let key = plugin.id.clone();
                    selector = selector.child(
                        Self::segment(
                            cx,
                            SharedString::from(format!(
                                "extension-request-{}-{}",
                                plugin.id, template.id
                            )),
                            template.label.clone(),
                            selected,
                            true,
                            move |s, _, _| {
                                s.select_extension_request(&key, &request_key);
                            },
                        )
                        .w(px(96.))
                        .flex_auto()
                        .min_w_0()
                        .h_auto()
                        .min_h(px(24.))
                        .py(px(2.))
                        .whitespace_normal(),
                    );
                }
                request_card = request_card.child(selector);
            } else if card_title.is_none() && !has_header_actions {
                request_card = request_card.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(request.label.clone()),
                );
            }
            if !request.description.trim().is_empty() {
                request_card = request_card
                    .child(muted(request.description.clone()).whitespace_normal());
            }
            let row_actions: Vec<&SerialRequestAction> = request
                .actions
                .iter()
                .filter(|action| action.row.is_some() && !action.header)
                .collect();
            if !row_actions.is_empty() {
                request_card = request_card.child(self.extension_action_rows(
                    cx,
                    &plugin_id,
                    &request.id,
                    row_actions,
                    can_run,
                ));
            }
            let values = self
                .plugins
                .extensions
                .states
                .get(&plugin_id)
                .and_then(|state| state.drafts.get(&request.id))
                .map(|draft| draft.values.clone())
                .unwrap_or_else(|| request.initial_values());
            let mut fields = row().flex_wrap().items_start().gap(px(6.));
            for field in request.visible_fields(&values) {
                fields = fields.child(self.extension_field_control(
                    cx,
                    &plugin_id,
                    &request.id,
                    field,
                    &values,
                    active,
                ));
            }
            if request.fields.is_empty() {
                if request.actions.is_empty() && request.table.is_none() {
                    request_card = request_card.child(muted("该请求没有输入参数。"));
                }
            } else {
                request_card = request_card.child(fields);
            }
            if let Some(table) = request.table.as_ref() {
                request_card = request_card.child(self.extension_table_card(
                    cx,
                    &plugin_id,
                    &request.id,
                    table,
                    can_run,
                ));
            }
            let has_preview =
                self.extension_preview_available(&plugin_id) && request.preview;
            let draft_snapshot = self
                .plugins
                .extensions
                .states
                .get(&plugin_id)
                .and_then(|state| state.drafts.get(&request.id))
                .map(|draft| draft.clone_preview_state());
            if let Some((preview_result, preview_error, waiting)) = draft_snapshot.clone()
                && has_preview
            {
                let mut preview_card = col()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(
                        row()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("帧预览"))
                            .child(div().flex_1())
                            .child(muted(if !active {
                                "未激活"
                            } else if waiting {
                                "更新中…"
                            } else {
                                "HEX"
                            }))
                            .when_some(
                                preview_result.as_ref().filter(|p| {
                                    active
                                        && !waiting
                                        && preview_error.is_none()
                                        && p.valid
                                        && !p.hex.is_empty()
                                }),
                                |header, preview| {
                                    let copy = preview.hex.clone();
                                    header.child(Self::segment(
                                        cx,
                                        SharedString::from(format!(
                                            "extension-copy-preview-{}",
                                            plugin.id
                                        )),
                                        "复制",
                                        false,
                                        true,
                                        move |s, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy.clone(),
                                            ));
                                            s.message = "已复制帧预览".into();
                                        },
                                    ))
                                },
                            ),
                    );
                if !active {
                    preview_card = preview_card.child(muted("激活后自动生成帧预览。"));
                } else if waiting {
                    preview_card = preview_card.child(muted("正在生成帧预览…"));
                } else if let Some(error) = preview_error {
                    preview_card = preview_card.child(
                        div()
                            .text_color(rgb(0xff8989))
                            .whitespace_normal()
                            .child(error),
                    );
                } else if let Some(preview) = &preview_result {
                    if preview.valid {
                        if !preview.title.trim().is_empty() || !preview.summary.trim().is_empty() {
                            preview_card = preview_card
                                .child(muted(format!("{} · {}", preview.title, preview.summary)));
                        }
                        preview_card = preview_card.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .font_family("Consolas")
                                .text_size(px(12.))
                                .whitespace_normal()
                                .child(preview.hex.clone()),
                        );
                    } else {
                        preview_card = preview_card.child(
                            div()
                                .text_color(rgb(0xff8989))
                                .whitespace_normal()
                                .child(format!("参数无效 · {}", preview.error)),
                        );
                    }
                } else {
                    preview_card = preview_card.child(muted("修改参数后自动生成帧预览。"));
                }
                request_card = request_card.child(preview_card);
            }
            let preview_ready = if has_preview {
                draft_snapshot
                    .as_ref()
                    .is_some_and(|(result, error, waiting)| {
                        !waiting && error.is_none() && result.as_ref().is_some_and(|p| p.valid)
                    })
            } else {
                true
            };
            let show_submit = !request.fields.is_empty()
                || !request.submit_label.trim().is_empty()
                || (request.actions.is_empty() && request.table.is_none());
            let footer_actions: Vec<&SerialRequestAction> = request
                .actions
                .iter()
                .filter(|action| !action.header && action.row.is_none())
                .collect();
            if show_submit || !footer_actions.is_empty() {
                let submit_enabled = can_run && preview_ready;
                let submit_label = if request.submit_label.trim().is_empty() {
                    "发送请求".to_string()
                } else {
                    request.submit_label.clone()
                };
                let submit_plugin = plugin_id.clone();
                let submit_request = request.id.clone();
                let submit_id = SharedString::from(format!(
                    "extension-submit-{}-{}",
                    plugin.id, request.id
                ));
                let submit_hint = if !active {
                    Some("请先激活扩展")
                } else if !execution_available {
                    Some("请先连接串口")
                } else if has_preview && !preview_ready {
                    Some("等待有效帧预览")
                } else if executing_label.is_some() {
                    Some("执行中")
                } else if pending_confirm {
                    Some("请先确认或取消当前操作")
                } else {
                    None
                };
                let mut footer = row().gap_2().flex_wrap().items_center();
                for action in footer_actions {
                    footer = footer.child(self.extension_request_action_button(
                        cx,
                        &plugin_id,
                        &request.id,
                        action,
                        can_run,
                        true,
                    ));
                }
                if show_submit {
                    footer = footer.child(
                        Self::segment(
                            cx,
                            submit_id,
                            submit_label,
                            true,
                            submit_enabled,
                            move |s, _, _| {
                                s.request_extension_submit(&submit_plugin, &submit_request)
                            },
                        )
                        .h(px(30.))
                        .px_3(),
                    );
                    if let Some(hint) = submit_hint {
                        footer = footer.child(muted(hint));
                    }
                }
                request_card = request_card.child(footer);
            }
            body = body.child(request_card);
        }
        if ext.observe && active {
            body = body.child(self.observer_card(&plugin_id));
        }
        let outcome_present = outcome.is_some();
        if !outcome_present
            && let Some(label) = executing_label.as_deref()
        {
            let cancel_id = plugin_id.clone();
            body = body.child(
                row()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(muted(format!("正在执行… {label}")))
                    .child(div().flex_1())
                    .child(Self::segment(
                        cx,
                        SharedString::from(format!("extension-cancel-{}", plugin.id)),
                        "取消运行",
                        false,
                        true,
                        move |s, _, _| s.cancel_extension_run(&cancel_id),
                    )),
            );
        }
        if let Some(outcome) = outcome {
            let outcome_executing = executing_label.as_deref();
            match outcome {
                Ok(result) => {
                    body = body.child(self.extension_result_card(
                        cx,
                        &plugin_id,
                        &result,
                        outcome_executing,
                    ));
                }
                Err(error) => {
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
                                    .h(px(22.))
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("最近响应"),
                                    )
                                    .child(div().flex_1())
                                    .child(self.extension_outcome_status(
                                        cx,
                                        &plugin_id,
                                        outcome_executing,
                                        false,
                                    )),
                            )
                            .child(
                                div()
                                    .text_color(rgb(0xff8989))
                                    .whitespace_normal()
                                    .child(format!("执行失败 · {error}")),
                            ),
                    );
                }
            }
        }
        let open_id = plugin.id.clone();
        body = body.child(
            row()
                .pt_1()
                .flex_wrap()
                .child(
                    muted(format!("{} · {}", plugin.id, plugin.version))
                        .max_w_full()
                        .truncate(),
                )
                .child(div().flex_1())
                .child(Self::segment(
                    cx,
                    SharedString::from(format!("extension-open-tab-{}", plugin.id)),
                    "打开插件页 ↗",
                    false,
                    !self.plugins.busy,
                    move |s, _, cx| s.navigate(Page::Plugin(open_id.clone()), cx),
                )),
        );
        body
    }

    pub(crate) fn activate_detected_extensions(&mut self, detected: &[String]) -> bool {
        let mut recognized = false;
        let mut first = None;
        for id in detected {
            if self.extension_available(id) && self.plugins.extensions.detected.insert(id.clone()) {
                recognized = true;
                if first.is_none() {
                    first = Some(id.clone());
                }
            }
        }
        if !recognized {
            return false;
        }
        // Detection only opens the extension panel and focuses an inactive tab;
        // serial execution and decoding still require explicit activation.
        if self.plugins.extensions.selected.is_none() {
            self.plugins.extensions.selected = first;
        }
        self.auto_open_extensions();
        true
    }

    fn observer_card(&self, id: &str) -> Div {
        let Some(state) = self.plugins.extensions.state(id) else {
            return col();
        };
        let observer = &state.observer;
        let status = if let Some(error) = &observer.error {
            format!("观察失败 · {error}")
        } else if observer.generation.is_none() {
            "等待连接串口 · 可离线编辑".into()
        } else if self.plugins.host.as_ref().is_some_and(|host| host.observing(id)) {
            format!("只读观察中 · {}", self.terminal_port.as_deref().unwrap_or(&self.config.port))
        } else {
            "观察已停止 · 重新激活扩展可重试".into()
        };
        let title = observer
            .panel
            .as_ref()
            .map(|panel| panel.title.clone())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "当前队列与播放信息".into());
        let mut card = col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().flex_1())
                    .child(muted(status).text_size(px(11.)).whitespace_normal()),
            );
        if let Some(panel) = &observer.panel {
            for [name, value] in &panel.rows {
                card = card.child(
                    row()
                        .items_start()
                        .gap_2()
                        .child(
                            div()
                                .w(px(84.))
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(rgb(DIM))
                                .whitespace_normal()
                                .child(name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(rgb(TEXT))
                                .whitespace_normal()
                                .child(value.clone()),
                        ),
                );
            }
            for line in &panel.logs {
                card = card.child(muted(line.clone()).text_size(px(12.)).whitespace_normal());
            }
        }
        card
    }

    fn extension_dialog_overlay(
        &mut self,
        plugin: &Plugin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let plugin_id = plugin.id.clone();
        let dialog = {
            let state = self.plugins.extensions.states.get(&plugin_id)?;
            let dialog_id = state.open_dialog.clone()?;
            let PageState::Ready(page) = &state.page else {
                return None;
            };
            page.dialogs
                .iter()
                .find(|dialog| dialog.id == dialog_id)
                .cloned()?
        };
        self.ensure_extension_inputs(&plugin_id, &dialog, window, cx);
        let active = self.plugins.extensions.is_active(&plugin_id);
        let values = self
            .plugins
            .extensions
            .states
            .get(&plugin_id)
            .and_then(|state| state.drafts.get(&dialog.id))
            .map(|draft| draft.values.clone())
            .unwrap_or_else(|| dialog.initial_values());
        let state_snapshot = self
            .plugins
            .extensions
            .states
            .get(&plugin_id)
            .map(|state| {
                let outcome_error = match &state.outcome {
                    Some(Err(error)) => Some(error.clone()),
                    _ => None,
                };
                (
                    state.execute.as_ref().map(|run| run.label.clone()),
                    outcome_error,
                    state.message.clone(),
                )
            })
            .unwrap_or((None, None, None));
        let (executing_label, outcome_error, message) = state_snapshot;
        let host_present = self.plugins.host.is_some();
        let host_running = self.plugins.running_for(&plugin_id);
        let can_submit = active
            && !self.plugins.busy
            && host_present
            && !host_running
            && executing_label.is_none()
            && self.extension_generation(&plugin_id).is_some();
        let mut card = col()
            .gap_2()
            .w_full()
            .max_w(px(360.))
            .p_3()
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .shadow_lg()
            .child(
                row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(dialog.label.clone()),
                    )
                    .child(div().flex_1())
                    .when_some(executing_label.clone(), |d, label| {
                        d.child(muted(format!("执行中… {label}")))
                    }),
            );
        if !dialog.description.trim().is_empty() {
            card = card.child(muted(dialog.description.clone()).whitespace_normal());
        }
        if !active {
            card = card.child(
                muted("当前扩展未激活：点击标签上的扩展图标激活后即可编辑参数并执行操作。")
                    .text_color(rgb(0xf1c27d))
                    .whitespace_normal(),
            );
        }
        if let Some(message) = message {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0xf1c27d))
                    .whitespace_normal()
                    .child(message),
            );
        }
        if !dialog.fields.is_empty() {
            let mut fields = row().flex_wrap().items_start().gap(px(6.));
            for field in dialog.visible_fields(&values) {
                fields = fields.child(self.extension_field_control(
                    cx,
                    &plugin_id,
                    &dialog.id,
                    field,
                    &values,
                    active,
                ));
            }
            card = card.child(fields);
        }
        if let Some(error) = outcome_error {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0xff8989))
                    .whitespace_normal()
                    .child(format!("执行失败 · {error}")),
            );
        }
        let cancel_id = plugin_id.clone();
        let cancel_run_id = plugin_id.clone();
        let submit_id = plugin_id.clone();
        let dialog_id = dialog.id.clone();
        let submit_label = if dialog.submit_label.trim().is_empty() {
            "提交".to_string()
        } else {
            dialog.submit_label.clone()
        };
        let mut buttons = row().w_full().justify_end().items_center().gap_2();
        if executing_label.is_some() {
            buttons = buttons.child(Self::segment(
                cx,
                SharedString::from(format!("extension-dialog-cancel-run-{}", plugin.id)),
                "取消运行",
                false,
                true,
                move |s, _, _| s.cancel_extension_run(&cancel_run_id),
            )
            .h(px(26.))
            .px(px(8.)));
        }
        buttons = buttons
            .child(Self::segment(
                cx,
                SharedString::from(format!("extension-dialog-cancel-{}", plugin.id)),
                "取消",
                false,
                executing_label.is_none(),
                move |s, _, _| s.cancel_extension_dialog(&cancel_id),
            ))
            .child(Self::segment(
                cx,
                SharedString::from(format!("extension-dialog-submit-{}", plugin.id)),
                submit_label,
                true,
                can_submit,
                move |s, _, _| s.request_extension_dialog_submit(&submit_id, &dialog_id),
            )
            .h(px(26.))
            .px(px(8.)));
        card = card.child(buttons);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .bg(rgba(0x000000cc))
                .occlude()
                .child(card),
        )
    }

    pub(crate) fn extension_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.sanitize_extension_selection();
        let available: Vec<(Plugin, SerialExtensions)> = self
            .plugins
            .extension_plugins()
            .filter(|(plugin, ext)| self.extension_visible(plugin) && ext.valid())
            .map(|(plugin, ext)| (plugin.clone(), ext.clone()))
            .collect();
        if available.is_empty() {
            return col()
                .flex_1()
                .p_3()
                .gap_2()
                .child(muted("当前串口没有可用的扩展插件。"));
        }
        let tabs = self.extension_tabs(cx, &available);
        let selected = self
            .plugins
            .extensions
            .selected
            .clone()
            .and_then(|id| {
                available
                    .iter()
                    .find(|(plugin, _)| plugin.id == id)
                    .cloned()
            })
            .or_else(|| available.first().cloned());
        let header = selected
            .as_ref()
            .map(|(plugin, _)| self.extension_plugin_header(plugin));
        let scroll_handle = selected
            .as_ref()
            .map(|(plugin, _)| {
                self.plugins
                    .extensions
                    .state_mut(&plugin.id)
                    .scroll
                    .clone()
            })
            .unwrap_or_default();
        let mut content = col().gap_2();
        let mut dialog_plugin: Option<Plugin> = None;
        if let Some((plugin, ext)) = selected {
            if let Some(message) = &self.plugins.extensions.message {
                content = content.child(muted(message.clone()).whitespace_normal());
            }
            let detail = if ext.describe.is_some() {
                if self.plugins.extensions.is_active(&plugin.id) {
                    dialog_plugin = Some(plugin.clone());
                    self.extension_page_view(cx, &plugin, &ext, window)
                } else {
                    div().child(self.extension_inactive_card(cx, &plugin))
                }
            } else {
                self.extension_no_page_view(&plugin)
            };
            content = content.child(detail);
        }
        let overlay = if let Some(plugin) = dialog_plugin.as_ref() {
            if let Some(overlay) = self.extension_dialog_overlay(plugin, window, cx) {
                Some(overlay)
            } else {
                self.extension_confirm_overlay(plugin, cx)
            }
        } else {
            None
        };
        let mut base = col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(tabs);
        if let Some(header) = header {
            base = base.child(header);
        }
        base = base.child(
            div()
                .id("extension-panel-scroll")
                .track_scroll(&scroll_handle)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .px_2()
                .pt_2()
                .pb_2()
                .child(content),
        );
        let mut root = div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(base);
        if let Some(overlay) = overlay {
            root = root.child(overlay);
        }
        root
    }
}

#[cfg(test)]
mod layout_tests {
    use super::{QUICK_WIDTH, SerialFieldKind, field_width, plugin_icon_path, quick_icon};

    #[test]
    fn card_widths_allow_readable_rows() {
        // 5px splitter, two levels of 8px compact padding and the card border.
        let inner = |pane: f32| pane - 5. - 4. * 8. - 2.;
        let columns = |pane| ((inner(pane) + 6.) / (QUICK_WIDTH + 6.)).floor() as usize;
        assert_eq!([280., 320., 520.].map(columns), [1, 2, 3]);
        let pair = field_width(SerialFieldKind::Hex) + 6. + field_width(SerialFieldKind::Select);
        assert!(inner(320.) < pair && pair <= inner(520.));
        assert!(field_width(SerialFieldKind::Bytes) > inner(320.));
        let numbers = field_width(SerialFieldKind::Number) * 2. + 6.;
        assert!(numbers <= inner(280.), "two compact number fields fit one row");
    }

    #[test]
    fn plugin_and_shortcut_icons_resolve_to_bundled_assets() {
        for name in ["info", "cpu", "search", "refresh", "grid", "upload", "download", "plus", "trash", "volume-2"] {
            let path = quick_icon(Some(name));
            assert_ne!(path, "icons/zap.svg", "{name}");
            assert!(
                gpui::AssetSource::load(&crate::AppAssets, &path)
                    .unwrap()
                    .is_some()
            );
        }
        assert_eq!(quick_icon(Some("missing-icon-123")), quick_icon(None));
        assert!(
            gpui::AssetSource::load(&crate::AppAssets, &quick_icon(None))
                .unwrap()
                .is_some()
        );
        assert_eq!(plugin_icon_path(Some("voice")), "icons/voice.svg");
        assert_eq!(plugin_icon_path(Some("missing-icon-123")), "icons/plug-zap.svg");
        assert!(
            gpui::AssetSource::load(&crate::AppAssets, &plugin_icon_path(Some("voice")))
                .unwrap()
                .is_some()
        );
    }
}

#[cfg(test)]
impl Desktop {
    /// Native smoke helper: activate the fixture extension, wait for its dynamic
    /// page and preview, invoke a quick action, then confirm the structured outcome.
    pub(crate) fn smoke_query_ready(&mut self, _cx: &mut Context<Self>) -> bool {
        const DEMO: &str = "test.extension";
        if !self.extension_available(DEMO) {
            return true;
        }
        if !self.plugins.extensions.is_active(DEMO) {
            self.toggle_extension(DEMO);
            return false;
        }
        let Some(state) = self.plugins.extensions.state(DEMO) else {
            return false;
        };
        let PageState::Ready(page) = &state.page else {
            return false;
        };
        assert!(page.requests.iter().any(|request| request.id == "demo_request"));
        let selected = selected_request_templates(page, &state.selected_requests)
            .into_iter()
            .next()
            .map(|request| request.id)
            .unwrap_or_default();
        if let Some(draft) = state.drafts.get(&selected)
            && selected == "demo_request"
            && (draft.preview_inflight.is_some()
                || draft.preview_due.is_some()
                || draft.preview_result.is_none())
        {
            return false;
        }
        if state.outcome.is_none() {
            if state.execute.is_none() {
                if state.pending_confirm.is_some() {
                    self.confirm_extension_pending(DEMO);
                } else {
                    self.request_extension_quick(DEMO, "quick_status");
                }
            }
            return false;
        }
        let outcome = state
            .outcome
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .expect("demo extension quick outcome");
        assert!(outcome.summary.contains("[模拟] 扩展操作完成"));
        assert!(outcome
            .fields
            .iter()
            .any(|field| field.name == "status" && field.value == "运行"));
        true
    }
}

impl RequestDraft {
    fn clone_preview_state(&self) -> (Option<SerialPreviewResult>, Option<String>, bool) {
        (
            self.preview_result.clone(),
            self.preview_error.clone(),
            self.preview_inflight.is_some() || self.preview_due.is_some(),
        )
    }
}

#[core::prelude::v1::test]
fn extension_toggle_allows_multiple_active_and_is_reversible() {
    let mut extensions = Extensions::default();
    assert!(!extensions.is_active("test.a"));
    extensions.active.insert("test.a".into());
    extensions.active.insert("test.b".into());
    assert!(extensions.is_active("test.a"));
    assert!(extensions.is_active("test.b"));
    extensions.active.remove("test.a");
    assert!(!extensions.is_active("test.a"));
    assert!(extensions.is_active("test.b"));
}

    #[core::prelude::v1::test]
fn request_card_groups_keep_order_and_selection() {
    fn request(id: &str, card: Option<&str>) -> SerialRequestTemplate {
        SerialRequestTemplate {
            id: id.into(),
            card: card.map(str::to_owned),
            label: id.into(),
            description: String::new(),
            submit_label: "Run".into(),
            confirm: None,
            preview: false,
            fields: vec![],
            actions: vec![],
            table: None,
        }
    }
    let page = SerialPage {
        version: 1,
        title: "Cards".into(),
        description: "demo".into(),
        quick_actions: vec![],
        requests: vec![
            request("settings", Some("TTS 设定")),
            request("manage", Some("方案")),
            request("edit", Some("方案")),
            request("plain", None),
        ],
        dialogs: vec![],
    };
    assert!(page.valid());
    let groups = request_groups(&page);
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0].0.as_deref(), Some("TTS 设定"));
    assert_eq!(groups[0].1.len(), 1);
    assert_eq!(groups[1].0.as_deref(), Some("方案"));
    assert_eq!(groups[1].1.len(), 2);
    assert_eq!(groups[2].0, None);

    let mut selected = BTreeMap::new();
    selected.insert("方案".into(), "edit".into());
    let ids: Vec<String> = selected_request_templates(&page, &selected)
        .into_iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(ids, vec!["settings", "edit", "plain"]);
}

#[core::prelude::v1::test]
fn extension_page_initialization_preserves_request_defaults_and_preview_schedule() {
    let page = SerialPage {
        version: 1,
        title: "Test".into(),
        description: "demo".into(),
        quick_actions: vec![SerialQuickAction {
            id: "ping".into(),
            label: "Ping".into(),
            icon: None,
            description: String::new(),
            confirm: None,
        }],
        requests: vec![SerialRequestTemplate {
            id: "read".into(),
            card: None,
            label: "Read".into(),
            description: String::new(),
            submit_label: "Send".into(),
            confirm: None,
            preview: true,
            fields: vec![SerialRequestField {
                id: "count".into(),
                label: "Count".into(),
                kind: SerialFieldKind::Number,
                default: "2".into(),
                placeholder: String::new(),
                options: vec![],
                min: Some(1),
                max: Some(10),
                step: None,
                visible_when: vec![],
            }],
            actions: vec![],
            table: None,
        }],
        dialogs: vec![],
    };
    assert!(page.valid());
    let mut extensions = Extensions::default();
    extensions.initialize_page("test.a", page, true);
    let state = extensions.state("test.a").unwrap();
    assert_eq!(state.selected_requests.get(""), Some(&"read".to_string()));
    let draft = state.drafts.get("read").unwrap();
    assert_eq!(draft.values["count"], "2");
    assert!(draft.preview_due.is_some());
}

#[core::prelude::v1::test]
fn quiet_refresh_preserves_page_state_and_drafts() {
    let page = SerialPage {
        version: 1,
        title: "TTS".into(),
        description: String::new(),
        quick_actions: vec![],
        requests: vec![SerialRequestTemplate {
            id: "settings".into(),
            card: Some("TTS 设定".into()),
            label: "TTS 设定".into(),
            description: String::new(),
            submit_label: "保存设置".into(),
            confirm: None,
            preview: false,
            fields: vec![SerialRequestField {
                id: "rate".into(),
                label: "语速".into(),
                kind: SerialFieldKind::Number,
                default: "0".into(),
                placeholder: String::new(),
                options: vec![],
                min: Some(-10),
                max: Some(10),
                step: None,
                visible_when: vec![],
            }],
            actions: vec![],
            table: None,
        }],
        dialogs: vec![],
    };
    let mut extensions = Extensions::default();
    extensions.initialize_page("test.tts", page.clone(), false);
    let state = extensions.state_mut("test.tts");
    state
        .drafts
        .get_mut("settings")
        .unwrap()
        .values
        .insert("rate".into(), "7".into());
    state.refresh_requested = true;
    let mut updated = page;
    updated.title = "TTS refreshed".into();
    updated.requests[0].fields[0].default = "3".into();
    extensions.apply_quiet_page("test.tts", updated, false);
    let state = extensions.state("test.tts").unwrap();
    match &state.page {
        PageState::Ready(page) => assert_eq!(page.title, "TTS refreshed"),
        _ => panic!("page should remain ready during quiet refresh"),
    }
    assert_eq!(state.drafts["settings"].values["rate"], "7");
    assert_eq!(state.selected_requests.get("TTS 设定"), Some(&"settings".to_string()));
    assert!(!state.refresh_requested);
    assert!(state.refresh_token.is_none());
}

#[core::prelude::v1::test]
fn execute_table_updates_patch_cells_and_actions_in_place() {
    use rustcom_plugin_host::{SerialActionStateUpdate, SerialTableColumn, SerialTableRow};
    let action = SerialRequestAction {
        id: "toggle_0".into(),
        label: "启用".into(),
        icon: Some("toggle-right".into()),
        selected: true,
        dialog: None,
        trailing: false,
        reload: false,
        row: None,
        confirm: None,
        header: false,
        icon_only: true,
        primary: false,
    };
    let mut page = SerialPage {
        version: 1,
        title: "TTS".into(),
        description: String::new(),
        quick_actions: vec![],
        requests: vec![SerialRequestTemplate {
            id: "scheme_panel".into(),
            card: Some("方案".into()),
            label: "方案".into(),
            description: String::new(),
            submit_label: String::new(),
            confirm: None,
            preview: false,
            fields: vec![],
            actions: vec![],
            table: Some(SerialRequestTable {
                title: "规则列表".into(),
                columns: vec![
                    SerialTableColumn {
                        id: "no".into(),
                        label: "序号".into(),
                        width: Some(32),
                        mono: true,
                    },
                    SerialTableColumn {
                        id: "speech".into(),
                        label: "播放内容".into(),
                        width: None,
                        mono: false,
                    },
                ],
                rows: vec![SerialTableRow {
                    id: "rule_0".into(),
                    cells: vec!["1".into(), "网络正常".into()],
                    disabled: false,
                    actions: vec![action],
                }],
                empty: String::new(),
                actions: vec![],
            }),
        }],
        dialogs: vec![],
    };
    assert!(page.valid());
    let updates = vec![SerialTableRowUpdate {
        request: "scheme_panel".into(),
        row: "rule_0".into(),
        disabled: Some(true),
        cells: vec!["1".into(), "电源断开".into()],
        actions: vec![SerialActionStateUpdate {
            id: "toggle_0".into(),
            selected: false,
        }],
    }];
    assert!(apply_table_updates(&mut page, &updates));
    let row = &page.requests[0].table.as_ref().unwrap().rows[0];
    assert!(row.disabled);
    assert_eq!(row.cells[1], "电源断开");
    assert!(!row.actions[0].selected);
    assert!(!apply_table_updates(&mut page, &updates));
    assert!(!apply_table_updates(
        &mut page,
        &[SerialTableRowUpdate {
            request: "scheme_panel".into(),
            row: "rule_9".into(),
            disabled: Some(false),
            cells: vec![],
            actions: vec![],
        }]
    ));
}

#[core::prelude::v1::test]
fn extension_tab_label_prefers_tab_then_loaded_page_title() {
    let plugin = Plugin {
        id: "test.observer".into(),
        name: "内容识别".into(),
        description: String::new(),
        short_name: None,
        icon: None,
        icon_svg: None,
        version: "0.1.0".into(),
        source: "test".into(),
        enabled: true,
        commands: vec![],
        capabilities: vec![],
        services: vec![],
        inspector: vec![],
        settings: vec![],
        settings_title: None,
        mcp: vec![],
        tab: None,
        groups: vec![],
        serial_extensions: None,
        ui_presentation: rustcom_plugin_host::UiPresentation::Schema,
        contributes: None,
        ui: None,
    };
    assert_eq!(extension_tab_label(&plugin, None), "内容识别");
    let ready = PageState::Ready(SerialPage {
        version: 1,
        title: "内容播报".into(),
        description: String::new(),
        quick_actions: vec![],
        requests: vec![],
        dialogs: vec![],
    });
    assert_eq!(extension_tab_label(&plugin, Some(&ready)), "内容播报");
    assert_eq!(
        extension_tab_label(&plugin, Some(&PageState::Unloaded)),
        "内容识别"
    );
    let mut with_tab = plugin.clone();
    with_tab.tab = Some("短名".into());
    assert_eq!(extension_tab_label(&with_tab, Some(&ready)), "短名");
    let mut with_short_name = plugin.clone();
    with_short_name.short_name = Some("TTS".into());
    assert_eq!(
        extension_tab_label(&with_short_name, Some(&PageState::Unloaded)),
        "TTS"
    );
    assert_eq!(
        extension_tab_label(&with_short_name, Some(&ready)),
        "TTS"
    );
    let mut both = with_short_name;
    both.tab = Some("设置".into());
    assert_eq!(extension_tab_label(&both, Some(&ready)), "设置");
}
