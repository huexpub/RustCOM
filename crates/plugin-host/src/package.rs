//! Signed offline plugin packages (`.rcom-plugin`).
//!
//! A package is a single binary file with a fixed layout:
//!
//! ```text
//! magic          9 bytes  b"RCOM-PKG\x01"
//! metadata len   4 bytes  u32 little-endian, max 512 KiB
//! metadata       JSON     exact bytes signed by the publisher
//! payload        raw bytes of the declared entry executable, max 64 MiB
//! signature      64 bytes raw Ed25519 signature over the exact metadata bytes
//! ```
//!
//! Metadata carries the exact `plugin.json` text together with the length and
//! SHA-256 of both files. Only `plugin.json` and the declared entry executable
//! are allowed, so extra entries, duplicates and path traversal cannot be
//! represented. The signature is verified before metadata is parsed or any
//! payload bytes are trusted.

use crate::registry::Entry;
use ring::signature::{self, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use rustcom_plugin_api::Manifest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub const PACKAGE_MAGIC: &[u8; 9] = b"RCOM-PKG\x01";
pub const PACKAGE_FORMAT: u32 = 1;
pub const PACKAGE_PLATFORM: &str = "windows-x86_64";
pub const MAX_MANIFEST_BYTES: usize = rustcom_plugin_api::MAX_MANIFEST;
pub const MAX_PACKAGE_META_BYTES: usize = 512 * 1024;
pub const MAX_PACKAGE_ENTRY_BYTES: usize = 64 * 1024 * 1024;
pub const PACKAGE_SIGNATURE_BYTES: usize = 64;

/// Built-in development publisher key (32-byte Ed25519 public key as hex).
///
/// Private builds can replace this at compile time with
/// `RUSTCOM_PUBLISHER_KEY` (64 hex characters). The replacement is exclusive:
/// the built-in development key is not trusted when the override is set.
pub const BUILT_IN_PUBLISHER_KEY: &str =
    "cb30c72e4c1d1fed20450b937abda7383ace46bf5a0d92ec7882e835081c6e2b";

const HEADER_BYTES: u64 = (PACKAGE_MAGIC.len() + 4) as u64;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageMeta {
    format: u32,
    platform: String,
    plugin_id: String,
    version: String,
    entry: String,
    manifest: String,
    files: Vec<PackageFile>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageFile {
    path: String,
    length: u64,
    sha256: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PermissionChanges {
    pub added_capabilities: Vec<String>,
    pub removed_capabilities: Vec<String>,
    pub added_commands: Vec<String>,
    pub removed_commands: Vec<String>,
}

impl PermissionChanges {
    pub fn is_empty(&self) -> bool {
        self.added_capabilities.is_empty()
            && self.removed_capabilities.is_empty()
            && self.added_commands.is_empty()
            && self.removed_commands.is_empty()
    }

    fn between(old: &Manifest, new: &Manifest) -> Self {
        let old_capabilities: HashSet<&str> = old.capabilities.iter().map(String::as_str).collect();
        let new_capabilities: HashSet<&str> = new.capabilities.iter().map(String::as_str).collect();
        let old_commands: HashSet<&str> = old.commands.iter().map(|c| c.id.as_str()).collect();
        let new_commands: HashSet<&str> = new.commands.iter().map(|c| c.id.as_str()).collect();
        Self {
            added_capabilities: new
                .capabilities
                .iter()
                .filter(|c| !old_capabilities.contains(c.as_str()))
                .cloned()
                .collect(),
            removed_capabilities: old
                .capabilities
                .iter()
                .filter(|c| !new_capabilities.contains(c.as_str()))
                .cloned()
                .collect(),
            added_commands: new
                .commands
                .iter()
                .filter(|c| !old_commands.contains(c.id.as_str()))
                .map(|c| c.id.clone())
                .collect(),
            removed_commands: old
                .commands
                .iter()
                .filter(|c| !new_commands.contains(c.id.as_str()))
                .map(|c| c.id.clone())
                .collect(),
        }
    }
}

/// Result of inspecting a signed offline package without installing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackagePreview {
    pub update_url: Option<String>,
    pub id: String,
    pub name: String,
    pub version: String,
    pub platform: String,
    pub digest: String,
    pub publisher_fingerprint: String,
    pub permissions: Vec<String>,
    pub has_offline_commands: bool,
    pub current_version: Option<String>,
    pub permission_changes: PermissionChanges,
    pub needs_permission_confirmation: bool,
}

/// Summary printed by the packaging tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackSummary {
    pub id: String,
    pub version: String,
    pub entry: String,
    pub digest: String,
    pub public_key: String,
    pub fingerprint: String,
}

pub fn parse_public_key_hex(value: &str) -> Result<[u8; 32], String> {
    let raw = hex::decode(value.trim())
        .map_err(|_| "发布者公钥必须是 64 位十六进制字符串".to_string())?;
    raw.try_into()
        .map_err(|_| "发布者公钥必须是 32 字节（64 位十六进制）".to_string())
}

pub fn public_key_hex(key: &[u8; 32]) -> String {
    hex::encode(key)
}

pub fn key_fingerprint(key: &[u8; 32]) -> String {
    hex::encode(Sha256::digest(key))
}

pub fn default_trusted_keys() -> Result<Vec<[u8; 32]>, String> {
    let configured = option_env!("RUSTCOM_PUBLISHER_KEY").unwrap_or(BUILT_IN_PUBLISHER_KEY);
    let key = parse_public_key_hex(configured).map_err(|e| format!("发布者公钥配置无效 · {e}"))?;
    Ok(vec![key])
}

/// Generates a fresh Ed25519 key pair and returns its PKCS#8 v2 document plus public key.
pub fn generate_pkcs8() -> Result<(Vec<u8>, [u8; 32]), String> {
    let rng = ring::rand::SystemRandom::new();
    let document =
        Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| "无法生成 Ed25519 密钥".to_string())?;
    let bytes = document.as_ref().to_vec();
    let public = public_key_from_pkcs8(&bytes)?;
    Ok((bytes, public))
}

pub fn public_key_from_pkcs8(private_key: &[u8]) -> Result<[u8; 32], String> {
    let pair = Ed25519KeyPair::from_pkcs8(private_key)
        .map_err(|_| "无效的 Ed25519 私钥（需要 PKCS#8 v2）".to_string())?;
    pair.public_key()
        .as_ref()
        .try_into()
        .map_err(|_| "无效的 Ed25519 公钥长度".to_string())
}

pub(super) fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn safe_entry_name(entry: &str) -> bool {
    let bytes = entry.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b".-_".contains(c))
        && entry.ends_with(".exe")
        && entry != "plugin.json"
}

fn read_bounded(path: &Path, max: usize, too_large: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("{} · {e}", path.display()))?;
    let mut data = Vec::new();
    file.take(max.saturating_add(1) as u64)
        .read_to_end(&mut data)
        .map_err(|e| format!("{} · {e}", path.display()))?;
    if data.len() > max {
        return Err(too_large.to_string());
    }
    Ok(data)
}

fn local_regular_file(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let path = dir.join(name);
    let meta = fs::symlink_metadata(&path).map_err(|e| format!("{name} · {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!("文件必须是插件目录内的普通文件 · {name}"));
    }
    if path
        .canonicalize()
        .map_err(|e| format!("{name} · {e}"))?
        .parent()
        != Some(dir)
    {
        return Err(format!("文件必须位于插件目录内 · {name}"));
    }
    Ok(path)
}

/// Packs a directory containing exactly `plugin.json` and the declared entry executable.
///
/// The directory must not contain extra files, subdirectories or symlinks.
pub fn pack_directory(
    input: &Path,
    private_key: &[u8],
    output: &Path,
) -> Result<PackSummary, String> {
    let input_meta = fs::symlink_metadata(input).map_err(|e| format!("无法读取插件目录 · {e}"))?;
    if input_meta.file_type().is_symlink() {
        return Err("插件包目录不能是符号链接".into());
    }
    if !input_meta.is_dir() {
        return Err("插件包输入必须是目录".into());
    }
    let source = input
        .canonicalize()
        .map_err(|e| format!("无法解析插件目录 · {e}"))?;
    let manifest_bytes = read_bounded(
        &local_regular_file(&source, "plugin.json")?,
        MAX_MANIFEST_BYTES,
        "插件清单超过 64 KiB",
    )?;
    let manifest_text = std::str::from_utf8(&manifest_bytes)
        .map_err(|_| "插件清单必须是 UTF-8 文本".to_string())?;
    let manifest: Manifest =
        serde_json::from_slice(&manifest_bytes).map_err(|e| format!("清单错误 · {e}"))?;
    manifest.validate()?;
    if !safe_entry_name(&manifest.entry) || manifest.entry == "plugin.json" {
        return Err("入口必须是插件目录下的 .exe 文件名（小写英文）".into());
    }
    let entry_path = local_regular_file(&source, &manifest.entry)?;
    let entry_bytes = read_bounded(&entry_path, MAX_PACKAGE_ENTRY_BYTES, "插件入口超过 64 MiB")?;

    let mut actual_names: Vec<std::ffi::OsString> = Vec::new();
    for item in fs::read_dir(&source).map_err(|e| format!("无法读取插件目录 · {e}"))? {
        let item = item.map_err(|e| format!("无法读取插件目录 · {e}"))?;
        let file_type = item
            .file_type()
            .map_err(|e| format!("无法读取插件目录 · {e}"))?;
        let name = item.file_name();
        if file_type.is_symlink() {
            return Err(format!(
                "插件包目录不接受符号链接 · {}",
                name.to_string_lossy()
            ));
        }
        if !file_type.is_file() {
            return Err(format!(
                "插件包目录只允许 plugin.json 和入口程序，不接受子目录 · {}",
                name.to_string_lossy()
            ));
        }
        actual_names.push(name);
    }
    let mut expected_names = vec![
        std::ffi::OsString::from("plugin.json"),
        std::ffi::OsString::from(&manifest.entry),
    ];
    actual_names.sort();
    expected_names.sort();
    if actual_names != expected_names {
        return Err(
            "插件包目录必须且只能包含 plugin.json 和清单声明的入口程序，不能包含其他文件".into(),
        );
    }

    let manifest_sha256 = hex::encode(Sha256::digest(&manifest_bytes));
    let entry_sha256 = hex::encode(Sha256::digest(&entry_bytes));
    let meta = PackageMeta {
        format: PACKAGE_FORMAT,
        platform: PACKAGE_PLATFORM.into(),
        plugin_id: manifest.id.clone(),
        version: manifest.version.clone(),
        entry: manifest.entry.clone(),
        manifest: manifest_text.to_owned(),
        files: vec![
            PackageFile {
                path: "plugin.json".into(),
                length: manifest_bytes.len() as u64,
                sha256: manifest_sha256,
            },
            PackageFile {
                path: manifest.entry.clone(),
                length: entry_bytes.len() as u64,
                sha256: entry_sha256,
            },
        ],
    };
    let meta_bytes = serde_json::to_vec(&meta).map_err(|e| format!("无法生成包元数据 · {e}"))?;
    if meta_bytes.len() > MAX_PACKAGE_META_BYTES {
        return Err("离线包元数据超过 64 KiB".into());
    }

    let pair = Ed25519KeyPair::from_pkcs8(private_key)
        .map_err(|_| "无效的 Ed25519 私钥（需要 PKCS#8 v2）".to_string())?;
    let public: [u8; 32] = pair
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| "无效的 Ed25519 公钥长度".to_string())?;
    let signature = pair.sign(&meta_bytes);
    if signature.as_ref().len() != PACKAGE_SIGNATURE_BYTES {
        return Err("签名长度无效".into());
    }

    let mut container = Vec::with_capacity(
        (HEADER_BYTES as usize) + meta_bytes.len() + entry_bytes.len() + PACKAGE_SIGNATURE_BYTES,
    );
    container.extend_from_slice(PACKAGE_MAGIC);
    container.extend_from_slice(&(meta_bytes.len() as u32).to_le_bytes());
    container.extend_from_slice(&meta_bytes);
    container.extend_from_slice(&entry_bytes);
    container.extend_from_slice(signature.as_ref());
    let digest = hex::encode(Sha256::digest(&container));

    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("无法创建输出目录 · {e}"))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("无法创建离线包临时文件 · {e}"))?;
    temp.as_file_mut()
        .write_all(&container)
        .map_err(|e| format!("无法写入离线包 · {e}"))?;
    temp.as_file()
        .sync_all()
        .map_err(|e| format!("无法同步离线包 · {e}"))?;
    temp.persist(output)
        .map_err(|e| format!("无法写入离线包 · {}", e.error))?;

    Ok(PackSummary {
        id: manifest.id,
        version: manifest.version,
        entry: manifest.entry,
        digest,
        public_key: public_key_hex(&public),
        fingerprint: key_fingerprint(&public),
    })
}

#[derive(Debug)]
pub(crate) struct VerifiedPackage {
    pub manifest: Manifest,
    pub manifest_bytes: Vec<u8>,
    pub platform: String,
    pub entry_length: u64,
    pub entry_sha256: String,
    pub entry_offset: u64,
    pub package_digest: String,
    pub publisher_fingerprint: String,
}

pub(crate) fn preview(verified: &VerifiedPackage, existing: Option<&Entry>) -> PackagePreview {
    let current_version = existing.map(|entry| entry.manifest.version.clone());
    let permission_changes = existing.map_or_else(PermissionChanges::default, |entry| {
        PermissionChanges::between(&entry.manifest, &verified.manifest)
    });
    let needs_permission_confirmation = current_version.is_none() || !permission_changes.is_empty();
    PackagePreview {
        update_url: verified.manifest.update_url.clone(),
        id: verified.manifest.id.clone(),
        name: verified.manifest.name.clone(),
        version: verified.manifest.version.clone(),
        platform: verified.platform.clone(),
        digest: verified.package_digest.clone(),
        publisher_fingerprint: verified.publisher_fingerprint.clone(),
        permissions: verified.manifest.capabilities.clone(),
        has_offline_commands: verified
            .manifest
            .commands
            .iter()
            .any(|command| !command.serial),
        current_version,
        permission_changes,
        needs_permission_confirmation,
    }
}

/// Verifies a `.rcom-plugin` container without executing anything.
///
/// The Ed25519 signature is checked before metadata is parsed. After that, the
/// manifest, platform, file list, exact lengths, SHA-256 digests and EOF layout
/// are all validated.
pub(crate) fn verify_package(path: &Path, keys: &[[u8; 32]]) -> Result<VerifiedPackage, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("无法读取离线插件包 · {e}"))?;
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        return Err("拒绝符号链接形式的离线插件包".into());
    }
    if !file_type.is_file() {
        return Err("离线插件包必须是普通文件".into());
    }
    let file_len = meta.len();
    let min_len = HEADER_BYTES + PACKAGE_SIGNATURE_BYTES as u64 + 2;
    let max_len = HEADER_BYTES
        + MAX_PACKAGE_META_BYTES as u64
        + MAX_PACKAGE_ENTRY_BYTES as u64
        + PACKAGE_SIGNATURE_BYTES as u64;
    if file_len < min_len {
        return Err("离线插件包已损坏或长度不足".into());
    }
    if file_len > max_len {
        return Err("离线插件包超过大小限制".into());
    }
    let mut file = File::open(path).map_err(|e| format!("无法打开离线插件包 · {e}"))?;
    let mut header = [0u8; 13];
    file.read_exact(&mut header)
        .map_err(|_| "离线插件包已损坏或长度不足".to_string())?;
    if &header[..PACKAGE_MAGIC.len()] != PACKAGE_MAGIC {
        return Err("不是有效的离线插件包（标识不匹配）".into());
    }
    let meta_len = u32::from_le_bytes(
        header[PACKAGE_MAGIC.len()..]
            .try_into()
            .expect("header length"),
    ) as usize;
    if meta_len == 0 || meta_len > MAX_PACKAGE_META_BYTES {
        return Err(format!("离线包元数据为空或超过 64 KiB（{meta_len} 字节）"));
    }
    let meta_end = HEADER_BYTES + meta_len as u64;
    if file_len < meta_end + PACKAGE_SIGNATURE_BYTES as u64 {
        return Err("离线插件包已损坏或被截断".into());
    }
    let mut meta_bytes = vec![0u8; meta_len];
    file.read_exact(&mut meta_bytes)
        .map_err(|_| "离线插件包已损坏或被截断".to_string())?;
    file.seek(SeekFrom::Start(file_len - PACKAGE_SIGNATURE_BYTES as u64))
        .map_err(|e| format!("无法读取离线插件包 · {e}"))?;
    let mut signature = [0u8; PACKAGE_SIGNATURE_BYTES];
    file.read_exact(&mut signature)
        .map_err(|_| "离线插件包已损坏或被截断".to_string())?;

    if keys.is_empty() {
        return Err("没有配置受信任的发布者公钥".into());
    }
    let mut matched_key = None;
    for key in keys {
        if UnparsedPublicKey::new(&signature::ED25519, key.as_slice())
            .verify(&meta_bytes, &signature)
            .is_ok()
        {
            matched_key = Some(*key);
            break;
        }
    }
    let matched_key =
        matched_key.ok_or_else(|| "离线包签名验证失败：发布者不受信任或包已损坏".to_string())?;

    // Only parse metadata after its signature has been verified.
    let mut meta: PackageMeta =
        serde_json::from_slice(&meta_bytes).map_err(|e| format!("离线包元数据无效 · {e}"))?;
    if meta.format != PACKAGE_FORMAT {
        return Err(format!(
            "不支持的离线包格式版本（{}），仅支持 {}",
            meta.format, PACKAGE_FORMAT
        ));
    }
    if meta.platform != PACKAGE_PLATFORM {
        return Err(format!(
            "不支持的插件平台「{}」，仅支持 {}",
            meta.platform, PACKAGE_PLATFORM
        ));
    }
    if meta.manifest.len() > MAX_MANIFEST_BYTES {
        return Err("插件清单超过 64 KiB".into());
    }
    let manifest_bytes = std::mem::take(&mut meta.manifest).into_bytes();
    let manifest: Manifest =
        serde_json::from_slice(&manifest_bytes).map_err(|e| format!("清单错误 · {e}"))?;
    manifest.validate()?;
    if !safe_entry_name(&manifest.entry) || !safe_entry_name(&meta.entry) {
        return Err("入口必须是插件目录下的 .exe 文件名（小写英文）".into());
    }
    if manifest.id != meta.plugin_id
        || manifest.version != meta.version
        || manifest.entry != meta.entry
    {
        return Err("离线包元数据与插件清单不一致".into());
    }
    if meta.files.len() != 2 {
        return Err("离线包文件列表无效：只能包含 plugin.json 与声明的入口程序".into());
    }
    let mut manifest_file = None;
    let mut entry_file = None;
    for item in &meta.files {
        if item.path == "plugin.json" {
            if manifest_file.replace(item).is_some() {
                return Err("离线包文件列表存在重复项".into());
            }
        } else if item.path == meta.entry {
            if entry_file.replace(item).is_some() {
                return Err("离线包文件列表存在重复项".into());
            }
        } else {
            return Err(format!("离线包包含不允许的文件 · {}", item.path));
        }
    }
    let Some(manifest_file) = manifest_file else {
        return Err("离线包文件列表缺少 plugin.json".into());
    };
    let Some(entry_file) = entry_file else {
        return Err("离线包文件列表缺少入口程序".into());
    };
    if manifest_file.length != manifest_bytes.len() as u64 {
        return Err("插件清单长度与元数据不一致".into());
    }
    if entry_file.length > MAX_PACKAGE_ENTRY_BYTES as u64 {
        return Err("插件入口超过 64 MiB".into());
    }
    let expected_len = meta_end + entry_file.length + PACKAGE_SIGNATURE_BYTES as u64;
    if file_len != expected_len {
        return Err("离线包长度与元数据不一致或包含多余数据".into());
    }
    if !valid_sha256(&manifest_file.sha256) || !valid_sha256(&entry_file.sha256) {
        return Err("离线包摘要格式无效".into());
    }
    if hex::encode(Sha256::digest(&manifest_bytes)) != manifest_file.sha256 {
        return Err("插件清单摘要不匹配，离线包已损坏或被篡改".into());
    }

    file.seek(SeekFrom::Start(meta_end))
        .map_err(|e| format!("无法读取离线插件包 · {e}"))?;
    let mut entry_hash = Sha256::new();
    let mut package_hash = Sha256::new();
    package_hash.update(header);
    package_hash.update(&meta_bytes);
    let mut remaining = entry_file.length;
    let mut buffer = [0u8; 32 * 1024];
    while remaining > 0 {
        let want = buffer.len().min(remaining as usize);
        let read = file
            .read(&mut buffer[..want])
            .map_err(|e| format!("无法读取离线插件包 · {e}"))?;
        if read == 0 {
            return Err("离线插件包已损坏或被截断".into());
        }
        entry_hash.update(&buffer[..read]);
        package_hash.update(&buffer[..read]);
        remaining -= read as u64;
    }
    package_hash.update(signature);
    if hex::encode(entry_hash.finalize()) != entry_file.sha256 {
        return Err("入口程序摘要不匹配，离线包已损坏或被篡改".into());
    }

    Ok(VerifiedPackage {
        manifest,
        manifest_bytes,
        platform: meta.platform.clone(),
        entry_length: entry_file.length,
        entry_sha256: entry_file.sha256.clone(),
        entry_offset: meta_end,
        package_digest: hex::encode(package_hash.finalize()),
        publisher_fingerprint: key_fingerprint(&matched_key),
    })
}

/// Writes the verified manifest and entry into a fresh directory, re-hashing the
/// payload while copying so a package modified after inspection is rejected.
pub(crate) fn write_installed_files(
    package_path: &Path,
    verified: &VerifiedPackage,
    dir: &Path,
) -> Result<(), String> {
    write_new_file(&dir.join("plugin.json"), &verified.manifest_bytes)?;
    let mut source = File::open(package_path).map_err(|e| format!("无法读取离线插件包 · {e}"))?;
    source
        .seek(SeekFrom::Start(verified.entry_offset))
        .map_err(|e| format!("无法读取离线插件包 · {e}"))?;
    let entry_path = dir.join(&verified.manifest.entry);
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&entry_path)
        .map_err(|e| format!("无法写入入口程序 · {e}"))?;
    let mut entry_hash = Sha256::new();
    let mut remaining = verified.entry_length;
    let mut buffer = [0u8; 32 * 1024];
    while remaining > 0 {
        let want = buffer.len().min(remaining as usize);
        let read = source
            .read(&mut buffer[..want])
            .map_err(|e| format!("无法读取离线插件包 · {e}"))?;
        if read == 0 {
            return Err("离线插件包在安装期间被截断".into());
        }
        entry_hash.update(&buffer[..read]);
        out.write_all(&buffer[..read])
            .map_err(|e| format!("无法写入入口程序 · {e}"))?;
        remaining -= read as u64;
    }
    out.sync_all()
        .map_err(|e| format!("无法同步入口程序 · {e}"))?;
    if hex::encode(entry_hash.finalize()) != verified.entry_sha256 {
        return Err("离线插件包在安装期间发生改变，请重新选择".into());
    }
    Ok(())
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("无法写入插件文件 · {e}"))?;
    file.write_all(bytes)
        .map_err(|e| format!("无法写入插件文件 · {e}"))?;
    file.sync_all()
        .map_err(|e| format!("无法同步插件文件 · {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use rustcom_plugin_api::Manifest;
    use std::fs;

    const ENTRY: &[u8] = b"fake-entry-executable-bytes";

    fn keypair() -> (Ed25519KeyPair, [u8; 32]) {
        let rng = SystemRandom::new();
        let document = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();
        let public: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
        (pair, public)
    }

    fn basic_manifest(version: &str) -> String {
        format!(
            r#"{{"schema":1,"id":"test.meta","name":"Meta Test","version":"{version}","api_min":1,"api_max":1,"entry":"meta.exe","capabilities":["command"],"commands":[{{"id":"check","title":"Check"}}]}}"#
        )
    }

    fn meta_for(manifest: &str, entry: &[u8]) -> PackageMeta {
        let parsed: Manifest = serde_json::from_str(manifest).unwrap();
        PackageMeta {
            format: PACKAGE_FORMAT,
            platform: PACKAGE_PLATFORM.into(),
            plugin_id: parsed.id.clone(),
            version: parsed.version.clone(),
            entry: parsed.entry.clone(),
            manifest: manifest.to_owned(),
            files: vec![
                PackageFile {
                    path: "plugin.json".into(),
                    length: manifest.len() as u64,
                    sha256: hex::encode(Sha256::digest(manifest.as_bytes())),
                },
                PackageFile {
                    path: parsed.entry.clone(),
                    length: entry.len() as u64,
                    sha256: hex::encode(Sha256::digest(entry)),
                },
            ],
        }
    }

    fn container(pair: &Ed25519KeyPair, meta: &PackageMeta, entry: &[u8]) -> Vec<u8> {
        let meta_bytes = serde_json::to_vec(meta).unwrap();
        let signature = pair.sign(&meta_bytes);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(PACKAGE_MAGIC);
        bytes.extend_from_slice(&(meta_bytes.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&meta_bytes);
        bytes.extend_from_slice(entry);
        bytes.extend_from_slice(signature.as_ref());
        bytes
    }

    fn verify_bytes(bytes: &[u8], keys: &[[u8; 32]]) -> Result<VerifiedPackage, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.rcom-plugin");
        fs::write(&path, bytes).unwrap();
        verify_package(&path, keys)
    }

    #[test]
    fn signed_container_verifies_and_computes_digest() {
        let (pair, public) = keypair();
        let manifest = basic_manifest("1.0.0");
        let meta = meta_for(&manifest, ENTRY);
        let bytes = container(&pair, &meta, ENTRY);
        let verified = verify_bytes(&bytes, &[public]).unwrap();
        assert_eq!(verified.manifest.id, "test.meta");
        assert_eq!(verified.manifest.version, "1.0.0");
        assert_eq!(verified.manifest_bytes, manifest.as_bytes());
        assert_eq!(verified.entry_sha256, hex::encode(Sha256::digest(ENTRY)));
        assert_eq!(verified.entry_length, ENTRY.len() as u64);
        assert_eq!(verified.package_digest, hex::encode(Sha256::digest(&bytes)));
        assert_eq!(verified.publisher_fingerprint, key_fingerprint(&public));
        assert_eq!(verified.platform, "windows-x86_64");
    }

    #[test]
    fn signature_is_verified_before_metadata_is_parsed() {
        let (pair, public) = keypair();
        let (_other, other_public) = keypair();
        let manifest = basic_manifest("1.0.0");
        let meta = meta_for(&manifest, ENTRY);
        let bytes = container(&pair, &meta, ENTRY);

        let error = verify_bytes(&bytes, &[other_public]).unwrap_err();
        assert!(error.contains("不受信任"), "{error}");
        let error = verify_bytes(&bytes, &[]).unwrap_err();
        assert!(error.contains("公钥"), "{error}");

        let mut bad_sig = bytes.clone();
        let last = bad_sig.len() - 1;
        bad_sig[last] ^= 0x01;
        let error = verify_bytes(&bad_sig, &[public]).unwrap_err();
        assert!(error.contains("签名"), "{error}");

        // Changing a metadata byte breaks the signature before JSON is trusted.
        let mut bad_meta = bytes.clone();
        let marker = b"\"version\":\"1.0.0\"";
        let pos = bad_meta
            .windows(marker.len())
            .position(|window| window == marker)
            .unwrap();
        bad_meta[pos + marker.len() - 1] = b'9';
        let error = verify_bytes(&bad_meta, &[public]).unwrap_err();
        assert!(error.contains("签名"), "{error}");
    }

    #[test]
    fn rejects_wrong_platform_format_and_metadata_mismatch() {
        let (pair, public) = keypair();
        let manifest = basic_manifest("1.0.0");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.platform = "linux-x86_64".into();
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("不支持的插件平台"), "{error}");
        assert!(error.contains("windows-x86_64"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.format = 2;
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("格式版本"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.plugin_id = "other.id".into();
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("不一致"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.version = "9.9.9".into();
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("不一致"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.entry = "other.exe".into();
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("不一致"), "{error}");
    }

    #[test]
    fn rejects_manifest_entry_hashes_and_invalid_manifests() {
        let (pair, public) = keypair();
        let manifest = basic_manifest("1.0.0");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.files[0].sha256 = "0".repeat(64);
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("清单摘要不匹配"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.files[1].sha256 = "0".repeat(64);
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("入口程序摘要不匹配"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.files[0].sha256 = "ABC".into();
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("摘要格式"), "{error}");

        let incompatible = r#"{"schema":1,"id":"test.meta","name":"Meta Test","version":"1.0.0","api_min":9,"api_max":9,"entry":"meta.exe","capabilities":["command"],"commands":[{"id":"check","title":"Check"}]}"#.to_string();
        let meta = meta_for(&incompatible, ENTRY);
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("API 版本不兼容"), "{error}");

        let traversal = r#"{"schema":1,"id":"test.meta","name":"Meta Test","version":"1.0.0","api_min":1,"api_max":1,"entry":"../evil.exe","capabilities":["command"],"commands":[{"id":"check","title":"Check"}]}"#.to_string();
        let meta = meta_for(&traversal, ENTRY);
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("入口必须"), "{error}");
    }

    #[test]
    fn rejects_extra_duplicate_and_traversal_file_entries() {
        let (pair, public) = keypair();
        let manifest = basic_manifest("1.0.0");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.files.push(PackageFile {
            path: "extra.txt".into(),
            length: 0,
            sha256: hex::encode(Sha256::digest([])),
        });
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("文件列表无效"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.files[1].path = "plugin.json".into();
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("重复项"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.files[0].path = "../plugin.json".into();
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("不允许的文件"), "{error}");

        let mut meta = meta_for(&manifest, ENTRY);
        meta.files.pop();
        let error = verify_bytes(&container(&pair, &meta, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("文件列表无效"), "{error}");
    }

    #[test]
    fn rejects_size_limits_trailing_bytes_and_corruption() {
        let (pair, public) = keypair();
        let manifest = basic_manifest("1.0.0");
        let meta = meta_for(&manifest, ENTRY);
        let bytes = container(&pair, &meta, ENTRY);

        // Oversized metadata length in the header.
        let mut huge_meta = Vec::new();
        huge_meta.extend_from_slice(PACKAGE_MAGIC);
        huge_meta.extend_from_slice(&((MAX_PACKAGE_META_BYTES + 1) as u32).to_le_bytes());
        huge_meta.extend_from_slice(&vec![b'a'; MAX_PACKAGE_META_BYTES + 1]);
        huge_meta.extend_from_slice(&[0u8; PACKAGE_SIGNATURE_BYTES]);
        let error = verify_bytes(&huge_meta, &[public]).unwrap_err();
        assert!(error.contains("元数据"), "{error}");

        let mut zero_meta = Vec::new();
        zero_meta.extend_from_slice(PACKAGE_MAGIC);
        zero_meta.extend_from_slice(&0u32.to_le_bytes());
        zero_meta.extend_from_slice(&[0u8; 2]);
        zero_meta.extend_from_slice(&[0u8; PACKAGE_SIGNATURE_BYTES]);
        let error = verify_bytes(&zero_meta, &[public]).unwrap_err();
        assert!(error.contains("元数据"), "{error}");

        let mut meta_entry = meta_for(&manifest, ENTRY);
        meta_entry.files[1].length = MAX_PACKAGE_ENTRY_BYTES as u64 + 1;
        let error = verify_bytes(&container(&pair, &meta_entry, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("入口超过 64 MiB"), "{error}");

        let mut meta_manifest = meta_for(&manifest, ENTRY);
        meta_manifest.files[0].length += 1;
        let error = verify_bytes(&container(&pair, &meta_manifest, ENTRY), &[public]).unwrap_err();
        assert!(error.contains("清单长度"), "{error}");

        let mut trailing = bytes.clone();
        let split = trailing.len() - PACKAGE_SIGNATURE_BYTES;
        trailing.insert(split, 0x42);
        let error = verify_bytes(&trailing, &[public]).unwrap_err();
        assert!(error.contains("多余数据"), "{error}");

        let mut bad_magic = bytes.clone();
        bad_magic[0] ^= 0x01;
        let error = verify_bytes(&bad_magic, &[public]).unwrap_err();
        assert!(error.contains("标识"), "{error}");

        let truncated = &bytes[..bytes.len() - 1];
        assert!(verify_bytes(truncated, &[public]).is_err());
        let short = &bytes[..20];
        let error = verify_bytes(short, &[public]).unwrap_err();
        assert!(error.contains("损坏"), "{error}");
    }

    #[test]
    fn permission_changes_diff_capabilities_and_commands_in_order() {
        let old: Manifest = serde_json::from_str(
            r#"{"schema":1,"id":"test.meta","name":"Meta Test","version":"1.0.0","api_min":5,"api_max":5,"entry":"meta.exe","capabilities":["command","serial.exchange","serial.flash"],"commands":[{"id":"check","title":"Check"},{"id":"a","title":"A","serial":true},{"id":"b","title":"B","serial":true}]}"#,
        )
        .unwrap();
        let new: Manifest = serde_json::from_str(
            r#"{"schema":1,"id":"test.meta","name":"Meta Test","version":"2.0.0","api_min":5,"api_max":5,"entry":"meta.exe","capabilities":["command","serial.exchange","serial.observe","serial.stream"],"commands":[{"id":"check","title":"Check"},{"id":"c","title":"C","serial":true}]}"#,
        )
        .unwrap();
        let changes = PermissionChanges::between(&old, &new);
        assert!(!changes.is_empty());
        assert_eq!(
            changes.added_capabilities,
            vec!["serial.observe".to_string(), "serial.stream".to_string()]
        );
        assert_eq!(
            changes.removed_capabilities,
            vec!["serial.flash".to_string()]
        );
        assert_eq!(changes.added_commands, vec!["c".to_string()]);
        assert_eq!(
            changes.removed_commands,
            vec!["a".to_string(), "b".to_string()]
        );
        assert!(PermissionChanges::between(&old, &old).is_empty());
    }

    #[test]
    fn built_in_key_and_key_helpers_are_valid() {
        let key = parse_public_key_hex(BUILT_IN_PUBLISHER_KEY).unwrap();
        assert_eq!(public_key_hex(&key), BUILT_IN_PUBLISHER_KEY);
        assert_ne!(key, [0u8; 32]);
        let keys = default_trusted_keys().unwrap();
        assert_eq!(keys, vec![key]);
        assert_eq!(key_fingerprint(&key).len(), 64);

        let (pkcs8, public) = generate_pkcs8().unwrap();
        assert_eq!(public_key_from_pkcs8(&pkcs8).unwrap(), public);
        assert!(public_key_from_pkcs8(b"not-a-key").is_err());
        assert!(parse_public_key_hex("zz").is_err());
        assert!(safe_entry_name("meta.exe"));
        assert!(!safe_entry_name("../evil.exe"));
        assert!(!safe_entry_name("plugin.json"));
    }

    #[test]
    fn desktop_replaces_legacy_directory_without_enabling_or_deleting_it() {
        let config = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let (pair, public) = keypair();
        let id = "test.meta";
        let path = config.path().join("plugins.json");
        let exe = external.path().join("meta.exe");
        fs::write(external.path().join("plugin.json"), basic_manifest("1.0.0")).unwrap();
        fs::write(&exe, ENTRY).unwrap();
        let mut dev = crate::Host::at_with_keys(config.path(), &[public]).unwrap();
        dev.import(external.path()).unwrap();
        dev.set_enabled(id, true).unwrap();
        let legacy = serde_json::to_vec(&dev.entries).unwrap();
        fs::write(&path, &legacy).unwrap();
        let mut host = crate::Host::desktop_at(config.path(), &[public]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), legacy);
        assert!(host.requires_signed_package(id));
        assert!(!host.list()[0].enabled);
        assert!(host.import(external.path()).unwrap_err().contains("签名包"));
        assert!(host.set_enabled(id, true).is_err());
        assert!(host.invoke(id, "check", "").is_err());
        let pkg = config.path().join("meta.rcom-plugin");
        fs::write(
            &pkg,
            container(&pair, &meta_for(&basic_manifest("2.0.0"), ENTRY), ENTRY),
        )
        .unwrap();
        host.install_package(&pkg, true).unwrap();
        assert_eq!(fs::read(path.with_extension("json.bak")).unwrap(), legacy);
        let registry: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(registry["schema"], 1);
        assert!(!host.requires_signed_package(id));
        assert!(!host.list()[0].enabled);
        assert_eq!(host.rollback_version(id), None);
        assert!(host.rollback(id).is_err());
        assert!(host.entries[0].package.as_ref().unwrap().rollback.is_none());
        host.set_enabled(id, true).unwrap();
        assert_eq!(fs::read(path.with_extension("json.bak")).unwrap(), legacy);
        host.remove(id).unwrap();
        assert_eq!(fs::read(exe).unwrap(), ENTRY);
    }

    #[test]
    fn desktop_allows_old_managed_packages_but_never_directory_rollback() {
        let config = tempfile::tempdir().unwrap();
        let root = config.path().canonicalize().unwrap();
        let external = tempfile::tempdir().unwrap();
        let (pair, public) = keypair();
        let id = "test.meta";
        let pkg = root.join("test.rcom-plugin");
        let signed = |v| container(&pair, &meta_for(&basic_manifest(v), ENTRY), ENTRY);
        fs::write(external.path().join("plugin.json"), basic_manifest("0.1.0")).unwrap();
        fs::write(external.path().join("meta.exe"), ENTRY).unwrap();
        let mut dev = crate::Host::at_with_keys(&root, &[public]).unwrap();
        dev.import(external.path()).unwrap();
        fs::write(&pkg, signed("1.0.0")).unwrap();
        dev.install_package(&pkg, true).unwrap();
        dev.set_enabled(id, true).unwrap();
        assert_eq!(dev.rollback_version(id).as_deref(), Some("0.1.0"));
        fs::rename(root.join("plugins"), root.join("packages")).unwrap();
        let source = &mut dev.entries[0].source;
        *source = root
            .join("packages")
            .join(id)
            .join(source.file_name().unwrap());
        fs::write(
            root.join("plugins.json"),
            serde_json::to_vec(&dev.entries).unwrap(),
        )
        .unwrap();
        let mut host = crate::Host::desktop_at(&root, &[public]).unwrap();
        assert!(host.list()[0].enabled);
        assert_eq!(host.rollback_version(id), None);
        assert!(host.rollback(id).is_err());
        fs::write(&pkg, signed("2.0.0")).unwrap();
        host.install_package(&pkg, true).unwrap();
        assert!(
            host.entries[0]
                .source
                .starts_with(root.join("plugins").join(id))
        );
        let mut reopened = crate::Host::desktop_at(&root, &[public]).unwrap();
        assert_eq!(reopened.rollback_version(id).as_deref(), Some("1.0.0"));
        assert_eq!(reopened.rollback(id).unwrap(), "1.0.0");
        assert!(reopened.list()[0].enabled);
        assert_eq!(reopened.entries[0].source, dev.entries[0].source);
        let untrusted = crate::Host::desktop_at(&root, &[]).unwrap();
        assert!(!untrusted.list()[0].enabled);
    }

    #[test]
    fn newer_registry_blocks_open_and_writes_from_already_open_hosts() {
        let config = tempfile::tempdir().unwrap();
        let path = config.path().join("plugins.json");
        let mut host = crate::Host::desktop_at(config.path(), &[]).unwrap();
        let newer = br#"{"schema":2,"entries":[]}"#;
        fs::write(&path, newer).unwrap();
        assert!(crate::Host::at(config.path()).is_err());
        assert!(host.commit(vec![]).is_err());
        assert_eq!(fs::read(&path).unwrap(), newer);
        assert!(!path.with_extension("json.bak").exists());
    }
}
