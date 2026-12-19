use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustcom_plugin_host::{Host, package};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const ID: &str = "test.pkg";
const EXE: &str = "pkg.exe";

fn keypair() -> (Vec<u8>, [u8; 32]) {
    let rng = SystemRandom::new();
    let document = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();
    let public: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
    (document.as_ref().to_vec(), public)
}

fn compile_fixture(dir: &Path, tag: &str) -> PathBuf {
    let source = include_str!("fixtures/greeter.rs").replace("TAG_PLACEHOLDER", tag);
    let source_path = dir.join(format!("greeter-{tag}.rs"));
    let exe_path = dir.join(format!("greeter-{tag}.exe"));
    fs::write(&source_path, source).unwrap();
    let status = Command::new("rustc")
        .args(["--edition=2024", "-C", "opt-level=0"])
        .arg(&source_path)
        .arg("-o")
        .arg(&exe_path)
        .status()
        .unwrap();
    assert!(status.success());
    fs::remove_file(source_path).unwrap();
    exe_path
}

fn manifest_v1(id: &str, version: &str) -> String {
    json!({
        "schema": 1,
        "id": id,
        "name": "Pkg Test",
        "version": version,
        "api_min": 1,
        "api_max": 1,
        "entry": EXE,
        "capabilities": ["command"],
        "commands": [{"id": "check", "title": "Check"}],
    })
    .to_string()
}

fn manifest_v2(id: &str, version: &str) -> String {
    json!({
        "schema": 1,
        "id": id,
        "name": "Pkg Test",
        "version": version,
        "api_min": 2,
        "api_max": 2,
        "entry": EXE,
        "capabilities": ["command", "serial.exchange"],
        "commands": [
            {"id": "check", "title": "Check"},
            {"id": "flash", "title": "Flash", "serial": true},
        ],
    })
    .to_string()
}

fn build_package(
    work: &Path,
    name: &str,
    manifest_text: &str,
    exe: &Path,
    private_key: &[u8],
) -> PathBuf {
    let value: Value = serde_json::from_str(manifest_text).unwrap();
    let entry = value["entry"].as_str().unwrap();
    let source = work.join(format!("source-{name}"));
    if source.exists() {
        fs::remove_dir_all(&source).unwrap();
    }
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("plugin.json"), manifest_text).unwrap();
    fs::copy(exe, source.join(entry)).unwrap();
    let output = work.join(format!("{name}.rcom-plugin"));
    package::pack_directory(&source, private_key, &output).unwrap();
    output
}

fn registry_bytes(root: &Path) -> Vec<u8> {
    fs::read(root.join("plugins.json")).unwrap_or_default()
}

fn installed_source(host: &Host, id: &str) -> PathBuf {
    let plugin = host
        .list()
        .into_iter()
        .find(|plugin| plugin.id == id)
        .expect("installed plugin");
    PathBuf::from(plugin.source)
}

fn wait_result(host: &mut Host) -> (String, Result<String, String>) {
    let start = Instant::now();
    loop {
        if let Some(result) = host.poll() {
            return result;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "plugin invocation timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn invoke(host: &mut Host, id: &str, command: &str, input: &str) -> Result<String, String> {
    host.invoke(id, command, input)?;
    let (result_id, result) = wait_result(host);
    assert_eq!(result_id, id);
    result
}

fn package_dir_names(root: &Path, id: &str) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = fs::read_dir(root.join("plugins").join(id))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    names
}

#[test]
fn valid_package_installs_disabled_runs_and_persists() {
    let work = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let (private_key, public_key) = keypair();
    let exe = compile_fixture(work.path(), "one");
    let source_dir = work.path().join("source-directory");
    fs::create_dir(&source_dir).unwrap();
    fs::write(source_dir.join("plugin.json"), manifest_v1(ID, "1.0.0")).unwrap();
    fs::copy(&exe, source_dir.join(EXE)).unwrap();
    let package_path = work.path().join("v1.rcom-plugin");
    package::pack_directory(&source_dir, &private_key, &package_path).unwrap();
    let package_bytes = fs::read(&package_path).unwrap();

    let mut host = Host::at_with_keys(config.path(), &[public_key]).unwrap();
    let preview = host.inspect_package(&package_path).unwrap();
    assert_eq!(preview.id, ID);
    assert_eq!(preview.name, "Pkg Test");
    assert_eq!(preview.version, "1.0.0");
    assert_eq!(preview.platform, "windows-x86_64");
    assert_eq!(preview.digest, hex::encode(Sha256::digest(&package_bytes)));
    assert_eq!(
        preview.publisher_fingerprint,
        package::key_fingerprint(&public_key)
    );
    assert_eq!(preview.permissions, vec!["command".to_string()]);
    assert!(preview.has_offline_commands);
    assert_eq!(preview.current_version, None);
    assert!(preview.permission_changes.is_empty());
    assert!(preview.needs_permission_confirmation);
    assert!(host.list().is_empty());
    assert!(!config.path().join("plugins.json").exists());
    assert!(!config.path().join("plugins").exists());

    let error = host.install_package(&package_path, false).unwrap_err();
    assert!(error.contains("确认"), "{error}");
    assert!(host.list().is_empty());
    assert!(!config.path().join("plugins.json").exists());
    assert!(!config.path().join("plugins").exists());

    let installed = host.install_package(&package_path, true).unwrap();
    assert_eq!(installed, preview);
    let plugins = host.list();
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0].id, ID);
    assert_eq!(plugins[0].version, "1.0.0");
    assert!(!plugins[0].enabled, "fresh package installs disabled");
    let installed_dir = PathBuf::from(&plugins[0].source);
    let packages_dir = config
        .path()
        .join("plugins")
        .join(ID)
        .canonicalize()
        .unwrap();
    assert!(
        installed_dir.starts_with(&packages_dir),
        "{installed_dir:?}"
    );
    assert_ne!(installed_dir, source_dir.canonicalize().unwrap());
    assert!(installed_dir.join("plugin.json").is_file());
    assert!(installed_dir.join(EXE).is_file());
    assert!(
        !installed_dir.join("started").exists(),
        "inspect/install must not execute"
    );
    let saved: Value = serde_json::from_slice(&registry_bytes(config.path())).unwrap();
    assert_eq!(saved["entries"][0]["package"]["format"], 1);
    assert_eq!(saved["entries"][0]["package"]["platform"], "windows-x86_64");
    assert_eq!(
        saved["entries"][0]["package"]["publisher_fingerprint"],
        package::key_fingerprint(&public_key)
    );
    assert!(host.invoke(ID, "check", "hello").is_err());

    host.set_enabled(ID, true).unwrap();
    assert_eq!(
        invoke(&mut host, ID, "check", "hello").unwrap(),
        "one:hello"
    );
    assert!(installed_dir.join("started").exists());
    drop(host);

    let mut host = Host::at_with_keys(config.path(), &[public_key]).unwrap();
    let plugins = host.list();
    assert_eq!(plugins[0].version, "1.0.0");
    assert!(plugins[0].enabled);
    assert_eq!(
        invoke(&mut host, ID, "check", "again").unwrap(),
        "one:again"
    );
    let installed_dir = PathBuf::from(&host.list()[0].source);
    let entry = installed_dir.join(EXE);
    let mut changed = fs::read(&entry).unwrap();
    changed.push(0);
    fs::write(&entry, changed).unwrap();
    host.invoke(ID, "check", "x").unwrap();
    let (result_id, result) = wait_result(&mut host);
    assert_eq!(result_id, ID);
    let error = result.unwrap_err();
    assert!(
        error.contains("已改变") || error.contains("核对来源"),
        "{error}"
    );
}

#[test]
fn permission_change_requires_confirmation_and_rollback_restores_old_version() {
    let work = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let (private_key, public_key) = keypair();
    let exe_one = compile_fixture(work.path(), "one");
    let exe_two = compile_fixture(work.path(), "two");
    let v1 = build_package(
        work.path(),
        "perm-v1",
        &manifest_v1(ID, "1.0.0"),
        &exe_one,
        &private_key,
    );
    let v2 = build_package(
        work.path(),
        "perm-v2",
        &manifest_v2(ID, "2.0.0"),
        &exe_two,
        &private_key,
    );

    let mut host = Host::at_with_keys(config.path(), &[public_key]).unwrap();
    host.install_package(&v1, true).unwrap();
    host.set_enabled(ID, true).unwrap();
    assert_eq!(invoke(&mut host, ID, "check", "a").unwrap(), "one:a");
    let old_source = installed_source(&host, ID);
    let before_registry = registry_bytes(config.path());
    let before_dirs = package_dir_names(config.path(), ID);

    let preview = host.inspect_package(&v2).unwrap();
    assert_eq!(preview.current_version.as_deref(), Some("1.0.0"));
    assert_eq!(preview.version, "2.0.0");
    assert_eq!(
        preview.permission_changes.added_capabilities,
        vec!["serial.exchange".to_string()]
    );
    assert!(preview.permission_changes.removed_capabilities.is_empty());
    assert_eq!(
        preview.permission_changes.added_commands,
        vec!["flash".to_string()]
    );
    assert!(preview.permission_changes.removed_commands.is_empty());
    assert!(preview.needs_permission_confirmation);

    let error = host.install_package(&v2, false).unwrap_err();
    assert_eq!(error, "权限已变更，需要确认");
    assert_eq!(registry_bytes(config.path()), before_registry);
    assert_eq!(package_dir_names(config.path(), ID), before_dirs);
    let plugins = host.list();
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0].version, "1.0.0");
    assert!(plugins[0].enabled);
    assert_eq!(PathBuf::from(&plugins[0].source), old_source);
    assert_eq!(host.rollback_version(ID), None);
    assert_eq!(invoke(&mut host, ID, "check", "old").unwrap(), "one:old");

    let upgraded = host.install_package(&v2, true).unwrap();
    assert_eq!(upgraded.current_version.as_deref(), Some("1.0.0"));
    let plugins = host.list();
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0].version, "2.0.0");
    assert!(plugins[0].enabled, "upgrade preserves enabled state");
    let new_source = PathBuf::from(&plugins[0].source);
    assert_ne!(new_source, old_source);
    assert!(old_source.exists(), "old package directory is preserved");
    assert_eq!(host.rollback_version(ID).as_deref(), Some("1.0.0"));
    assert_eq!(invoke(&mut host, ID, "check", "new").unwrap(), "two:new");

    drop(host);
    let mut host = Host::at_with_keys(config.path(), &[public_key]).unwrap();
    assert_eq!(host.list()[0].version, "2.0.0");
    assert!(host.list()[0].enabled);
    assert_eq!(host.rollback_version(ID).as_deref(), Some("1.0.0"));

    let restored = host.rollback(ID).unwrap();
    assert_eq!(restored, "1.0.0");
    let plugins = host.list();
    assert_eq!(plugins[0].version, "1.0.0");
    assert!(plugins[0].enabled, "rollback preserves enabled state");
    assert_eq!(PathBuf::from(&plugins[0].source), old_source);
    assert_eq!(host.rollback_version(ID), None);
    assert!(new_source.exists());
    assert_eq!(invoke(&mut host, ID, "check", "back").unwrap(), "one:back");
    let error = host.rollback(ID).unwrap_err();
    assert!(error.contains("没有可回滚"), "{error}");

    // Re-upgrading after a rollback must not overwrite the preserved v2 directory.
    host.install_package(&v2, true).unwrap();
    let re_source = PathBuf::from(&host.list()[0].source);
    assert_eq!(host.list()[0].version, "2.0.0");
    assert!(host.list()[0].enabled);
    assert_ne!(re_source, new_source);
    assert!(new_source.exists());
    assert_eq!(host.rollback_version(ID).as_deref(), Some("1.0.0"));
    assert_eq!(host.rollback(ID).unwrap(), "1.0.0");
    assert_eq!(host.list()[0].version, "1.0.0");
    drop(host);

    let host = Host::at_with_keys(config.path(), &[public_key]).unwrap();
    assert_eq!(host.list()[0].version, "1.0.0");
    assert_eq!(host.rollback_version(ID), None);
}

#[test]
fn same_permission_upgrade_downgrade_and_directory_import_upgrade() {
    let work = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let (private_key, public_key) = keypair();
    let exe_one = compile_fixture(work.path(), "one");
    let exe_oneb = compile_fixture(work.path(), "oneb");
    let exe_two = compile_fixture(work.path(), "two");
    let v1 = build_package(
        work.path(),
        "same-v1",
        &manifest_v1(ID, "1.0.0"),
        &exe_one,
        &private_key,
    );
    let v1b = build_package(
        work.path(),
        "same-v1b",
        &manifest_v1(ID, "1.1.0"),
        &exe_oneb,
        &private_key,
    );
    let mut host = Host::at_with_keys(config.path(), &[public_key]).unwrap();

    host.install_package(&v1, true).unwrap();
    host.set_enabled(ID, true).unwrap();
    let preview = host.inspect_package(&v1b).unwrap();
    assert_eq!(preview.current_version.as_deref(), Some("1.0.0"));
    assert!(preview.permission_changes.is_empty());
    assert!(!preview.needs_permission_confirmation);
    let before_registry = registry_bytes(config.path());
    let error = host.install_package(&v1b, false).unwrap_err();
    assert!(error.contains("确认"), "{error}");
    assert!(!error.contains("权限已变更"), "{error}");
    assert_eq!(registry_bytes(config.path()), before_registry);
    assert_eq!(host.list()[0].version, "1.0.0");

    host.install_package(&v1b, true).unwrap();
    assert_eq!(host.list()[0].version, "1.1.0");
    assert!(host.list()[0].enabled);
    assert_eq!(host.rollback_version(ID).as_deref(), Some("1.0.0"));
    assert_eq!(invoke(&mut host, ID, "check", "up").unwrap(), "oneb:up");

    // Explicit package downgrade is allowed with confirmation.
    host.install_package(&v1, true).unwrap();
    assert_eq!(host.list()[0].version, "1.0.0");
    assert!(host.list()[0].enabled);
    assert_eq!(host.rollback_version(ID).as_deref(), Some("1.1.0"));
    assert_eq!(invoke(&mut host, ID, "check", "down").unwrap(), "one:down");
    let restored = host.rollback(ID).unwrap();
    assert_eq!(restored, "1.1.0");
    assert!(host.list()[0].enabled);
    assert_eq!(invoke(&mut host, ID, "check", "roll").unwrap(), "oneb:roll");

    // Directory-imported plugins can be upgraded by a package and rolled back.
    let dir_source = work.path().join("directory-plugin");
    fs::create_dir_all(&dir_source).unwrap();
    fs::write(
        dir_source.join("plugin.json"),
        manifest_v1("test.dir", "1.0.0"),
    )
    .unwrap();
    fs::copy(&exe_one, dir_source.join(EXE)).unwrap();
    host.import(&dir_source).unwrap();
    assert!(host.import(&dir_source).is_err());
    assert!(
        !host
            .list()
            .iter()
            .find(|p| p.id == "test.dir")
            .unwrap()
            .enabled
    );
    host.set_enabled("test.dir", true).unwrap();
    assert_eq!(
        invoke(&mut host, "test.dir", "check", "dir").unwrap(),
        "one:dir"
    );
    let dir_canonical = dir_source.canonicalize().unwrap();
    assert_eq!(
        PathBuf::from(
            &host
                .list()
                .iter()
                .find(|p| p.id == "test.dir")
                .unwrap()
                .source
        ),
        dir_canonical
    );
    let dir_v2 = build_package(
        work.path(),
        "dir-v2",
        &manifest_v2("test.dir", "2.0.0"),
        &exe_two,
        &private_key,
    );
    host.install_package(&dir_v2, true).unwrap();
    assert_eq!(
        host.list()
            .iter()
            .find(|p| p.id == "test.dir")
            .unwrap()
            .version,
        "2.0.0"
    );
    assert_eq!(host.rollback_version("test.dir").as_deref(), Some("1.0.0"));
    assert_eq!(
        invoke(&mut host, "test.dir", "check", "pkg").unwrap(),
        "two:pkg"
    );
    assert_eq!(host.rollback("test.dir").unwrap(), "1.0.0");
    let restored = host
        .list()
        .into_iter()
        .find(|p| p.id == "test.dir")
        .unwrap();
    assert_eq!(restored.version, "1.0.0");
    assert!(restored.enabled);
    assert_eq!(PathBuf::from(&restored.source), dir_canonical);
    assert_eq!(host.rollback_version("test.dir"), None);
    assert_eq!(
        invoke(&mut host, "test.dir", "check", "back").unwrap(),
        "one:back"
    );
}

#[test]
fn tampered_untrusted_corrupt_and_failed_installs_leave_current_intact() {
    let work = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let (private_key, public_key) = keypair();
    let (_other_key, other_public) = keypair();
    assert_ne!(public_key, other_public);
    let exe_one = compile_fixture(work.path(), "one");
    let exe_two = compile_fixture(work.path(), "two");
    let v1 = build_package(
        work.path(),
        "tamper-v1",
        &manifest_v1(ID, "1.0.0"),
        &exe_one,
        &private_key,
    );
    let v2 = build_package(
        work.path(),
        "tamper-v2",
        &manifest_v2(ID, "2.0.0"),
        &exe_two,
        &private_key,
    );
    let valid_bytes = fs::read(&v2).unwrap();

    let mut tampered_entry = valid_bytes.clone();
    let payload_byte = tampered_entry.len() - 64 - 1;
    tampered_entry[payload_byte] ^= 0xff;
    let tampered_entry_path = work.path().join("tampered-entry.rcom-plugin");
    fs::write(&tampered_entry_path, tampered_entry).unwrap();

    let mut tampered_meta = valid_bytes.clone();
    tampered_meta[13] ^= 0x01;
    let tampered_meta_path = work.path().join("tampered-meta.rcom-plugin");
    fs::write(&tampered_meta_path, tampered_meta).unwrap();

    let mut tampered_sig = valid_bytes.clone();
    let last = tampered_sig.len() - 1;
    tampered_sig[last] ^= 0x01;
    let tampered_sig_path = work.path().join("tampered-sig.rcom-plugin");
    fs::write(&tampered_sig_path, tampered_sig).unwrap();

    let mut bad_magic = valid_bytes.clone();
    bad_magic[0] ^= 0x01;
    let bad_magic_path = work.path().join("bad-magic.rcom-plugin");
    fs::write(&bad_magic_path, bad_magic).unwrap();

    let truncated_path = work.path().join("truncated.rcom-plugin");
    fs::write(&truncated_path, &valid_bytes[..20]).unwrap();

    let mut trailing = valid_bytes.clone();
    let split = trailing.len() - 64;
    trailing.insert(split, 0x42);
    let trailing_path = work.path().join("trailing.rcom-plugin");
    fs::write(&trailing_path, trailing).unwrap();

    let empty_path = work.path().join("empty.rcom-plugin");
    fs::write(&empty_path, []).unwrap();

    let mut host = Host::at_with_keys(config.path(), &[public_key]).unwrap();
    host.install_package(&v1, true).unwrap();
    host.set_enabled(ID, true).unwrap();
    assert_eq!(invoke(&mut host, ID, "check", "a").unwrap(), "one:a");
    let source = installed_source(&host, ID);
    let before_registry = registry_bytes(config.path());
    let before_dirs = package_dir_names(config.path(), ID);

    // A preview must not be trusted later: install revalidates the file at the path.
    let stale_path = work.path().join("stale.rcom-plugin");
    fs::copy(&v2, &stale_path).unwrap();
    let stale_preview = host.inspect_package(&stale_path).unwrap();
    assert_eq!(stale_preview.current_version.as_deref(), Some("1.0.0"));
    assert!(!stale_preview.permission_changes.is_empty());
    let mut stale_bytes = fs::read(&stale_path).unwrap();
    let stale_payload = stale_bytes.len() - 64 - 1;
    stale_bytes[stale_payload] ^= 0xff;
    fs::write(&stale_path, stale_bytes).unwrap();
    let stale_error = host.install_package(&stale_path, true).unwrap_err();
    assert!(stale_error.contains("摘要"), "{stale_error}");
    assert_eq!(registry_bytes(config.path()), before_registry);
    assert_eq!(package_dir_names(config.path(), ID), before_dirs);
    assert_eq!(host.list()[0].version, "1.0.0");
    assert!(host.list()[0].enabled);
    assert_eq!(PathBuf::from(&host.list()[0].source), source);

    let cases: [(&Path, &str); 7] = [
        (&tampered_entry_path, "摘要"),
        (&tampered_meta_path, "签名"),
        (&tampered_sig_path, "签名"),
        (&bad_magic_path, "标识"),
        (&truncated_path, "损坏"),
        (&trailing_path, "多余数据"),
        (&empty_path, "损坏"),
    ];
    for (path, expected) in cases {
        let inspect_error = host.inspect_package(path).unwrap_err();
        assert!(
            inspect_error.contains(expected),
            "{path:?}: {inspect_error}"
        );
        let install_error = host.install_package(path, true).unwrap_err();
        assert!(
            install_error.contains(expected),
            "{path:?}: {install_error}"
        );
        assert_eq!(registry_bytes(config.path()), before_registry, "{path:?}");
        assert_eq!(
            package_dir_names(config.path(), ID),
            before_dirs,
            "{path:?}"
        );
        let plugins = host.list();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].version, "1.0.0");
        assert!(plugins[0].enabled);
        assert_eq!(PathBuf::from(&plugins[0].source), source);
        assert_eq!(host.rollback_version(ID), None);
        assert_eq!(
            invoke(&mut host, ID, "check", "still").unwrap(),
            "one:still"
        );
    }

    // A validly signed package from a different publisher is rejected.
    let untrusted = build_package(
        work.path(),
        "untrusted-v2",
        &manifest_v2(ID, "2.0.0"),
        &exe_two,
        &_other_key,
    );
    assert_eq!(registry_bytes(config.path()), before_registry);
    let inspect_error = host.inspect_package(&untrusted).unwrap_err();
    assert!(inspect_error.contains("不受信任"), "{inspect_error}");
    let install_error = host.install_package(&untrusted, true).unwrap_err();
    assert!(install_error.contains("不受信任"), "{install_error}");
    assert_eq!(registry_bytes(config.path()), before_registry);
    assert_eq!(package_dir_names(config.path(), ID), before_dirs);
    assert_eq!(host.list()[0].version, "1.0.0");
    let dir_error = host.install_package(work.path(), true).unwrap_err();
    assert!(dir_error.contains("普通文件"), "{dir_error}");
    assert_eq!(registry_bytes(config.path()), before_registry);
    assert_eq!(host.list()[0].version, "1.0.0");

    // Extraction failure (plugins path is a file) leaves the registry untouched.
    let blocked = tempfile::tempdir().unwrap();
    fs::write(blocked.path().join("plugins"), b"blocked").unwrap();
    let mut fresh = Host::at_with_keys(blocked.path(), &[public_key]).unwrap();
    let error = fresh.install_package(&v2, true).unwrap_err();
    assert!(error.contains("无法创建插件目录"), "{error}");
    assert!(fresh.list().is_empty());
    assert!(!blocked.path().join("plugins.json").exists());
}

#[test]
fn rollback_rejects_tampered_target_and_leaves_current_intact() {
    let work = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let (private_key, public_key) = keypair();
    let exe_one = compile_fixture(work.path(), "one");
    let exe_two = compile_fixture(work.path(), "two");
    let v1 = build_package(
        work.path(),
        "rb-v1",
        &manifest_v1(ID, "1.0.0"),
        &exe_one,
        &private_key,
    );
    let v2 = build_package(
        work.path(),
        "rb-v2",
        &manifest_v2(ID, "2.0.0"),
        &exe_two,
        &private_key,
    );
    let mut host = Host::at_with_keys(config.path(), &[public_key]).unwrap();
    host.install_package(&v1, true).unwrap();
    host.set_enabled(ID, true).unwrap();
    let old_source = installed_source(&host, ID);
    host.install_package(&v2, true).unwrap();
    let new_source = installed_source(&host, ID);
    assert_eq!(host.list()[0].version, "2.0.0");
    assert_eq!(host.rollback_version(ID).as_deref(), Some("1.0.0"));
    let before_registry = registry_bytes(config.path());

    // Corrupt the preserved old executable; rollback must fail without changing current.
    let old_entry = old_source.join(EXE);
    let mut bytes = fs::read(&old_entry).unwrap();
    bytes.push(1);
    fs::write(&old_entry, bytes).unwrap();
    let error = host.rollback(ID).unwrap_err();
    assert!(
        error.contains("回滚目标文件已改变") || error.contains("回滚目标无效"),
        "{error}"
    );
    assert_eq!(registry_bytes(config.path()), before_registry);
    let plugins = host.list();
    assert_eq!(plugins[0].version, "2.0.0");
    assert!(plugins[0].enabled);
    assert_eq!(PathBuf::from(&plugins[0].source), new_source);
    assert_eq!(host.rollback_version(ID).as_deref(), Some("1.0.0"));
    assert_eq!(invoke(&mut host, ID, "check", "two").unwrap(), "two:two");

    // Missing rollback directory also fails without changing current.
    fs::remove_dir_all(&old_source).unwrap();
    let error = host.rollback(ID).unwrap_err();
    assert!(error.contains("回滚目标无效"), "{error}");
    assert_eq!(registry_bytes(config.path()), before_registry);
    assert_eq!(host.list()[0].version, "2.0.0");
    assert!(host.list()[0].enabled);
    assert_eq!(PathBuf::from(&host.list()[0].source), new_source);
    assert_eq!(
        invoke(&mut host, ID, "check", "still").unwrap(),
        "two:still"
    );
}

#[test]
fn legacy_registry_and_directory_import_remain_compatible() {
    let work = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let exe = compile_fixture(work.path(), "legacy");
    let source = work.path().join("legacy-plugin");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("plugin.json"),
        manifest_v1("test.legacy", "0.1.0"),
    )
    .unwrap();
    fs::copy(&exe, source.join(EXE)).unwrap();

    let mut host = Host::at(config.path()).unwrap();
    host.import(&source).unwrap();
    assert!(host.import(&source).is_err());
    let saved: Value = serde_json::from_slice(&registry_bytes(config.path())).unwrap();
    let object = saved["entries"][0].as_object().unwrap();
    assert!(object.contains_key("source"));
    assert!(object.contains_key("manifest"));
    assert!(object.contains_key("enabled"));
    assert!(object.contains_key("digest"));
    assert!(
        !object.contains_key("package"),
        "directory imports keep legacy shape"
    );
    assert!(!saved["entries"][0]["enabled"].as_bool().unwrap());
    host.set_enabled("test.legacy", true).unwrap();
    assert_eq!(
        invoke(&mut host, "test.legacy", "check", "legacy").unwrap(),
        "legacy:legacy"
    );
    drop(host);

    let mut host = Host::at(config.path()).unwrap();
    let plugins = host.list();
    assert_eq!(plugins.len(), 1);
    assert!(plugins[0].enabled);
    assert_eq!(plugins[0].version, "0.1.0");
    assert_eq!(
        invoke(&mut host, "test.legacy", "check", "again").unwrap(),
        "legacy:again"
    );
    host.remove("test.legacy").unwrap();
    assert!(source.exists());
    assert!(host.list().is_empty());
}

#[test]
fn cli_keygen_public_pack_and_input_rejections() {
    let work = tempfile::tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_plugin-pack");
    let key_path = work.path().join("keys").join("publisher.pk8");
    let first = Command::new(bin)
        .arg("keygen")
        .arg(&key_path)
        .output()
        .unwrap();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(key_path.exists());
    let public_hex = String::from_utf8(first.stdout).unwrap().trim().to_string();
    assert_eq!(public_hex.len(), 64, "{public_hex}");
    let public_key = package::parse_public_key_hex(&public_hex).unwrap();
    let original_key = fs::read(&key_path).unwrap();

    let second = Command::new(bin)
        .arg("keygen")
        .arg(&key_path)
        .output()
        .unwrap();
    assert!(!second.status.success(), "keygen must refuse to overwrite");
    assert_eq!(fs::read(&key_path).unwrap(), original_key);

    let public = Command::new(bin)
        .arg("public")
        .arg(&key_path)
        .output()
        .unwrap();
    assert!(
        public.status.success(),
        "{}",
        String::from_utf8_lossy(&public.stderr)
    );
    assert_eq!(String::from_utf8(public.stdout).unwrap().trim(), public_hex);

    let exe = compile_fixture(work.path(), "cli");
    let source = work.path().join("cli-package");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("plugin.json"), manifest_v1("test.cli", "1.0.0")).unwrap();
    fs::copy(&exe, source.join(EXE)).unwrap();
    let output = work.path().join("out").join("test-cli.rcom-plugin");
    let packed = Command::new(bin)
        .arg("pack")
        .arg(&source)
        .arg(&key_path)
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        packed.status.success(),
        "{}",
        String::from_utf8_lossy(&packed.stderr)
    );
    assert!(output.exists());
    assert!(String::from_utf8_lossy(&packed.stdout).contains("test.cli"));
    let config = tempfile::tempdir().unwrap();
    let host = Host::at_with_keys(config.path(), &[public_key]).unwrap();
    let preview = host.inspect_package(&output).unwrap();
    assert_eq!(preview.id, "test.cli");
    assert_eq!(preview.version, "1.0.0");
    assert_eq!(
        preview.publisher_fingerprint,
        package::key_fingerprint(&public_key)
    );

    // Extra file is rejected.
    let extra_source = work.path().join("extra-package");
    fs::create_dir(&extra_source).unwrap();
    fs::write(
        extra_source.join("plugin.json"),
        manifest_v1("test.cli", "1.0.0"),
    )
    .unwrap();
    fs::copy(&exe, extra_source.join(EXE)).unwrap();
    fs::write(extra_source.join("notes.txt"), b"extra").unwrap();
    let extra_output = work.path().join("extra.rcom-plugin");
    let extra = Command::new(bin)
        .arg("pack")
        .arg(&extra_source)
        .arg(&key_path)
        .arg(&extra_output)
        .output()
        .unwrap();
    assert!(!extra.status.success());
    let extra_err = String::from_utf8_lossy(&extra.stderr);
    assert!(
        extra_err.contains("只能包含") || extra_err.contains("其他文件"),
        "{extra_err}"
    );
    assert!(!extra_output.exists());

    // Subdirectory is rejected.
    let sub_source = work.path().join("sub-package");
    fs::create_dir(&sub_source).unwrap();
    fs::write(
        sub_source.join("plugin.json"),
        manifest_v1("test.cli", "1.0.0"),
    )
    .unwrap();
    fs::copy(&exe, sub_source.join(EXE)).unwrap();
    fs::create_dir(sub_source.join("nested")).unwrap();
    let sub = Command::new(bin)
        .arg("pack")
        .arg(&sub_source)
        .arg(&key_path)
        .arg(work.path().join("sub.rcom-plugin"))
        .output()
        .unwrap();
    assert!(!sub.status.success());
    let sub_err = String::from_utf8_lossy(&sub.stderr);
    assert!(sub_err.contains("子目录"), "{sub_err}");

    // Missing entry is rejected.
    let missing_source = work.path().join("missing-package");
    fs::create_dir(&missing_source).unwrap();
    fs::write(
        missing_source.join("plugin.json"),
        manifest_v1("test.cli", "1.0.0"),
    )
    .unwrap();
    let missing = Command::new(bin)
        .arg("pack")
        .arg(&missing_source)
        .arg(&key_path)
        .arg(work.path().join("missing.rcom-plugin"))
        .output()
        .unwrap();
    assert!(!missing.status.success());

    #[cfg(windows)]
    {
        let link_source = work.path().join("link-package");
        fs::create_dir(&link_source).unwrap();
        fs::write(
            link_source.join("plugin.json"),
            manifest_v1("test.cli", "1.0.0"),
        )
        .unwrap();
        fs::copy(&exe, link_source.join(EXE)).unwrap();
        let link_path = link_source.join("extra-link.exe");
        if std::os::windows::fs::symlink_file(&exe, &link_path).is_ok() {
            let linked = Command::new(bin)
                .arg("pack")
                .arg(&link_source)
                .arg(&key_path)
                .arg(work.path().join("link.rcom-plugin"))
                .output()
                .unwrap();
            let _ = fs::remove_file(&link_path);
            assert!(!linked.status.success());
            let linked_err = String::from_utf8_lossy(&linked.stderr);
            assert!(linked_err.contains("符号链接"), "{linked_err}");
        }
    }
}

#[test]
fn built_in_publisher_key_accepts_valid_release_packages() {
    let Some(directory) = std::env::var_os("RUSTCOM_TEST_OFFICIAL_PACKAGES") else {
        return;
    };
    let mut checked = 0;
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rcom-plugin") {
            continue;
        }
        let work = tempfile::tempdir().unwrap();
        let mut host = Host::at(work.path()).unwrap();
        let preview = host
            .inspect_package(&path)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert_eq!(preview.platform, "windows-x86_64");
        assert_eq!(preview.publisher_fingerprint.len(), 64);
        let installed = host.install_package(&path, true).unwrap();
        assert_eq!(installed, preview);
        let plugin = host
            .list()
            .into_iter()
            .find(|plugin| plugin.id == preview.id)
            .unwrap();
        assert!(!plugin.enabled);
        assert_eq!(plugin.version, preview.version);
        host.set_enabled(&preview.id, true).unwrap();
        checked += 1;
    }
    assert_eq!(
        checked, 3,
        "expected CRC, Python and XMODEM release packages"
    );
}
