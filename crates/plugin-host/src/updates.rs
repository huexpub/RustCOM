//! Signed release feeds shared by the packager and desktop update center.
use crate::package::{self, PACKAGE_PLATFORM};
use ring::signature::{self, Ed25519KeyPair, UnparsedPublicKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

pub const MAX_FEED: u64 = 64 * 1024;
pub const MAX_FILE: u64 = 256 * 1024 * 1024;
pub const APP: &str = "rustcom";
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
    fn validate(&self) -> Result<Version, String> {
        if self.schema != 1
            || self.platform != PACKAGE_PLATFORM
            || self.size == 0
            || self.size > MAX_FILE
            || self.sha256.len() != 64
            || hex::decode(&self.sha256).is_err()
        {
            return Err("更新格式、平台、大小或摘要无效".into());
        }
        if self.target != APP
            && !self.target.strip_prefix("plugin:").is_some_and(|id| {
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            })
        {
            return Err("未知更新目标".into());
        }
        if self.url != "rustcom.exe" {
            https(&self.url)?;
        } else if self.target != APP {
            return Err("插件更新包需要 HTTPS 地址".into());
        }
        Version::parse(&self.version).map_err(err)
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
        let keys = match (target, option_env!("RUSTCOM_UPDATE_KEY")) {
            (APP, Some(value)) => vec![package::parse_public_key_hex(value)?],
            _ => package::default_trusted_keys()?,
        };
        Self::verify(data, target, current, &keys)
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
        let current = Version::parse(current).map_err(err)?;
        Ok(version.cmp_precedence(&current).is_gt().then_some(release))
    }
    pub fn verify_file(&self, input: impl Read) -> Result<(), String> {
        let (size, hash) = digest(input)?;
        if self.size != size || self.sha256 != hash {
            return Err("更新内容与签名清单不符".into());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_feed_binds_target_version_and_bytes() {
        let (key, public) = package::generate_pkcs8().unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"content").unwrap();
        let mut release = Release::sign(APP, "1.10.0", "rustcom.exe", file.path(), &key).unwrap();
        let data = serde_json::to_vec(&release).unwrap();
        let check = |bytes: &[u8], version: &str| Release::verify(bytes, APP, version, &[public]);
        let new = check(&data, "1.9.0").unwrap().unwrap();
        new.verify_file(&b"content"[..]).unwrap();
        assert!(new.verify_file(&b"changed"[..]).is_err());
        for version in ["1.10.0", "1.10.0+build", "2.0.0"] {
            assert!(check(&data, version).unwrap().is_none());
        }
        assert!(Release::verify(&data, "plugin:rustcom", "0.0.1", &[public]).is_err());
        assert!(Release::verify(&data, APP, "0.0.1", &[[1; 32]]).is_err());
        release.version = "2.0.0".into();
        assert!(check(&serde_json::to_vec(&release).unwrap(), "1.0.0").is_err());
        for url in [
            "http://example.org",
            "file:///c:/tool.exe",
            "https://a:b@example.org",
            "../rustcom.exe",
        ] {
            assert!(https(url).is_err());
        }
        let plugin = Release::sign(
            "plugin:demo",
            "1.0.1",
            "https://example.org/demo.rcom-plugin",
            file.path(),
            &key,
        )
        .unwrap();
        let data = serde_json::to_vec(&plugin).unwrap();
        assert!(
            Release::verify(&data, "plugin:demo", "1.0.0", &[public])
                .unwrap()
                .is_some()
        );
        assert!(check(&data, "0.1.0").is_err());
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
    let (id, version, url) = &sources[0];
    assert_eq!(Some(url), first.update_url.as_ref());
    assert_eq!(version, &first.version);
    let target = format!("plugin:{id}");
    let available = Release::check(&feed, &target, version).unwrap().unwrap();
    available.verify_file(File::open(&new).unwrap()).unwrap();
    assert!(available.verify_file(File::open(&old).unwrap()).is_err());
    let next = host.install_package(&new, true).unwrap();
    assert_eq!(next.version, available.version);
    assert_eq!(&next.id, id);
    drop(host);
    let mut host = open();
    assert_eq!(host.update_sources()[0].1, next.version);
    assert!(
        Release::check(&feed, &target, &next.version)
            .unwrap()
            .is_none()
    );
    assert_eq!(host.rollback(id).unwrap(), first.version);
    assert_eq!(host.update_sources(), sources);
    host.set_enabled(id, false).unwrap();
    assert!(host.update_sources().is_empty());
}
