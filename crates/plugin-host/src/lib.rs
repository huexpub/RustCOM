//! Local, opt-in process plugins. No serial API is exposed in protocol v1.
mod serial;
pub use rustcom_plugin_api::{
    MAX_DECODE_BYTES, MAX_EXTENSION_FRAME_BYTES, SERIAL_DECODE_VERSION, SERIAL_DESCRIPTOR_VERSION,
    SERIAL_EXTENSION_INPUT_VERSION, SERIAL_EXECUTE_VERSION, SERIAL_PAGE_VERSION,
    SERIAL_PREVIEW_VERSION, SerialDecode, SerialDecodeField, SerialDecodeInput,
    SerialDecodeResult, SerialDetection, SerialExecuteResult, SerialExtensionInput,
    SerialExtensionKind, SerialExtensions, SerialFieldCondition, SerialFieldKind, SerialPage,
    SerialPreviewResult,
    SerialQuickAction, SerialRequestAction, SerialRequestField, SerialRequestTable,
    SerialRequestTemplate, SerialResultField, SerialActionStateUpdate, SerialTableColumn,
    SerialTableRow, SerialTableRowUpdate,
    SerialSelectOption, SerialUsbMatch, UiAction, UiActionContribution, UiConnectionState,
    UiContributions, UiDataBits, UiDocument, UiFlowControl, UiHighlightRule, UiHostAction,
    UiHostState, UiKeyValue, UiNode, UiParity, UiPortOption, UiPresentation, UiSearchHit,
    UiSidebarPanel, UiSlot, UiStopBits, UiTabContribution, UiTabItem, UiThemeMode, UiTone,
};
mod jobs;
pub mod package;
pub mod updates;
pub use package::{BUILT_IN_PUBLISHER_KEY, PACKAGE_PLATFORM, PackagePreview, PermissionChanges};
mod process;
use jobs::{Job, Task};
use rustcom_core::Access;
pub use rustcom_plugin_api::Panel;
use std::collections::HashMap;
use std::fs;
use std::thread::JoinHandle;
mod registry;
use registry::{Entry, PackageRecord, RollbackTarget};
use rustcom_plugin_api::MAX_INPUT;
pub use rustcom_plugin_api::{
    Command, Field, FieldKind, Group, McpToolSpec, SettingKind, SettingOption, SettingSpec,
};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionJob {
    Describe(u64),
    Preview(u64),
    Execute { token: u64, generation: u64, offline: bool },
}

#[derive(Clone, Debug)]
pub enum ExtensionOutcome {
    Page {
        plugin: String,
        token: u64,
        result: Result<SerialPage, String>,
    },
    Preview {
        plugin: String,
        token: u64,
        result: Result<SerialPreviewResult, String>,
    },
    Execute {
        plugin: String,
        token: u64,
        generation: u64,
        result: Result<SerialExecuteResult, String>,
    },
}

impl ExtensionOutcome {
    pub fn plugin(&self) -> &str {
        match self {
            Self::Page { plugin, .. }
            | Self::Preview { plugin, .. }
            | Self::Execute { plugin, .. } => plugin,
        }
    }
}

#[derive(Clone)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub description: String,
    pub short_name: Option<String>,
    pub icon: Option<String>,
    pub icon_svg: Option<String>,
    pub version: String,
    pub source: String,
    pub enabled: bool,
    pub commands: Vec<Command>,
    pub capabilities: Vec<String>,
    pub services: Vec<String>,
    pub inspector: Vec<String>,
    pub settings: Vec<SettingSpec>,
    pub settings_title: Option<String>,
    pub mcp: Vec<McpToolSpec>,
    /// Dedicated navigation-page label. `None` means the plugin has no own page.
    pub tab: Option<String>,
    pub groups: Vec<Group>,
    pub serial_extensions: Option<SerialExtensions>,
    pub ui_presentation: UiPresentation,
    pub contributes: Option<UiContributions>,
    pub ui: Option<UiDocument>,
}
pub struct Update {
    pub plugin: String,
    pub generation: u64,
    pub panel: Panel,
    pub observer: bool,
}
#[derive(Clone, Debug)]
pub struct DecodeOutcome {
    pub plugin: String,
    pub token: u64,
    pub result: Result<SerialDecodeResult, String>,
}
#[derive(Clone, Debug)]
pub enum RuntimeUiEvent {
    Schema {
        plugin: String,
        registration: String,
        schema: UiDocument,
    },
    Window {
        plugin: String,
        handle: u64,
    },
    Command {
        plugin: String,
        request: u64,
        command: String,
        input: String,
    },
    HostAction {
        plugin: String,
        request: u64,
        action: UiHostAction,
    },
    SearchResult {
        plugin: String,
        request: u64,
        total: usize,
        hits: Vec<UiSearchHit>,
        error: Option<String>,
    },
    Error {
        plugin: String,
        message: String,
    },
}

struct UiJob {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    requests: tokio::sync::mpsc::UnboundedSender<process::UiEventRequest>,
    updates: std::sync::mpsc::Receiver<RuntimeUiEvent>,
    worker: Option<JoinHandle<()>>,
}

impl UiJob {
    fn cancel(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }

    fn join(mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
pub struct Host {
    path: PathBuf,
    desktop: bool,
    entries: Vec<Entry>,
    trusted_keys: Vec<[u8; 32]>,
    jobs: Vec<Job>,
    sequence: u64,
    access: Option<Access>,
    plugin_access: HashMap<String, Option<Access>>,
    observers: HashMap<String, Job>,
    stopping: Vec<Job>,
    completed: Vec<Update>,
    serial: serial::State,
    ui_jobs: HashMap<String, UiJob>,
    decode_completed: Vec<DecodeOutcome>,
    extension_completed: Vec<ExtensionOutcome>,
    plugin_settings: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginUpdateSource {
    pub id: String,
    pub version: String,
    pub url: String,
    pub token: Option<String>,
}

impl Host {
    pub fn update_sources(&self) -> Vec<PluginUpdateSource> {
        self.entries
            .iter()
            .filter(|entry| entry.enabled && self.allowed(entry))
            .filter_map(|entry| {
                let m = &entry.manifest;
                Some(PluginUpdateSource {
                    id: m.id.clone(),
                    version: m.version.clone(),
                    url: m.update_url.clone()?,
                    token: m.update_token.clone(),
                })
            })
            .collect()
    }
    pub fn open() -> Result<Self, String> {
        Self::open_for_app("RustCOM", &[])
    }
    pub fn open_for_app(app_id: &str, extra_keys: &[[u8; 32]]) -> Result<Self, String> {
        let safe_app = app_id.trim();
        let app_dir = if safe_app.is_empty() {
            "RustCOM"
        } else {
            safe_app
        };
        let base = std::env::var_os("LOCALAPPDATA")
            .filter(|path| Path::new(path).is_absolute())
            .ok_or("LOCALAPPDATA 未设置或不是绝对路径")?;
        let mut keys = package::default_trusted_keys()?;
        for key in extra_keys {
            if !keys.contains(key) {
                keys.push(*key);
            }
        }
        Self::desktop_at(&Path::new(&base).join(app_dir), &keys)
    }
    fn desktop_at(dir: &Path, keys: &[[u8; 32]]) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(registry::error)?;
        let mut host = Self::at_with_keys(dir.canonicalize().map_err(registry::error)?, keys)?;
        host.desktop = true;
        for i in 0..host.entries.len() {
            if !host.allowed(&host.entries[i]) {
                host.entries[i].enabled = false;
            }
        }
        Ok(host)
    }
    fn allowed(&self, entry: &Entry) -> bool {
        !self.desktop
            || self.managed(
                &entry.source,
                &entry.manifest,
                &entry.digest,
                entry.package.as_ref(),
            )
    }
    fn managed(
        &self,
        source: &Path,
        manifest: &rustcom_plugin_api::Manifest,
        digest: &str,
        record: Option<&PackageRecord>,
    ) -> bool {
        let Some(record) = record else { return false };
        if record.format != package::PACKAGE_FORMAT
            || record.platform != package::PACKAGE_PLATFORM
            || record.entry_sha256 != digest
            || !package::valid_sha256(digest)
            || !package::valid_sha256(&record.package_digest)
            || !self
                .trusted_keys
                .iter()
                .any(|key| package::key_fingerprint(key) == record.publisher_fingerprint)
        {
            return false;
        }
        let Some(root) = self.path.parent() else {
            return false;
        };
        let base = format!("{}-{}", manifest.version, &record.package_digest[..16]);
        let name_matches = source
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| {
                name == base
                    || name
                        .strip_prefix(&base)
                        .and_then(|s| s.strip_prefix('-'))
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            });
        name_matches
            && ["plugins", "packages"].iter().any(|folder| {
                source.parent() == Some(root.join(folder).join(&manifest.id).as_path())
            })
    }
    pub fn requires_signed_package(&self, id: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.manifest.id == id && !self.allowed(entry))
    }
    /// Development host with local directory imports enabled.
    pub fn at(dir: impl AsRef<Path>) -> Result<Self, String> {
        let keys = package::default_trusted_keys()?;
        Self::at_with_keys(dir, &keys)
    }
    /// Opens a host that trusts the given raw Ed25519 public keys instead of the built-in key.
    pub fn at_with_keys(dir: impl AsRef<Path>, keys: &[[u8; 32]]) -> Result<Self, String> {
        let path = dir.as_ref().join("plugins.json");
        Ok(Self {
            entries: registry::load(&path)?,
            path,
            desktop: false,
            trusted_keys: keys.to_vec(),
            jobs: vec![],
            sequence: 0,
            access: None,
            plugin_access: HashMap::new(),
            observers: HashMap::new(),
            stopping: vec![],
            completed: vec![],
            serial: serial::State::default(),
            ui_jobs: HashMap::new(),
            decode_completed: Vec::new(),
            extension_completed: Vec::new(),
            plugin_settings: std::collections::BTreeMap::new(),
        })
    }
    pub fn list(&self) -> Vec<Plugin> {
        self.entries
            .iter()
            .map(|e| {
                let m = &e.manifest;
                Plugin {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    description: m.description.clone(),
                    short_name: m.short_name.clone(),
                    icon: m.icon.clone(),
                    icon_svg: m.icon_svg.clone(),
                    version: m.version.clone(),
                    source: e.source.display().to_string(),
                    enabled: e.enabled,
                    commands: m.commands.clone(),
                    capabilities: m.capabilities.clone(),
                    services: m.services.clone(),
                    inspector: m.inspector.clone(),
                    settings: m.settings.clone(),
                    settings_title: m.settings_title.clone(),
                    mcp: m.mcp.clone(),
                    tab: m.tab.clone(),
                    groups: m.groups.clone(),
                    serial_extensions: e.extensions().cloned(),
                    ui_presentation: m.ui_presentation,
                    contributes: m.contributes.clone(),
                    ui: m.ui.clone(),
                }
            })
            .collect()
    }
    fn commit(&mut self, entries: Vec<Entry>) -> Result<(), String> {
        registry::save(&self.path, &entries)?;
        self.entries = entries;
        Ok(())
    }
    pub fn import(&mut self, path: &Path) -> Result<(), String> {
        if self.desktop {
            return Err("桌面端仅支持安装签名包".into());
        }
        let item = Entry::read(path)?;
        if self
            .entries
            .iter()
            .any(|e| e.manifest.id == item.manifest.id)
        {
            return Err("该插件 ID 已导入".into());
        }
        let mut next = self.entries.clone();
        next.push(item);
        self.commit(next)
    }
    fn index(&self, id: &str) -> Result<usize, String> {
        self.entries
            .iter()
            .position(|e| e.manifest.id == id)
            .ok_or_else(|| "未找到插件".into())
    }
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        let index = self.index(id)?;
        let mut next = self.entries.clone();
        if enabled {
            if !self.allowed(&next[index]) {
                return Err("请安装同 ID 的签名包替换此登记".into());
            }
            next[index].verify()?;
        } else {
            self.stop_plugin(id);
        }
        next[index].enabled = enabled;
        self.commit(next)
    }
    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let index = self.index(id)?;
        self.stop_plugin(id);
        let mut next = self.entries.clone();
        next.remove(index);
        self.commit(next)
    }
    /// Validates a signed offline package and computes permission changes against
    /// the currently registered plugin with the same ID, without writing anything.
    pub fn inspect_package(&self, path: &Path) -> Result<PackagePreview, String> {
        let verified = package::verify_package(path, &self.trusted_keys)?;
        let existing = self
            .entries
            .iter()
            .find(|entry| entry.manifest.id == verified.manifest.id);
        Ok(package::preview(&verified, existing))
    }
    /// Installs or upgrades a signed offline package into a managed directory
    /// under the host configuration directory.
    ///
    /// A fresh install starts disabled, matching directory import. Upgrading an
    /// existing plugin ID preserves its enabled state and keeps the previous
    /// entry and files as a rollback target. Changed capabilities or commands
    /// require `confirm_permissions == true`.
    pub fn install_package(
        &mut self,
        path: &Path,
        confirm_permissions: bool,
    ) -> Result<PackagePreview, String> {
        let verified = package::verify_package(path, &self.trusted_keys)?;
        let existing_index = self
            .entries
            .iter()
            .position(|entry| entry.manifest.id == verified.manifest.id);
        let preview = package::preview(&verified, existing_index.map(|i| &self.entries[i]));
        if !confirm_permissions {
            if existing_index.is_some() && !preview.permission_changes.is_empty() {
                return Err("权限已变更，需要确认".into());
            }
            return Err("安装离线插件需要确认权限".into());
        }

        let config_dir = self.path.parent().ok_or("无效的插件配置路径")?;
        let packages_root = config_dir.join("plugins");
        let id = verified.manifest.id.clone();
        let id_dir = packages_root.join(&id);
        let created_root = !packages_root.exists();
        let created_id_dir = !id_dir.exists();
        for dir in [&packages_root, &id_dir] {
            fs::create_dir_all(dir).map_err(|e| format!("无法创建插件目录 · {e}"))?;
            if self.desktop && dir.canonicalize().map_err(registry::error)? != *dir {
                return Err("插件安装目录不得重定向".into());
            }
        }
        let prefix = verified
            .package_digest
            .get(..16)
            .ok_or("离线包摘要长度无效")?;
        let base_name = format!("{}-{prefix}", verified.manifest.version);
        let target = match unique_target(&id_dir, &base_name) {
            Ok(target) => target,
            Err(error) => {
                cleanup_empty_dirs(&packages_root, &id_dir, created_root, created_id_dir);
                return Err(error);
            }
        };
        let temp = match tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(&id_dir)
        {
            Ok(temp) => temp,
            Err(e) => {
                cleanup_empty_dirs(&packages_root, &id_dir, created_root, created_id_dir);
                return Err(format!("无法创建插件安装临时目录 · {e}"));
            }
        };
        let staged = match package::write_installed_files(path, &verified, temp.path()) {
            Ok(()) => temp.keep(),
            Err(error) => {
                drop(temp);
                cleanup_empty_dirs(&packages_root, &id_dir, created_root, created_id_dir);
                return Err(error);
            }
        };
        let canonical = match fs::rename(&staged, &target) {
            Ok(()) => match target.canonicalize() {
                Ok(canonical) => canonical,
                Err(e) => {
                    let _ = fs::remove_dir_all(&target);
                    cleanup_empty_dirs(&packages_root, &id_dir, created_root, created_id_dir);
                    return Err(format!("无法解析插件安装目录 · {e}"));
                }
            },
            Err(e) => {
                let _ = fs::remove_dir_all(&staged);
                cleanup_empty_dirs(&packages_root, &id_dir, created_root, created_id_dir);
                return Err(format!("无法写入插件安装目录 · {e}"));
            }
        };

        let existing = existing_index
            .map(|i| self.entries[i].clone())
            .filter(|entry| self.allowed(entry));
        let enabled = existing.as_ref().is_some_and(|entry| entry.enabled);
        let rollback = existing.as_ref().map(RollbackTarget::from_entry);
        let package = PackageRecord {
            format: package::PACKAGE_FORMAT,
            platform: verified.platform.clone(),
            package_digest: verified.package_digest.clone(),
            publisher_fingerprint: verified.publisher_fingerprint.clone(),
            entry_sha256: verified.entry_sha256.clone(),
            rollback: rollback.map(Box::new),
        };
        let entry = Entry {
            source: canonical.clone(),
            manifest: verified.manifest.clone(),
            enabled,
            digest: verified.entry_sha256.clone(),
            package: Some(package),
        };
        let mut next = self.entries.clone();
        match existing_index {
            Some(index) => next[index] = entry,
            None => next.push(entry),
        }
        if let Err(error) = registry::save(&self.path, &next) {
            let _ = fs::remove_dir_all(&canonical);
            cleanup_empty_dirs(&packages_root, &id_dir, created_root, created_id_dir);
            return Err(error);
        }
        self.entries = next;
        if existing_index.is_some() {
            self.stop_plugin(&id);
        }
        Ok(preview)
    }
    /// Returns the version a rollback would restore, if a rollback target exists.
    pub fn rollback_version(&self, id: &str) -> Option<String> {
        let entry = self.entries.iter().find(|entry| entry.manifest.id == id)?;
        let rollback = self.rollback_target(entry)?;
        Some(rollback.manifest.version.clone())
    }
    fn rollback_target<'a>(&self, entry: &'a Entry) -> Option<&'a RollbackTarget> {
        let target = entry.package.as_ref()?.rollback.as_deref()?;
        (self.allowed(entry)
            && (!self.desktop
                || (entry.manifest.id == target.manifest.id
                    && self.managed(
                        &target.source,
                        &target.manifest,
                        &target.digest,
                        target.package.as_ref(),
                    ))))
        .then_some(target)
    }
    /// Restores the previous entry preserved by the last upgrade after verifying
    /// its manifest and entry digest. On any error the current entry is untouched.
    pub fn rollback(&mut self, id: &str) -> Result<String, String> {
        let index = self.index(id)?;
        let current = self.entries[index].clone();
        let target = self
            .rollback_target(&current)
            .cloned()
            .ok_or_else(|| "该插件没有可回滚的旧版本".to_string())?;
        let target_source = target
            .source
            .canonicalize()
            .map_err(|e| format!("回滚目标无效 · {e}"))?;
        let actual = Entry::read(&target.source).map_err(|e| format!("回滚目标无效 · {e}"))?;
        if (self.desktop && target_source != target.source)
            || actual.source != target_source
            || actual.manifest != target.manifest
            || actual.digest != target.digest
        {
            return Err("回滚目标文件已改变或已损坏，无法回滚".into());
        }
        if actual.manifest.id != id {
            return Err("回滚目标插件 ID 不匹配".into());
        }
        if let Some(package) = &target.package {
            let valid_digest =
                |value: &str| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit());
            if package.format != package::PACKAGE_FORMAT
                || package.platform != package::PACKAGE_PLATFORM
                || !valid_digest(&package.package_digest)
                || !valid_digest(&package.entry_sha256)
                || !valid_digest(&package.publisher_fingerprint)
                || package.entry_sha256 != actual.digest
            {
                return Err("回滚目标包记录无效".into());
            }
        }
        let restored = Entry {
            source: actual.source,
            manifest: actual.manifest,
            enabled: current.enabled,
            digest: actual.digest,
            package: target.package.map(|package| package.without_rollback()),
        };
        let version = restored.manifest.version.clone();
        let mut next = self.entries.clone();
        next[index] = restored;
        registry::save(&self.path, &next)?;
        self.entries = next;
        self.stop_plugin(id);
        Ok(version)
    }
    fn access_for(&self, id: &str) -> Option<&Access> {
        if let Some(binding) = self.plugin_access.get(id) {
            binding.as_ref()
        } else {
            self.access.as_ref()
        }
    }
    fn connected_for(&self, id: &str) -> Result<&Access, String> {
        self.access_for(id)
            .filter(|access| access.connected())
            .ok_or_else(|| "请先连接串口".into())
    }
    /// The legacy single-bridge binding used by older callers and tests. Per-plugin
    /// overrides take precedence until `bind` explicitly replaces all bindings.
    /// Consent is per connection. An observer never follows a newly opened port.
    pub fn bind(&mut self, access: Option<Access>) {
        let access = access.filter(Access::connected);
        let new_generation = access.as_ref().map(Access::generation);
        let mut ids: Vec<String> = self
            .entries
            .iter()
            .map(|entry| entry.manifest.id.clone())
            .chain(self.plugin_access.keys().cloned())
            .collect();
        ids.sort();
        ids.dedup();
        let changed: Vec<String> = ids
            .into_iter()
            .filter(|id| self.access_for(id).map(Access::generation) != new_generation)
            .collect();
        self.access = access;
        self.plugin_access.clear();
        for id in changed {
            self.binding_changed(&id);
        }
    }
    /// Bind one plugin to the Access for its selected port. Bindings are independent
    /// per plugin, and only this plugin's jobs/observer/grants reset when it changes.
    pub fn bind_plugin(&mut self, id: &str, access: Option<Access>) -> bool {
        let access = access.filter(Access::connected);
        if self.access_for(id).map(Access::generation) == access.as_ref().map(Access::generation) {
            return false;
        }
        self.plugin_access.insert(id.to_owned(), access);
        self.binding_changed(id);
        true
    }
    fn binding_changed(&mut self, id: &str) {
        for job in &mut self.jobs {
            if job.id == id && job.generation.is_some() {
                job.cancel();
            }
        }
        self.unobserve(id);
        // A terminal rebind stops the subscription, but offline rule edits and
        // their activation are independent of the serial session.
        let offline = self.observer_extension(id);
        if !offline {
            self.serial.forget(id);
        }
        self.completed.retain(|update| update.plugin != id);
        self.decode_completed.retain(|outcome| outcome.plugin != id);
        if !offline {
            self.extension_completed.retain(|outcome| outcome.plugin() != id);
        }
    }
    pub fn invoke(&mut self, id: &str, command: &str, input: &str) -> Result<(), String> {
        self.invoke_with_ui_request(id, command, input, None)
    }

    /// Invoke a declared command on behalf of an embedded plugin UI.
    /// The completed result is routed back through the persistent UI worker.
    pub fn invoke_ui(
        &mut self,
        id: &str,
        command: &str,
        input: &str,
        ui_request: u64,
    ) -> Result<(), String> {
        self.invoke_with_ui_request(id, command, input, Some(ui_request))
    }

    fn invoke_with_ui_request(
        &mut self,
        id: &str,
        command: &str,
        input: &str,
        ui_request: Option<u64>,
    ) -> Result<(), String> {
        self.invoke_internal(id, command, input, ui_request, None)
    }

    fn invoke_internal(
        &mut self,
        id: &str,
        command: &str,
        input: &str,
        ui_request: Option<u64>,
        extension: Option<ExtensionJob>,
    ) -> Result<(), String> {
        if self.jobs.iter().any(|job| job.id == id) {
            return Err("请等待当前插件结束".into());
        }
        let entry = self.entries[self.index(id)?].clone();
        if !entry.enabled || !entry.manifest.commands.iter().any(|c| c.id == command) {
            return Err("插件未启用或命令未授权".into());
        }
        if input.len() > MAX_INPUT {
            return Err("输入超过 8192 字节".into());
        }
        let cmd = entry
            .manifest
            .commands
            .iter()
            .find(|c| c.id == command)
            .ok_or("未声明的命令")?;
        let access = if cmd.serial {
            Some(self.connected_for(id)?.clone())
        } else {
            None
        };
        let usb_jtag = access.as_ref().is_some_and(Access::is_usb_serial_jtag);
        let mut pending = None;
        let binding = if let Some(access) = access {
            if cmd.demo_only && !access.is_demo() {
                return Err("该命令仅允许在模拟回环使用".into());
            }
            if entry.manifest.protocol() >= 6 {
                pending = Some((access.generation(), access.is_demo(), access.reserve(id)?));
                None
            } else {
                Some((access.generation(), access.is_demo(), access.begin(id)?))
            }
        } else {
            None
        };

        let timeout_secs = cmd
            .timeout_secs
            .unwrap_or(if entry.manifest.protocol() >= 6 {
                45
            } else if cmd.serial {
                12
            } else {
                5
            });
        self.sequence += 1;
        let request = rustcom_plugin_api::Request::Invoke {
            id: self.sequence,
            command: command.into(),
            input: input.into(),
        };
        let settings_json = self.settings_json_for(&entry);
        let mut job = Job::start_with_ticket(
            pending,
            entry,
            Task::Command {
                request,
                binding,
                usb_jtag,
                timeout_secs,
            },
            &self.path,
            ui_request,
            settings_json,
        )?;
        if let Some(extension) = extension {
            job = job.with_extension(extension);
        }
        self.jobs.push(job);
        Ok(())
    }
    pub fn observe(&mut self, id: &str) -> Result<(), String> {
        let entry = self.entries[self.index(id)?].clone();
        if !entry.enabled || !entry.manifest.allows("serial.observe") {
            return Err("插件未获串口观察权限".into());
        }
        if self.observing(id) {
            return Err("已在观察该会话".into());
        }
        if self.observers.len() + self.stopping.len() >= 8 {
            return Err("同时最多 8 个观察进程".into());
        }
        let a = self.connected_for(id)?;
        let task = Task::Observe {
            generation: a.generation(),
            demo: a.is_demo(),
            subscription: a.subscribe(),
            usb_jtag: a.is_usb_serial_jtag(),
        };
        let settings_json = self.settings_json_for(&entry);
        self.observers
            .insert(id.into(), Job::start(entry, task, &self.path, settings_json)?);
        Ok(())
    }
    pub fn unobserve(&mut self, id: &str) {
        if let Some(mut job) = self.observers.remove(id) {
            job.cancel();
            self.stopping.push(job);
        }
    }
    pub fn observing(&self, id: &str) -> bool {
        self.observers.contains_key(id)
    }

    /// Starts the optional persistent runtime UI worker declared with `ui.runtime`.
    pub fn start_ui(&mut self, id: &str) -> Result<(), String> {
        if self
            .ui_jobs
            .get(id)
            .and_then(|job| job.worker.as_ref())
            .is_some_and(|worker| !worker.is_finished())
        {
            return Ok(());
        }
        if let Some(mut dead) = self.ui_jobs.remove(id) {
            dead.cancel();
            dead.join();
        }
        let entry = self.entries[self.index(id)?].clone();
        let embedded = entry.manifest.ui_presentation == UiPresentation::EmbeddedWindow;
        if !entry.enabled {
            return Err("插件未启用".into());
        }
        if embedded && !entry.manifest.allows("ui.embedded") {
            return Err("插件未声明 ui.embedded 权限".into());
        }
        if !embedded && !entry.manifest.allows("ui.runtime") {
            return Err("插件未声明 ui.runtime 权限".into());
        }
        entry.verify()?;
        let (cancel, stop) = tokio::sync::oneshot::channel();
        let (requests, request_rx) = tokio::sync::mpsc::unbounded_channel();
        let (update_tx, update_rx) = std::sync::mpsc::channel();
        let settings_json = self.settings_json_for(&entry);
        let app_dir = self.path.clone();
        let worker_entry = entry;
        let worker = std::thread::Builder::new()
            .name(format!("plugin-ui-{id}"))
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let result = if embedded {
                    rt.block_on(process::embedded_ui_session(
                        worker_entry,
                        request_rx,
                        update_tx,
                        stop,
                        settings_json,
                        app_dir,
                    ))
                } else {
                    rt.block_on(process::ui_session(
                        worker_entry,
                        request_rx,
                        update_tx,
                        stop,
                        settings_json,
                        app_dir,
                    ))
                };
                let _ = result;
            })
            .map_err(registry::error)?;
        self.ui_jobs.insert(
            id.to_owned(),
            UiJob {
                stop: Some(cancel),
                requests,
                updates: update_rx,
                worker: Some(worker),
            },
        );
        Ok(())
    }

    pub fn ui_event(
        &mut self,
        id: &str,
        component: &str,
        event: &str,
        value: &str,
    ) -> Result<(), String> {
        if component.trim().is_empty() || event.trim().is_empty() {
            return Err("UI 事件缺少组件或事件名".into());
        }
        if component.len() > 128 || event.len() > 128 || value.len() > 4096 {
            return Err("UI 事件内容超过上限".into());
        }
        let job = self
            .ui_jobs
            .get(id)
            .ok_or_else(|| "插件运行时 UI 尚未启动".to_string())?;
        job.requests
            .send(process::UiEventRequest::Event {
                component: component.to_owned(),
                event: event.to_owned(),
                value: value.to_owned(),
            })
            .map_err(|_| "插件运行时 UI 进程已退出".into())
    }

    fn ui_request(&self, id: &str, request: process::UiEventRequest) -> Result<(), String> {
        let job = self
            .ui_jobs
            .get(id)
            .ok_or_else(|| "插件运行时 UI 尚未启动".to_string())?;
        job.requests
            .send(request)
            .map_err(|_| "插件运行时 UI 进程已退出".into())
    }

    /// Update the reserved host-client rectangle for an embedded plugin window.
    pub fn ui_rect(
        &self,
        id: &str,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Result<(), String> {
        if width <= 0 || height <= 0 || width > 16_384 || height > 16_384 {
            return Err("嵌入式 UI 区域尺寸无效".into());
        }
        self.ui_request(
            id,
            process::UiEventRequest::Rect {
                x,
                y,
                width,
                height,
            },
        )
    }

    /// Show or hide an embedded plugin window without restarting its process.
    pub fn ui_visible(&self, id: &str, visible: bool) -> Result<(), String> {
        self.ui_request(id, process::UiEventRequest::Visible { visible })
    }

    /// Send a completed command invocation back to an embedded plugin UI.
    pub fn ui_command_result(
        &self,
        id: &str,
        request: u64,
        ok: bool,
        output: String,
    ) -> Result<(), String> {
        self.ui_request(
            id,
            process::UiEventRequest::CommandResult {
                request,
                ok,
                output,
            },
        )
    }

    pub fn ui_running(&self, id: &str) -> bool {
        self.ui_jobs.contains_key(id)
    }

    /// Push host-maintained capability state to an embedded plugin UI.
    pub fn ui_host_state(&self, id: &str, state: UiHostState) -> Result<(), String> {
        self.ui_request(id, process::UiEventRequest::HostState { state })
    }

    /// Return the outcome of a host action requested by an embedded plugin UI.
    pub fn ui_host_result(
        &self,
        id: &str,
        request: u64,
        ok: bool,
        message: String,
    ) -> Result<(), String> {
        self.ui_request(
            id,
            process::UiEventRequest::HostResult {
                request,
                ok,
                message,
            },
        )
    }

    /// Forward one bounded command/observer panel to an embedded plugin UI.
    pub fn ui_panel(&self, id: &str, panel: &Panel) -> Result<(), String> {
        panel.validate()?;
        self.ui_request(
            id,
            process::UiEventRequest::Panel {
                panel: panel.clone(),
            },
        )
    }

    /// Forward a unified right-rail search query to an embedded plugin UI.
    pub fn ui_search(
        &self,
        id: &str,
        request: u64,
        query: String,
        regex: bool,
        case_sensitive: bool,
        direction: Option<bool>,
    ) -> Result<(), String> {
        self.ui_request(
            id,
            process::UiEventRequest::Search {
                request,
                query,
                regex,
                case_sensitive,
                direction,
            },
        )
    }

    /// Ask an embedded plugin UI to navigate to a previously returned bookmark/search target.
    pub fn ui_navigate(&self, id: &str, target: String) -> Result<(), String> {
        self.ui_request(id, process::UiEventRequest::Navigate { target })
    }

    /// Notify an embedded plugin UI of host-arbitrated focus state (`focused: false` -> blur).
    pub fn ui_focus(&self, id: &str, focused: bool) -> Result<(), String> {
        self.ui_request(id, process::UiEventRequest::Focus { focused })
    }

    /// Whether this plugin declares the embedded native-window presentation.
    pub fn ui_embedded(&self, id: &str) -> bool {
        self.entries
            .iter()
            .find(|entry| entry.manifest.id == id)
            .is_some_and(|entry| entry.manifest.ui_presentation == UiPresentation::EmbeddedWindow)
    }

    pub fn set_plugin_settings(
        &mut self,
        settings: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    ) {
        self.plugin_settings = settings;
    }

    fn resolved_settings_map(
        &self,
        entry: &Entry,
    ) -> std::collections::BTreeMap<String, String> {
        let mut map = std::collections::BTreeMap::new();
        let overrides = self.plugin_settings.get(&entry.manifest.id);
        for spec in &entry.manifest.settings {
            let value = overrides
                .and_then(|m| m.get(&spec.id))
                .cloned()
                .unwrap_or_else(|| spec.default.clone());
            map.insert(spec.id.clone(), value);
        }
        map
    }

    fn settings_json_for(&self, entry: &Entry) -> Option<String> {
        if entry.manifest.settings.is_empty() {
            return None;
        }
        let map = self.resolved_settings_map(entry);
        serde_json::to_string(&map).ok()
    }

    /// Route a short text phrase to the first enabled plugin declaring the `tts.speak` service.
    /// Runs asynchronously in the background without requiring serial connection or extension activation.
    /// Returns `true` if a `tts.speak` provider was found and dispatched.
    pub fn speak(&mut self, text: &str) -> bool {
        let clean: String = text
            .chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect();
        let trimmed = clean.trim().to_string();
        if trimmed.is_empty() {
            return false;
        }
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| {
                entry.enabled
                    && entry.manifest.services.iter().any(|s| s == "tts.speak")
                    && entry
                        .manifest
                        .commands
                        .iter()
                        .any(|c| c.id == "speak" && !c.serial)
            })
            .cloned()
        else {
            return false;
        };
        let task = Task::Command {
            request: rustcom_plugin_api::Request::Invoke {
                id: 1,
                command: "speak".into(),
                input: trimmed,
            },
            binding: None,
            usb_jtag: false,
            timeout_secs: 15,
        };
        let settings_json = self.settings_json_for(&entry);
        if let Ok(job) = Job::start(entry, task, &self.path, settings_json) {
            self.stopping.push(job);
            true
        } else {
            false
        }
    }

    /// Execute a plugin's declared MCP tool command in a background waiter thread and
    /// send its result over `reply` without blocking the caller (UI thread).
    pub fn invoke_mcp_async(
        &mut self,
        id: &str,
        command: &str,
        input: &str,
        reply: std::sync::mpsc::Sender<Result<String, String>>,
    ) {
        let result = (|| -> Result<Job, String> {
            let index = self.index(id)?;
            let entry = self.entries[index].clone();
            if !entry.enabled || !self.allowed(&entry) {
                return Err("插件未启用或未受信任".into());
            }
            if input.len() > MAX_INPUT {
                return Err("输入超过 8192 字节".into());
            }
            let cmd = entry
                .manifest
                .commands
                .iter()
                .find(|c| c.id == command)
                .ok_or_else(|| "未声明的插件命令".to_string())?;
            let access = if cmd.serial {
                Some(self.connected_for(id)?.clone())
            } else {
                None
            };
            let usb_jtag = access.as_ref().is_some_and(Access::is_usb_serial_jtag);
            let mut pending = None;
            let binding = if let Some(access) = access {
                if cmd.demo_only && !access.is_demo() {
                    return Err("该命令仅允许在模拟回环使用".into());
                }
                if entry.manifest.protocol() >= 6 {
                    pending = Some((access.generation(), access.is_demo(), access.reserve(id)?));
                    None
                } else {
                    Some((access.generation(), access.is_demo(), access.begin(id)?))
                }
            } else {
                None
            };
            let timeout_secs = cmd
                .timeout_secs
                .unwrap_or(if cmd.serial { 15 } else { 10 })
                .min(60);
            self.sequence += 1;
            let request = rustcom_plugin_api::Request::Invoke {
                id: self.sequence,
                command: command.into(),
                input: input.into(),
            };
            let settings_json = self.settings_json_for(&entry);
            Job::start_with_ticket(
                pending,
                entry,
                Task::Command {
                    request,
                    binding,
                    usb_jtag,
                    timeout_secs,
                },
                &self.path,
                None,
                settings_json,
            )
        })();
        match result {
            Ok(job) => {
                let _ = std::thread::Builder::new()
                    .name(format!("mcp-plugin-{id}"))
                    .spawn(move || {
                        let outcome = job.join();
                        let _ = reply.send(outcome);
                    });
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        }
    }

    pub fn drain_ui(&mut self) -> Vec<RuntimeUiEvent> {
        let mut out = Vec::new();
        let mut finished = Vec::new();
        for (id, job) in &mut self.ui_jobs {
            while let Ok(event) = job.updates.try_recv() {
                out.push(event);
            }
            if job.worker.as_ref().is_some_and(|worker| worker.is_finished()) {
                finished.push(id.clone());
            }
        }
        // A finished worker has completed every send; reaping it here lets the UI
        // observe the exit after its queued events and optionally restart it.
        for id in finished {
            if let Some(job) = self.ui_jobs.remove(&id) {
                job.join();
            }
        }
        out
    }

    /// Stop a persistent UI worker (and its plugin UI process) for `id`.
    pub fn stop_ui(&mut self, id: &str) {
        if let Some(job) = self.ui_jobs.remove(id) {
            job.join();
        }
    }
    fn stop_plugin(&mut self, id: &str) {
        self.serial.forget(id);
        self.unobserve(id);
        self.cancel_plugin(id);
        self.stop_ui(id);
        self.plugin_access.remove(id);
        self.completed.retain(|update| update.plugin != id);
        self.decode_completed.retain(|outcome| outcome.plugin != id);
        self.extension_completed
            .retain(|outcome| outcome.plugin() != id);
    }
    pub fn running(&self) -> Option<&str> {
        self.jobs.first().map(|job| job.id.as_str())
    }
    pub fn running_for(&self, id: &str) -> bool {
        self.jobs.iter().any(|job| job.id == id)
    }
    pub fn running_count(&self) -> usize {
        self.jobs.len()
    }
    pub fn cancel(&mut self) {
        for job in &mut self.jobs {
            job.cancel();
        }
    }
    pub fn cancel_plugin(&mut self, id: &str) {
        for job in &mut self.jobs {
            if job.id == id {
                job.cancel();
            }
        }
    }
    /// Start an offline extension decoder invocation for a clicked log record.
    ///
    /// The plugin must declare `serial_extensions.decode.command` pointing to a
    /// zero-field non-serial manifest command. Results are collected separately
    /// from normal command/extension jobs and returned by [`Host::drain_decodes`].
    pub fn invoke_decode(&mut self, id: &str, token: u64, input: &str) -> Result<(), String> {
        if self.jobs.iter().any(|job| job.id == id) {
            return Err("请等待当前插件结束".into());
        }
        let entry = self.entries[self.index(id)?].clone();
        if !entry.enabled {
            return Err("插件未启用".into());
        }
        let command = entry
            .extensions()
            .and_then(|ext| ext.decode.as_ref())
            .map(|decode| decode.command.clone())
            .ok_or_else(|| "插件未声明有效的串口解码能力".to_string())?;
        if input.len() > MAX_INPUT {
            return Err("输入超过 8192 字节".into());
        }
        let cmd = entry
            .manifest
            .commands
            .iter()
            .find(|c| c.id == command)
            .ok_or("未声明的解码命令")?;
        let timeout_secs = cmd.timeout_secs.unwrap_or(10);
        self.sequence += 1;
        let request = rustcom_plugin_api::Request::Invoke {
            id: self.sequence,
            command,
            input: input.into(),
        };
        let settings_json = self.settings_json_for(&entry);
        let job = Job::start_with_ticket(
            None,
            entry,
            Task::Command {
                request,
                binding: None,
                usb_jtag: false,
                timeout_secs,
            },
            &self.path,
            None,
            settings_json,
        )?
        .with_decode(token);
        self.jobs.push(job);
        Ok(())
    }
    pub fn drain_decodes(&mut self) -> Vec<DecodeOutcome> {
        std::mem::take(&mut self.decode_completed)
    }
    pub fn drain_extensions(&mut self) -> Vec<ExtensionOutcome> {
        std::mem::take(&mut self.extension_completed)
    }
    pub fn poll(&mut self) -> Option<(String, Result<String, String>)> {
        loop {
            let index = self.jobs.iter().position(|job| job.done())?;
            let mut job = self.jobs.remove(index);
            let id = job.id.clone();
            let mut updates = vec![];
            job.collect(&mut updates, false);
            let ui_request = job.ui_request;
            let decode_token = job.decode_token();
            let extension = job.extension();
            let result = job.join();
            if let Some(extension) = extension {
                if matches!(extension, ExtensionJob::Execute { .. }) && result.is_ok() {
                    self.completed.extend(updates);
                }
                let outcome = self.finish_extension_call(&id, extension, result);
                self.extension_completed.push(outcome);
                continue;
            }
            if let Some(token) = decode_token {
                let result = result.and_then(|output| {
                    let decoded: SerialDecodeResult = serde_json::from_str(&output)
                        .map_err(|_| "无效的串口解码结果".to_string())?;
                    if !decoded.valid() {
                        return Err("串口解码结果字段无效".into());
                    }
                    Ok(decoded)
                });
                self.decode_completed.push(DecodeOutcome {
                    plugin: id,
                    token,
                    result,
                });
                continue;
            }
            if result.is_ok() {
                self.completed.extend(updates);
            }
            if let Some(request) = ui_request {
                let (ok, output) = match &result {
                    Ok(output) => (true, output.clone()),
                    Err(error) => (false, error.clone()),
                };
                let _ = self.ui_command_result(&id, request, ok, output);
            }
            return Some((id, result));
        }
    }
    pub fn drain(&mut self) -> Vec<Update> {
        self.stopping.retain(|job| !job.done());
        let mut out = std::mem::take(&mut self.completed);
        for job in &mut self.jobs {
            if job.ui_request.is_some() {
                job.collect(&mut out, false);
            }
        }
        let mut ended = vec![];
        for (id, job) in &mut self.observers {
            if job.done() {
                ended.push(id.clone());
            }
            job.collect(&mut out, true);
        }
        for id in ended {
            if let Some(job) = self.observers.remove(&id) {
                let generation = job.generation.unwrap_or_default();
                let reason = job.join().err().unwrap_or_else(|| "进程退出".into());
                out.push(Update {
                    plugin: id,
                    generation,
                    observer: true,
                    panel: Panel {
                        logs: vec![format!("观察停止 · {reason}")],
                        ..Panel::default()
                    },
                });
            }
        }
        out
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.stopping.append(&mut self.jobs);
        self.stopping
            .extend(self.observers.drain().map(|(_, job)| job));
        for job in &mut self.stopping {
            job.cancel();
        }
        for job in self.stopping.drain(..) {
            let _ = job.join();
        }
        for (_, job) in self.ui_jobs.drain() {
            job.join();
        }
    }
}

fn unique_target(dir: &Path, base: &str) -> Result<PathBuf, String> {
    for n in 1..=1000u32 {
        let name = if n == 1 {
            base.to_string()
        } else {
            format!("{base}-{n}")
        };
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(format!("无法检查插件安装目录 · {e}")),
            Ok(_) => {}
        }
    }
    Err("无法分配插件安装目录".into())
}

fn cleanup_empty_dirs(
    packages_root: &Path,
    id_dir: &Path,
    created_root: bool,
    created_id_dir: bool,
) {
    if created_id_dir {
        let _ = fs::remove_dir(id_dir);
    }
    if created_root {
        let _ = fs::remove_dir(packages_root);
    }
}
