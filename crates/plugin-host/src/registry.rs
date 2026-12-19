use rustcom_plugin_api::{MAX_LINE, Manifest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub source: PathBuf,
    pub manifest: Manifest,
    pub enabled: bool,
    pub(super) digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageRecord>,
}

/// Optional metadata recorded for plugins installed from a signed offline package.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PackageRecord {
    pub format: u32,
    pub platform: String,
    pub package_digest: String,
    pub publisher_fingerprint: String,
    pub entry_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback: Option<Box<RollbackTarget>>,
}

impl PackageRecord {
    pub fn without_rollback(&self) -> Self {
        Self {
            rollback: None,
            ..self.clone()
        }
    }
}

/// Previous entry preserved after an upgrade so it can be restored with `Host::rollback`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct RollbackTarget {
    pub source: PathBuf,
    pub manifest: Manifest,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageRecord>,
}

impl RollbackTarget {
    pub fn from_entry(entry: &Entry) -> Self {
        Self {
            source: entry.source.clone(),
            manifest: entry.manifest.clone(),
            digest: entry.digest.clone(),
            package: entry.package.as_ref().map(PackageRecord::without_rollback),
        }
    }
}

pub(super) fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn local_file(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let path = dir.join(name);
    let meta = path
        .symlink_metadata()
        .map_err(|e| format!("{name} · {e}"))?;
    if !meta.is_file() || path.canonicalize().map_err(error)?.parent() != Some(dir) {
        return Err(format!("文件必须位于插件目录内 · {name}"));
    }
    Ok(path)
}
impl Entry {
    pub fn read(dir: &Path) -> Result<Self, String> {
        let source = dir.canonicalize().map_err(error)?;
        let file = File::open(local_file(&source, "plugin.json")?).map_err(error)?;
        let mut data = Vec::new();
        file.take((MAX_LINE + 1) as u64)
            .read_to_end(&mut data)
            .map_err(error)?;
        if data.len() > MAX_LINE {
            return Err("插件清单超过 64 KiB".into());
        }
        let manifest: Manifest =
            serde_json::from_slice(&data).map_err(|e| format!("清单错误 · {e}"))?;
        manifest.validate()?;
        let mut file = File::open(local_file(&source, &manifest.entry)?).map_err(error)?;
        let mut hash = Sha256::new();
        let mut buf = [0; 32768];
        loop {
            let n = file.read(&mut buf).map_err(error)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        Ok(Self {
            source,
            manifest,
            enabled: false,
            digest: hex::encode(hash.finalize()),
            package: None,
        })
    }
    pub fn verify(&self) -> Result<PathBuf, String> {
        let actual = Self::read(&self.source)?;
        if actual.source != self.source
            || actual.manifest != self.manifest
            || actual.digest != self.digest
        {
            return Err("插件文件已改变，请核对来源并重新导入".into());
        }
        Ok(self.source.join(&self.manifest.entry))
    }
}

pub(super) fn load(path: &Path) -> Result<Vec<Entry>, String> {
    let file = match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        other => other.map_err(error)?,
    };
    let entries: Vec<Entry> =
        serde_json::from_reader(file).map_err(|e| format!("插件记录异常 · {e}"))?;
    let mut ids = std::collections::HashSet::new();
    for entry in &entries {
        entry.manifest.validate()?;
        if !ids.insert(&entry.manifest.id) {
            return Err("插件记录存在重复 ID".into());
        }
    }
    Ok(entries)
}

pub(super) fn save(path: &Path, entries: &[Entry]) -> Result<(), String> {
    let dir = path.parent().ok_or("无效的插件配置路径")?;
    fs::create_dir_all(dir).map_err(error)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(error)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), entries).map_err(error)?;
    temp.as_file().sync_all().map_err(error)?;
    temp.persist(path).map_err(error)?;
    Ok(())
}
