//! Only user preferences survive a restart. Never restore connections, payloads or control lines.
use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path, time::Instant};

pub(super) fn root() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join("RustCOM"))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    schema: u32,
    pub(super) config: Config,
    pub(super) profiles: HashMap<String, Config>,
    pub(super) port_filter: uart::PortFilter,
    pub(super) idle_ms: u64,
    pub(super) time_mode: log_time::TimeMode,
    pub(super) binary: bool,
    pub(super) tx_hex: bool,
    pub(super) ending: usize,
    #[serde(default = "default_tx_height")]
    pub(super) tx_height: f32,
    #[serde(default = "default_rx_font_size")]
    pub(super) rx_font_size: f32,
    #[serde(default = "default_mono_font")]
    pub(super) mono_font: String,
    pub(super) auto_updates: bool,
    pub(super) record_default: bool,
    #[serde(default = "default_true")]
    pub(super) keep_log_on_connect: bool,
    pub(super) appearance: appearance::Mode,
    #[serde(default)]
    pub(super) plugin_nav_order: Vec<String>,
    #[serde(default)]
    pub(super) icon_only_menu: bool,
    #[serde(default)]
    pub(super) custom_bauds: Vec<u32>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(super) plugin_settings:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    pub(super) remote: remote::RemoteConfig,
}

fn default_tx_height() -> f32 {
    TX_DEFAULT_HEIGHT
}

fn default_rx_font_size() -> f32 {
    RX_FONT_DEFAULT
}

fn default_mono_font() -> String {
    DEFAULT_MONO_FONT.to_string()
}

fn default_true() -> bool {
    true
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            schema: 1,
            config: Config::default(),
            profiles: HashMap::new(),
            port_filter: uart::PortFilter::default(),
            idle_ms: 50,
            time_mode: Default::default(),
            binary: false,
            tx_hex: false,
            ending: 0,
            tx_height: TX_DEFAULT_HEIGHT,
            rx_font_size: RX_FONT_DEFAULT,
            mono_font: default_mono_font(),
            auto_updates: true,
            record_default: false,
            keep_log_on_connect: true,
            appearance: Default::default(),
            plugin_nav_order: Vec::new(),
            icon_only_menu: false,
            custom_bauds: Vec::new(),
            plugin_settings: std::collections::BTreeMap::new(),
            remote: remote::RemoteConfig::default(),
        }
    }
}

const LIMIT: u64 = 1024 * 1024;

fn read(path: &Path) -> io::Result<Preferences> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Preferences::default()),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other("配置文件过大"));
    }
    let mut prefs: Preferences = serde_json::from_slice(&bytes)?;
    if prefs.schema != 1 {
        return Err(io::Error::other(format!(
            "不支持的偏好设置版本 {}，请升级 RustCOM",
            prefs.schema
        )));
    }
    if prefs.ending >= END.len() {
        prefs.ending = 0;
    }
    if !matches!(prefs.idle_ms, 0 | 10 | 20 | 50 | 100 | 200 | 500 | 1000) {
        prefs.idle_ms = 50;
    }
    if !prefs.tx_height.is_finite()
        || !(TX_MIN_HEIGHT..=TX_MAX_HEIGHT).contains(&prefs.tx_height)
    {
        prefs.tx_height = TX_DEFAULT_HEIGHT;
    }
    if !prefs.rx_font_size.is_finite()
        || !(RX_FONT_MIN..=RX_FONT_MAX).contains(&prefs.rx_font_size)
    {
        prefs.rx_font_size = RX_FONT_DEFAULT;
    }
    let trimmed_font = prefs.mono_font.trim();
    if trimmed_font.is_empty() || trimmed_font.len() > 128 {
        prefs.mono_font = default_mono_font();
    } else if trimmed_font.len() != prefs.mono_font.len() {
        prefs.mono_font = trimmed_font.to_string();
    }
    if prefs.config.port.trim().is_empty() || prefs.config.baud == 0 {
        prefs.config = Config::default();
    }
    prefs
        .profiles
        .retain(|name, config| !name.trim().is_empty() && *name == config.port && config.baud != 0);
    let mut seen_nav = std::collections::HashSet::new();
    prefs.plugin_nav_order.retain(|id| {
        let trimmed = id.trim();
        !trimmed.is_empty() && trimmed.len() <= 64 && seen_nav.insert(id.clone())
    });
    prefs.plugin_nav_order.truncate(64);
    prefs
        .custom_bauds
        .retain(|b| (50..=4_000_000).contains(b) && !BAUD.contains(b));
    prefs.custom_bauds.sort_unstable();
    prefs.custom_bauds.dedup();
    prefs.custom_bauds.truncate(32);
    prefs.plugin_settings.retain(|pid, map| {
        !pid.trim().is_empty() && pid.len() <= 64 && {
            map.retain(|k, v| !k.trim().is_empty() && k.len() <= 64 && v.len() <= 512);
            !map.is_empty()
        }
    });
    prefs.remote.sanitize();
    Ok(prefs)
}

fn write(path: &Path, prefs: &Preferences) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("无效配置目录"))?;
    let bytes = serde_json::to_vec_pretty(prefs)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::other("配置文件过大"));
    }
    fs::create_dir_all(directory)?;
    if path.try_exists()? {
        let previous: serde_json::Value =
            serde_json::from_reader(fs::File::open(path)?.take(LIMIT + 1))?;
        match previous.get("schema") {
            Some(version) if version != 1 => {
                return Err(io::Error::other("偏好设置版本已变化，请重新启动"));
            }
            None => {
                let backup = path.with_extension("json.bak");
                if !backup.try_exists()? {
                    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
                    io::copy(&mut fs::File::open(path)?, &mut temp)?;
                    temp.as_file().sync_all()?;
                    temp.persist_noclobber(backup).map_err(|e| e.error)?;
                }
            }
            _ => {}
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&bytes)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(super) struct Store {
    path: Option<PathBuf>,
    pub(super) saved: Preferences,
    next: Instant,
}

impl Store {
    pub(super) fn load() -> (Self, Option<String>) {
        let path = root().map(|dir| dir.join("preferences.json"));
        let mut store = Self {
            path,
            saved: Preferences::default(),
            next: Instant::now(),
        };
        let Some(path) = &store.path else {
            return (
                store,
                (!cfg!(test)).then(|| "未找到 LOCALAPPDATA，偏好设置无法保存".into()),
            );
        };
        match fs::create_dir_all(path.parent().unwrap()).and_then(|_| read(path)) {
            Ok(saved) => {
                store.saved = saved;
                (store, None)
            }
            Err(error) => {
                // Don't overwrite a corrupt or newer incompatible file with defaults.
                store.path = None;
                (
                    store,
                    Some(format!("偏好设置读取失败，已暂停保存：{error}")),
                )
            }
        }
    }

    pub(super) fn due(&mut self) -> bool {
        let now = Instant::now();
        if self.path.is_none() || now < self.next {
            return false;
        }
        self.next = now + Duration::from_millis(500);
        true
    }
}

impl Desktop {
    pub(super) fn save_preferences(&mut self) -> io::Result<()> {
        let Some(path) = &self.preferences.path else {
            return Ok(());
        };
        let prefs = Preferences {
            schema: 1,
            config: self.config.clone(),
            profiles: self.profiles.clone(),
            port_filter: self.port_filter.clone(),
            idle_ms: self.idle_ms,
            time_mode: self.time_mode,
            binary: self.archive.live_binary(self.binary),
            tx_hex: self.tx_hex,
            ending: self.ending,
            tx_height: self.tx_height.as_f32(),
            rx_font_size: self.rx_font_size,
            mono_font: self.mono_font.clone(),
            auto_updates: self.updates.automatic,
            record_default: self.record_default,
            keep_log_on_connect: self.keep_log_on_connect,
            appearance: self.appearance,
            plugin_nav_order: self.plugin_nav_order.clone(),
            icon_only_menu: self.icon_only_menu,
            custom_bauds: self.custom_bauds.clone(),
            plugin_settings: self.plugin_settings.clone(),
            remote: self.remote_config.clone(),
        };
        if prefs != self.preferences.saved {
            if let Err(error) = write(path, &prefs) {
                self.preferences.next = Instant::now() + Duration::from_secs(30);
                return Err(error);
            }
            self.preferences.saved = prefs;
        }
        Ok(())
    }

    pub(super) fn flush_preferences(&mut self) {
        if let Err(error) = self.save_preferences() {
            eprintln!("无法保存偏好设置：{error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn test_app_never_touches_personal_preferences() {
        assert!(root().is_none());
        let (mut store, warning) = Store::load();
        assert!(!store.due());
        assert!(warning.is_none());
        assert!(!store.saved.record_default);
    }

    #[core::prelude::v1::test]
    fn preferences_round_trip_and_replace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("RustCOM/preferences.json");
        let config = Config {
            port: "COM7".into(),
            baud: 9600,
            bits: DataBits::Seven,
            parity: Parity::Odd,
            stop: StopBits::Two,
            flow: FlowControl::Hardware,
        };
        let mut prefs = Preferences {
            schema: 1,
            profiles: HashMap::from([(config.port.clone(), config.clone())]),
            config,
            port_filter: uart::PortFilter {
                include: "蓝牙".into(),
                exclude: String::new(),
            },
            idle_ms: 200,
            time_mode: log_time::TimeMode::Wall,
            binary: true,
            tx_hex: true,
            ending: 3,
            tx_height: 220.,
            rx_font_size: 16.,
            mono_font: "Consolas".into(),
            auto_updates: false,
            record_default: true,
            keep_log_on_connect: false,
            appearance: appearance::Mode::Light,
            plugin_nav_order: vec!["rustcom.mqtt".into(), "rustcom.espfs".into()],
            icon_only_menu: true,
            custom_bauds: vec![250_000],
            plugin_settings: std::collections::BTreeMap::new(),
            remote: remote::RemoteConfig::default(),
        };
        write(&path, &prefs).unwrap();
        assert_eq!(read(&path).unwrap(), prefs);
        prefs.config = Config::default();
        write(&path, &prefs).unwrap();
        assert_eq!(read(&path).unwrap(), prefs);
    }

    #[core::prelude::v1::test]
    fn missing_invalid_and_partial_preferences_are_safe() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        assert_eq!(read(&path).unwrap(), Preferences::default());
        fs::write(&path, "{").unwrap();
        assert!(read(&path).is_err());
        fs::write(
            &path,
            r#"{"ending":100,"idle_ms":999,"tx_height":2.0,"binary":true,"profiles":{"COM1":{"port":"COM2"}},"update_url":"https://old.example/latest.json","auto_updates":false}"#,
        )
        .unwrap();
        let prefs = read(&path).unwrap();
        assert!(prefs.binary);
        assert!(prefs.profiles.is_empty());
        assert_eq!(prefs.idle_ms, 50);
        assert_eq!(prefs.ending, 0);
        assert_eq!(prefs.tx_height, TX_DEFAULT_HEIGHT);
        assert!(!prefs.record_default);
        assert!(!prefs.auto_updates);
    }

    #[core::prelude::v1::test]
    fn legacy_backup_and_future_schema_protection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let old = r#"{"record_default":true}"#;
        fs::write(&path, old).unwrap();
        let saved = read(&path).unwrap();
        assert!(saved.record_default);
        write(&path, &saved).unwrap();
        assert_eq!(
            fs::read_to_string(path.with_extension("json.bak")).unwrap(),
            old
        );
        assert_eq!(read(&path).unwrap(), saved);
        let future = r#"{"schema":42}"#;
        fs::write(&path, future).unwrap();
        assert!(read(&path).is_err());
        assert!(write(&path, &saved).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), future);
    }
}
