//! GitHub Release metadata for the main executable and signed feeds for plugins.
use crate::package::{self, PACKAGE_PLATFORM};
use ring::signature::{self, Ed25519KeyPair, UnparsedPublicKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

pub const MAX_FEED: u64 = 64 * 1024;
pub const MAX_RELEASE_JSON: u64 = 256 * 1024;
pub const MAX_FILE: u64 = 256 * 1024 * 1024;

/// Signed update feed used by enabled plugins that declare `update_url`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub schema: u32,
    pub target: String,
    pub platform: String,
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub signature: String,
}

/// Single-file update resolved from GitHub's latest Release JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainRelease {
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

/// Resolved plugin update endpoint derived from `manifest.update_url`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReleaseEndpoint {
    /// GitHub or Gitea `/releases/latest` JSON API endpoint.
    GitRelease(String),
    /// Legacy static Ed25519-signed JSON feed.
    SignedFeed(String),
}

/// Newer `.rcom-plugin` package discovered from a GitHub / Gitea release or signed feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginRelease {
    pub plugin_id: String,
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub notes: String,
}

#[derive(Deserialize)]
struct LatestReleaseJson {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<LatestAssetJson>,
}

#[derive(Deserialize)]
struct LatestAssetJson {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn https(value: &str) -> Result<url::Url, String> {
    let url = url::Url::parse(value).map_err(|_| "更新地址无效")?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || value.len() > 2048
        || value.chars().any(char::is_whitespace)
    {
        return Err("更新地址需要 HTTPS，不能含登录信息或片段".into());
    }
    Ok(url)
}

fn digest(input: impl Read) -> Result<(u64, String), String> {
    let mut sha = Sha256::new();
    let mut input = input.take(MAX_FILE + 1);
    let mut size = 0;
    let mut buffer = [0u8; 65536];
    loop {
        let n = input.read(&mut buffer).map_err(err)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
        size += n as u64;
    }
    if size == 0 || size > MAX_FILE {
        return Err("更新文件为空或超过 256 MiB".into());
    }
    Ok((size, hex::encode(sha.finalize())))
}

fn valid_plugin_target(target: &str) -> bool {
    target.strip_prefix("plugin:").is_some_and(|id| {
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    })
}

fn parse_version_tuple(raw: &str) -> Option<(u64, u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if let Ok(sv) = Version::parse(trimmed) {
        return Some((sv.major, sv.minor, sv.patch, 0));
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() == 4
        && parts
            .iter()
            .all(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Some((
            parts[0].parse().ok()?,
            parts[1].parse().ok()?,
            parts[2].parse().ok()?,
            parts[3].parse().ok()?,
        ));
    }
    None
}

impl Release {
    fn message(&self) -> Vec<u8> {
        serde_json::to_vec(&(
            "rustcom-update",
            self.schema,
            &self.target,
            &self.platform,
            &self.version,
            &self.url,
            self.size,
            &self.sha256,
        ))
        .expect("scalar JSON")
    }

    fn validate(&self) -> Result<(u64, u64, u64, u64), String> {
        if self.schema != 1
            || self.platform != PACKAGE_PLATFORM
            || self.size == 0
            || self.size > MAX_FILE
            || self.sha256.len() != 64
            || hex::decode(&self.sha256).is_err()
        {
            return Err("更新格式、平台、大小或摘要无效".into());
        }
        if !valid_plugin_target(&self.target) {
            return Err("插件更新目标无效".into());
        }
        https(&self.url)?;
        parse_version_tuple(&self.version).ok_or_else(|| "插件版本格式无效".to_string())
    }

    pub fn sign(
        target: &str,
        version: &str,
        url: &str,
        file: &Path,
        key: &[u8],
    ) -> Result<Self, String> {
        let (size, sha256) = digest(File::open(file).map_err(err)?)?;
        let mut release = Self {
            schema: 1,
            target: target.into(),
            platform: PACKAGE_PLATFORM.into(),
            version: version.into(),
            url: url.into(),
            size,
            sha256,
            signature: String::new(),
        };
        release.validate()?;
        let key = Ed25519KeyPair::from_pkcs8(key).map_err(|_| "发布私钥无效")?;
        release.signature = hex::encode(key.sign(&release.message()));
        Ok(release)
    }

    pub fn check(data: &[u8], target: &str, current: &str) -> Result<Option<Self>, String> {
        Self::verify(data, target, current, &package::default_trusted_keys()?)
    }

    fn verify(
        data: &[u8],
        target: &str,
        current: &str,
        keys: &[[u8; 32]],
    ) -> Result<Option<Self>, String> {
        if data.len() as u64 > MAX_FEED {
            return Err("更新清单超过 64 KiB".into());
        }
        let release: Self = serde_json::from_slice(data).map_err(err)?;
        if release.target != target {
            return Err("更新目标不匹配".into());
        }
        let version = release.validate()?;
        let sig = hex::decode(&release.signature).map_err(err)?;
        let msg = release.message();
        if !keys.iter().any(|key| {
            UnparsedPublicKey::new(&signature::ED25519, key)
                .verify(&msg, &sig)
                .is_ok()
        }) {
            return Err("更新清单签名不受信任".into());
        }
        let current =
            parse_version_tuple(current).ok_or_else(|| "当前插件版本格式无效".to_string())?;
        Ok((version > current).then_some(release))
    }

    pub fn verify_file(&self, input: impl Read) -> Result<(), String> {
        let (size, hash) = digest(input)?;
        if self.size != size || self.sha256 != hash {
            return Err("更新内容与签名清单不符".into());
        }
        Ok(())
    }
}

fn parse_release_tag(value: &str) -> Option<[u32; 4]> {
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() != 4
        || parts
            .iter()
            .any(|part| part.len() != 2 || !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let year = parts[0].parse().ok()?;
    let month: u32 = parts[1].parse().ok()?;
    let day: u32 = parts[2].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some([year, month, day, parts[3].parse().ok()?])
}

fn parse_current_version(value: &str) -> Option<[u32; 4]> {
    let value = value.strip_prefix('v').unwrap_or(value);
    if value.is_empty() || value.len() > 32 {
        return None;
    }
    let mut parts = [0u32; 4];
    let mut count = 0;
    for part in value.split('.') {
        if count == 4
            || part.is_empty()
            || part.len() > 5
            || !part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        parts[count] = part.parse().ok()?;
        count += 1;
    }
    (count > 0).then_some(parts)
}

impl MainRelease {
    /// Parses GitHub's `/releases/latest` response and returns a newer release asset.
    pub fn check(data: &[u8], current: &str) -> Result<Option<Self>, String> {
        if data.len() as u64 > MAX_RELEASE_JSON {
            return Err("Release 信息超过 256 KiB".into());
        }
        let latest: LatestReleaseJson = serde_json::from_slice(data).map_err(err)?;
        if latest.draft || latest.prerelease {
            return Err("最新 Release 不能是草稿或预发布".into());
        }
        let remote = parse_release_tag(&latest.tag_name)
            .ok_or_else(|| "Release 标签格式无效，需要 YY.MM.DD.HH".to_string())?;
        let mut asset = None;
        for item in latest.assets {
            if item.name == "rustcom.exe" && asset.replace(item).is_some() {
                return Err("Release 包含多个 rustcom.exe 资产".into());
            }
        }
        let asset = asset.ok_or_else(|| "最新 Release 缺少 rustcom.exe 单文件资产".to_string())?;
        let url = https(&asset.browser_download_url)?;
        if url.host_str() != Some("github.com")
            || !url.path().contains("/releases/download/")
            || !url.path().ends_with("/rustcom.exe")
        {
            return Err("Release 下载地址不是 GitHub 的 rustcom.exe 资产".into());
        }
        if asset.size == 0 || asset.size > MAX_FILE {
            return Err("Release 文件为空或超过 256 MiB".into());
        }
        let sha256 = match asset.digest {
            None => None,
            Some(digest) => {
                let hash = digest
                    .strip_prefix("sha256:")
                    .ok_or_else(|| "Release 摘要格式无效".to_string())?;
                if hash.len() != 64
                    || !hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err("Release 摘要格式无效".into());
                }
                Some(hash.to_owned())
            }
        };
        let current =
            parse_current_version(current).ok_or_else(|| "当前程序版本格式无效".to_string())?;
        if remote <= current {
            return Ok(None);
        }
        Ok(Some(Self {
            version: latest.tag_name,
            url: asset.browser_download_url,
            size: asset.size,
            sha256,
        }))
    }

    pub fn verify_file(&self, input: impl Read) -> Result<(), String> {
        let (size, hash) = digest(input)?;
        if self.size != size {
            return Err("下载文件长度与 Release 不符".into());
        }
        if let Some(expected) = &self.sha256
            && expected != &hash
        {
            return Err("下载文件 SHA-256 与 Release 不符".into());
        }
        Ok(())
    }
}

/// Convert a GitHub or Gitea repository URL into its `/releases/latest` JSON API endpoint,
/// or fall back to `SignedFeed` for static `.json` feed URLs.
pub fn resolve_release_api(update_url: &str) -> Result<ReleaseEndpoint, String> {
    let url = https(update_url)?;
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let trimmed_path = url.path().trim_matches('/');
    if host == "api.github.com" && trimmed_path.ends_with("/releases/latest") {
        return Ok(ReleaseEndpoint::GitRelease(update_url.to_owned()));
    }
    if trimmed_path.starts_with("api/v1/repos/") && trimmed_path.ends_with("/releases/latest") {
        return Ok(ReleaseEndpoint::GitRelease(update_url.to_owned()));
    }
    let segs: Vec<&str> = trimmed_path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() == 2 && !segs[1].to_ascii_lowercase().ends_with(".json") {
        let owner = segs[0];
        let repo = segs[1].strip_suffix(".git").unwrap_or(segs[1]);
        if !owner.is_empty() && !repo.is_empty() {
            if host == "github.com" {
                return Ok(ReleaseEndpoint::GitRelease(format!(
                    "https://api.github.com/repos/{owner}/{repo}/releases/latest"
                )));
            }
            let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
            return Ok(ReleaseEndpoint::GitRelease(format!(
                "https://{host}{port}/api/v1/repos/{owner}/{repo}/releases/latest"
            )));
        }
    }
    Ok(ReleaseEndpoint::SignedFeed(update_url.to_owned()))
}

impl PluginRelease {
    pub fn from_signed_feed(plugin_id: &str, release: Release) -> Self {
        Self {
            plugin_id: plugin_id.to_owned(),
            version: release.version,
            url: release.url,
            size: release.size,
            sha256: Some(release.sha256),
            notes: String::new(),
        }
    }

    /// Parses a GitHub or Gitea `/releases/latest` JSON response and extracts a newer `.rcom-plugin`.
    pub fn check_git_release(
        data: &[u8],
        plugin_id: &str,
        current: &str,
    ) -> Result<Option<Self>, String> {
        if data.len() as u64 > MAX_RELEASE_JSON {
            return Err("Release 信息超过 256 KiB".into());
        }
        let latest: LatestReleaseJson = serde_json::from_slice(data).map_err(err)?;
        if latest.draft || latest.prerelease {
            return Ok(None);
        }
        let remote_str = latest.tag_name.trim().trim_start_matches(['v', 'V']);
        let remote = parse_version_tuple(remote_str).ok_or_else(|| {
            format!(
                "Release 标签格式无效，需要 SemVer 或 YY.MM.DD.HH：{}",
                latest.tag_name
            )
        })?;
        let current =
            parse_version_tuple(current).ok_or_else(|| "当前插件版本格式无效".to_string())?;
        if remote <= current {
            return Ok(None);
        }
        let mut rcom_assets: Vec<&LatestAssetJson> = latest
            .assets
            .iter()
            .filter(|a| a.name.to_ascii_lowercase().ends_with(".rcom-plugin"))
            .collect();
        if rcom_assets.is_empty() {
            return Err("最新 Release 未包含 .rcom-plugin 附件".into());
        }
        let prefix = format!("{plugin_id}-").to_ascii_lowercase();
        let chosen = if let Some(exact) = rcom_assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().starts_with(&prefix))
            .copied()
        {
            exact
        } else if rcom_assets.len() == 1 {
            rcom_assets.remove(0)
        } else {
            return Err(format!("最新 Release 含多个 .rcom-plugin，未匹配到 {plugin_id}"));
        };
        https(&chosen.browser_download_url)?;
        if chosen.size == 0 || chosen.size > MAX_FILE {
            return Err("Release 插件包为空或超过 256 MiB".into());
        }
        let sha256 = match &chosen.digest {
            None => None,
            Some(d) => d.strip_prefix("sha256:").and_then(|h| {
                (h.len() == 64 && hex::decode(h).is_ok()).then(|| h.to_ascii_lowercase())
            }),
        };
        let notes = latest
            .body
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join(" · ")
            .chars()
            .take(200)
            .collect();
        Ok(Some(Self {
            plugin_id: plugin_id.to_owned(),
            version: remote_str.to_owned(),
            url: chosen.browser_download_url.clone(),
            size: chosen.size,
            sha256,
            notes,
        }))
    }

    pub fn verify_file(&self, input: impl Read) -> Result<(), String> {
        let (size, hash) = digest(input)?;
        if self.size != size {
            return Err("下载的插件包大小与 Release 不符".into());
        }
        if let Some(expected) = &self.sha256
            && expected != &hash
        {
            return Err("下载的插件包 SHA-256 与 Release 不符".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_github_gitea_and_static_feed_urls() {
        assert_eq!(
            resolve_release_api("https://github.com/huexpub/rustcom-mqtt").unwrap(),
            ReleaseEndpoint::GitRelease(
                "https://api.github.com/repos/huexpub/rustcom-mqtt/releases/latest".into()
            )
        );
        assert_eq!(
            resolve_release_api("https://git.internal.example/team/rustcom-mqtt.git").unwrap(),
            ReleaseEndpoint::GitRelease(
                "https://git.internal.example/api/v1/repos/team/rustcom-mqtt/releases/latest"
                    .into()
            )
        );
        assert_eq!(
            resolve_release_api("https://files.example.com/plugins/update.json").unwrap(),
            ReleaseEndpoint::SignedFeed("https://files.example.com/plugins/update.json".into())
        );
    }

    #[test]
    fn parses_gitea_and_github_plugin_release() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "draft": false,
            "prerelease": false,
            "body": "新增日志记录功能",
            "assets": [{
                "name": "rustcom.mqtt-0.2.0.rcom-plugin",
                "browser_download_url": "https://git.internal.example/team/mqtt/releases/download/v0.2.0/rustcom.mqtt-0.2.0.rcom-plugin",
                "size": 1024
            }]
        }"#
        .as_bytes();
        let rel = PluginRelease::check_git_release(json, "rustcom.mqtt", "0.1.0")
            .unwrap()
            .unwrap();
        assert_eq!(rel.version, "0.2.0");
        assert_eq!(rel.notes, "新增日志记录功能");
        assert!(
            PluginRelease::check_git_release(json, "rustcom.mqtt", "0.2.0")
                .unwrap()
                .is_none()
        );
        let ts_json = r#"{
            "tag_name": "26.12.27.14",
            "draft": false,
            "prerelease": false,
            "body": "定时构建",
            "assets": [{
                "name": "rustcom.mqtt-26.12.27.14.rcom-plugin",
                "browser_download_url": "https://git.lotenall.com/rust/rustcom_plugin_mqtt/releases/download/26.12.27.14/rustcom.mqtt-26.12.27.14.rcom-plugin",
                "size": 2048
            }]
        }"#
        .as_bytes();
        let ts_rel = PluginRelease::check_git_release(ts_json, "rustcom.mqtt", "0.1.0")
            .unwrap()
            .unwrap();
        assert_eq!(ts_rel.version, "26.12.27.14");
        assert!(
            PluginRelease::check_git_release(ts_json, "rustcom.mqtt", "26.12.27.14")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn signed_plugin_feed_binds_target_version_and_bytes() {
        let (key, public) = package::generate_pkcs8().unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"content").unwrap();
        let mut release = Release::sign(
            "plugin:demo",
            "1.10.0",
            "https://example.org/demo.rcom-plugin",
            file.path(),
            &key,
        )
        .unwrap();
        let data = serde_json::to_vec(&release).unwrap();
        let check =
            |bytes: &[u8], version: &str| Release::verify(bytes, "plugin:demo", version, &[public]);
        let new = check(&data, "1.9.0").unwrap().unwrap();
        new.verify_file(&b"content"[..]).unwrap();
        assert!(new.verify_file(&b"changed"[..]).is_err());
        for version in ["1.10.0", "1.10.0+build", "2.0.0"] {
            assert!(check(&data, version).unwrap().is_none());
        }
        assert!(Release::verify(&data, "plugin:other", "0.0.1", &[public]).is_err());
        assert!(Release::check(&data, "plugin:demo", "0.1.0").is_err());
        release.version = "2.0.0".into();
        assert!(check(&serde_json::to_vec(&release).unwrap(), "1.0.0").is_err());
        for url in [
            "http://example.org/demo",
            "file:///c:/tool.exe",
            "https://a:b@example.org/demo",
            "https://example.org/demo#fragment",
        ] {
            assert!(Release::sign("plugin:demo", "1.0.1", url, file.path(), &key).is_err());
        }
        assert!(
            Release::sign(
                "rustcom",
                "1.0.1",
                "https://example.org/app",
                file.path(),
                &key
            )
            .is_err()
        );
    }

    fn asset_json(name: &str, url: &str, size: usize, digest: Option<&str>) -> String {
        let digest = digest.map_or_else(|| "null".to_string(), |value| format!("\"{value}\""));
        format!(
            r#"{{"name":"{name}","browser_download_url":"{url}","size":{size},"digest":{digest}}}"#
        )
    }

    fn release_json(tag: &str, assets: &[String]) -> Vec<u8> {
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"assets":[{}]}}"#,
            assets.join(",")
        )
        .into_bytes()
    }

    #[test]
    fn github_release_uses_tag_and_single_exe_asset() {
        let sha = hex::encode(Sha256::digest(b"content"));
        let url = "https://github.com/huexpub/RustCOM/releases/download/26.12.20.11/rustcom.exe";
        let data = release_json(
            "26.12.20.11",
            &[asset_json(
                "rustcom.exe",
                url,
                7,
                Some(&format!("sha256:{sha}")),
            )],
        );
        let newer = MainRelease::check(&data, "0.1.0").unwrap().unwrap();
        assert_eq!(newer.version, "26.12.20.11");
        assert_eq!(newer.url, url);
        assert_eq!(newer.sha256.as_deref(), Some(sha.as_str()));
        newer.verify_file(&b"content"[..]).unwrap();
        assert!(newer.verify_file(&b"changed"[..]).is_err());
        for current in ["26.12.20.11", "26.12.20.12", "26.12.21.00"] {
            assert!(MainRelease::check(&data, current).unwrap().is_none());
        }
        assert!(MainRelease::check(&data, "dev").is_err());

        let no_digest = release_json("26.12.20.11", &[asset_json("rustcom.exe", url, 7, None)]);
        let newer = MainRelease::check(&no_digest, "26.12.19.23")
            .unwrap()
            .unwrap();
        assert_eq!(newer.sha256, None);
        newer.verify_file(&b"content"[..]).unwrap();
        assert!(newer.verify_file(&b"other"[..]).is_err());
        let collision = release_json("26.12.20.24", &[asset_json("rustcom.exe", url, 7, None)]);
        assert!(
            MainRelease::check(&collision, "26.12.20.23")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn github_release_rejects_invalid_tag_assets_and_limits() {
        let url = "https://github.com/huexpub/RustCOM/releases/download/26.12.20.11/rustcom.exe";
        let good = asset_json(
            "rustcom.exe",
            url,
            7,
            Some(&format!("sha256:{}", "a".repeat(64))),
        );
        assert!(
            MainRelease::check(
                &release_json("v26.12.20.11", std::slice::from_ref(&good)),
                "0.1.0",
            )
            .unwrap_err()
            .contains("标签")
        );
        assert!(
            MainRelease::check(
                &release_json("26.12.32.11", std::slice::from_ref(&good)),
                "0.1.0",
            )
            .unwrap_err()
            .contains("标签")
        );
        assert!(
            MainRelease::check(&release_json("26.12.20.11", &[]), "0.1.0")
                .unwrap_err()
                .contains("缺少")
        );
        assert!(
            MainRelease::check(
                &release_json("26.12.20.11", &[good.clone(), good.clone()]),
                "0.1.0"
            )
            .unwrap_err()
            .contains("多个")
        );
        assert!(
            MainRelease::check(
                &release_json(
                    "26.12.20.11",
                    &[asset_json(
                        "rustcom.exe",
                        &url.replace("https://", "http://"),
                        7,
                        None
                    )]
                ),
                "0.1.0"
            )
            .is_err()
        );
        assert!(
            MainRelease::check(
                &release_json(
                    "26.12.20.11",
                    &[asset_json(
                        "rustcom.exe",
                        "https://example.org/releases/download/26.12.20.11/rustcom.exe",
                        7,
                        None
                    )]
                ),
                "0.1.0"
            )
            .unwrap_err()
            .contains("GitHub")
        );
        assert!(
            MainRelease::check(
                &release_json(
                    "26.12.20.11",
                    &[asset_json("rustcom.exe", url, 7, Some("md5:abcd"))]
                ),
                "0.1.0"
            )
            .unwrap_err()
            .contains("摘要")
        );
        assert!(
            MainRelease::check(
                &release_json("26.12.20.11", &[asset_json("rustcom.exe", url, 0, None)]),
                "0.1.0"
            )
            .unwrap_err()
            .contains("为空")
        );
        assert!(
            MainRelease::check(&vec![b' '; MAX_RELEASE_JSON as usize + 1], "0.1.0")
                .unwrap_err()
                .contains("256 KiB")
        );
        let prerelease = br#"{"tag_name":"26.12.20.11","prerelease":true,"assets":[]}"#;
        assert!(MainRelease::check(prerelease, "0.1.0").is_err());
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires two signed versions and a signed plugin feed"]
fn installed_plugin_update_cycle() {
    use crate::Host;
    use std::{env, fs, path::PathBuf};
    let fixture = |key| PathBuf::from(env::var_os(key).expect("missing update fixture"));
    let old = fixture("RUSTCOM_TEST_PLUGIN_OLD");
    let new = fixture("RUSTCOM_TEST_PLUGIN_NEW");
    let feed = fs::read(fixture("RUSTCOM_TEST_PLUGIN_FEED")).unwrap();
    let root = tempfile::tempdir().unwrap();
    let open = || Host::desktop_at(root.path(), &package::default_trusted_keys().unwrap()).unwrap();
    let mut host = open();
    assert!(host.install_package(&old, false).is_err());
    let first = host.install_package(&old, true).unwrap();
    assert!(host.update_sources().is_empty());
    host.set_enabled(&first.id, true).unwrap();
    drop(host);
    let mut host = open();
    let sources = host.update_sources();
    assert_eq!(sources.len(), 1);
    let src = &sources[0];
    assert_eq!(Some(&src.url), first.update_url.as_ref());
    assert_eq!(&src.version, &first.version);
    let target = format!("plugin:{}", src.id);
    let available = Release::check(&feed, &target, &src.version).unwrap().unwrap();
    available.verify_file(File::open(&new).unwrap()).unwrap();
    assert!(available.verify_file(File::open(&old).unwrap()).is_err());
    let next = host.install_package(&new, true).unwrap();
    assert_eq!(next.version, available.version);
    assert_eq!(&next.id, &src.id);
    drop(host);
    let mut host = open();
    assert_eq!(host.update_sources()[0].version, next.version);
    assert!(
        Release::check(&feed, &target, &next.version)
            .unwrap()
            .is_none()
    );
    assert_eq!(host.rollback(&src.id).unwrap(), first.version);
    assert_eq!(host.update_sources(), sources);
    host.set_enabled(&src.id, false).unwrap();
    assert!(host.update_sources().is_empty());
}
