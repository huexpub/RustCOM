use rustcom_core::{Config, Session, Status};
use rustcom_plugin_host::{Host, SerialEffect, SerialSurface};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const ID: &str = "test.stream";
const EXE: &str = "test.exe";

fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn manifest(api: u32, capability: bool) -> Value {
    let mut capabilities = vec!["command", "serial.exchange"];
    if capability {
        capabilities.push("serial.stream");
    }
    if api == 6 {
        capabilities.push("serial.control");
        if capability {
            capabilities.push("serial.configure");
        } else {
            capabilities.push("serial.stream");
        }
    }
    json!({
        "schema": 1, "id": ID, "name": "Stream test", "version": "1.0.0",
        "api_min": api, "api_max": api, "entry": EXE,
        "capabilities": capabilities,
        "commands": [{"id": "check", "title": "Check", "serial": true}, {"id":"offline","title":"Offline"}]
    })
}

fn setup(tmp: &Path, api: u32, capability: bool) -> (Host, Session) {
    let exe = tmp.join(EXE);
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/stream.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        tmp.join("plugin.json"),
        manifest(api, capability).to_string(),
    )
    .unwrap();
    let mut host = Host::at(tmp).unwrap();
    host.import(tmp).unwrap();
    host.set_enabled(ID, true).unwrap();
    let uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    host.bind(Some(uart.access()));
    (host, uart)
}

#[test]
fn stream_read_timeout_chunks_and_bounds_work_on_one_lease() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut host, mut uart) = setup(tmp.path(), 5, true);
    host.invoke(ID, "check", "echo").unwrap();
    let mut output = None;
    until(|| {
        if let Some((id, result)) = host.poll() {
            assert_eq!(id, ID);
            output = Some(result.unwrap());
            return true;
        }
        false
    });
    let result = output.unwrap();
    // Read timeout is empty, not an error; the chunks split a coalesced echo and retain the tail.
    assert_eq!(result, "ok::68656c6c6f0a:false:true");
    assert_eq!((uart.read(0).tx, uart.read(0).rx), (6, 6));
    assert_eq!(uart.owner(), None);

    host.invoke(ID, "check", "bad-size").unwrap();
    until(|| {
        let Some((_, result)) = host.poll() else {
            return false;
        };
        assert!(result.unwrap_err().contains("流式读取长度"));
        true
    });
    assert_eq!(uart.owner(), None);
    assert_eq!(uart.read(0).tx, 6);
    uart.close();
}

#[test]
fn stream_capability_is_required_even_under_v5() {
    for api in [5, 4] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut host, mut uart) = setup(tmp.path(), api, false);
        // The fixture still sends a Read; both missing capability and v4 must reject it.
        host.invoke(ID, "check", "echo").unwrap();
        until(|| {
            let Some((_, result)) = host.poll() else {
                return false;
            };
            let error = result.unwrap_err();
            assert!(error.contains("未获串口流式读取权限"), "{error}");
            true
        });
        assert_eq!(uart.owner(), None);
        assert_eq!(uart.read(0).tx, 0);
        uart.close();
    }
}

#[test]
fn cancelling_stream_loop_releases_lease_and_drains_manual_tx() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut host, mut uart) = setup(tmp.path(), 5, true);
    host.invoke(ID, "check", "wait").unwrap();
    until(|| tmp.path().join("started").exists() && host.running().is_some());
    uart.write(vec![77]).unwrap();
    assert_eq!(uart.pending(), 1);
    host.cancel();
    until(|| {
        let Some((id, result)) = host.poll() else {
            return false;
        };
        assert_eq!(id, ID);
        assert!(result.unwrap_err().contains("取消"));
        true
    });
    assert_eq!(uart.owner(), None);
    until(|| uart.read(0).tx == 1 && uart.read(0).rx == 1);
    assert_eq!(uart.pending(), 0);
    // Manual bytes were sent only after the lease was released, and a new transaction works.
    host.invoke(ID, "check", "echo").unwrap();
    until(|| {
        let Some((_, result)) = host.poll() else {
            return false;
        };
        assert_eq!(result.unwrap(), "ok::68656c6c6f0a:false:true");
        true
    });
    assert_eq!(uart.read(0).tx, 7);
    uart.close();
}

fn call(host: &mut Host, command: &str, mode: &str) -> Result<String, String> {
    host.invoke(ID, command, mode).unwrap();
    let mut output = None;
    until(|| {
        output = host.poll();
        output.is_some()
    });
    output.unwrap().1
}

#[test]
fn v6_queries_do_not_exhaust_change_limit_and_offline_needs_no_port() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut host, mut uart) = setup(tmp.path(), 6, true);
    assert_eq!(call(&mut host, "check", "configure").unwrap(), "ok");
    assert!(
        call(&mut host, "check", "limit")
            .unwrap_err()
            .contains("change limit")
    );
    assert_eq!(uart.owner(), None);
    host.bind(None);
    uart.close();
    assert!(
        call(&mut host, "offline", "limit")
            .unwrap_err()
            .contains("transaction")
    );
    fs::write(tmp.path().join("slow-start"), []).unwrap();
    assert_eq!(call(&mut host, "offline", "offline").unwrap(), "offline");
}

#[test]
fn configure_requires_explicit_permission_even_for_queries() {
    for (api, capability) in [(5, true), (6, false)] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut host, mut uart) = setup(tmp.path(), api, capability);
        assert!(
            call(&mut host, "check", "query")
                .unwrap_err()
                .contains("permission denied")
        );
        assert_eq!(uart.owner(), None);
        uart.close();
    }
}

#[cfg(windows)]
#[test]
fn cancelling_launcher_releases_worker_file_handles() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut host, mut uart) = setup(tmp.path(), 6, true);
    host.invoke(ID, "check", "worker").unwrap();
    until(|| tmp.path().join("worker.ready").exists());
    host.cancel();
    until(|| host.poll().is_some());
    until(|| fs::remove_file(tmp.path().join("worker.lock")).is_ok());
    assert_eq!(uart.owner(), None);
    uart.close();
}

#[test]
fn serial_extensions_are_generic_across_v4_to_v6() {
    for api in 3..=6 {
        let mut m = manifest(api, api >= 5);
        m["id"] = json!("test.device");
        if api < 6 {
            m["capabilities"]
                .as_array_mut()
                .unwrap()
                .push(json!("serial.control"));
        }
        m["commands"][0]["id"] = json!("status");
        m["commands"][0]["title"] = json!("读取状态");
        m["commands"][0]["confirm"] = json!("将读取设备状态");
        m["serial_extensions"] = json!({
            "version": 1,
            "panels": [{
                "id": "device",
                "title": "设备",
                "view": "key_value",
                "fields": ["status"],
                "initial": [["status", "—"]],
                "actions": ["refresh"]
            }],
            "actions": [{"id": "refresh", "command": "status", "effect": "query", }],
            "toolbar": []
        });
        let ext: rustcom_plugin_api::SerialExtensions =
            serde_json::from_value(m["serial_extensions"].clone()).unwrap();
        assert!(ext.valid(), "ext invalid api={api}");
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(EXE), []).unwrap();
        fs::write(tmp.path().join("plugin.json"), m.to_string()).unwrap();
        let mut host = Host::at(tmp.path()).unwrap();
        host.import(tmp.path()).unwrap();
        host.set_enabled("test.device", true).unwrap();
        let listed = &host.list()[0];
        assert_eq!(
            listed.serial_extensions.is_some(),
            api >= 4,
            "api={api} manifest={m}"
        );
    }
}

#[test]
fn floating_surface_is_checked_and_invokes_only_declared_actions() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp.path().join(EXE);
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/stream.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let mut manifest = manifest(6, true);
    manifest["serial_extensions"] = json!({
        "version": 2,
        "actions": [{"id": "echo", "command": "check", "effect": "control"}],
        "floating": ["echo"]
    });
    fs::write(tmp.path().join("plugin.json"), manifest.to_string()).unwrap();
    let mut host = Host::at(tmp.path()).unwrap();
    host.import(tmp.path()).unwrap();
    host.set_enabled(ID, true).unwrap();
    let mut uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    host.bind(Some(uart.access()));
    let generation = uart.access().generation();
    host.set_serial_grant(ID, SerialEffect::Control, true)
        .unwrap();
    assert!(
        host.invoke_serial_at(ID, SerialSurface::Toolbar, "echo", generation)
            .is_err()
    );
    assert!(
        host.invoke_serial_at(ID, SerialSurface::Panel("device"), "echo", generation)
            .is_err()
    );
    host.invoke_serial_at(ID, SerialSurface::Floating, "echo", generation)
        .unwrap();
    let mut output = None;
    until(|| {
        if let Some((id, result)) = host.poll() {
            assert_eq!(id, ID);
            output = Some(result.unwrap());
            return true;
        }
        false
    });
    assert!(output.unwrap().starts_with("ok:"), "fixture output missing");
    assert_eq!(uart.owner(), None);
    host.set_serial_grant(ID, SerialEffect::Control, false)
        .unwrap();
    assert!(
        host.invoke_serial_at(ID, SerialSurface::Floating, "echo", generation)
            .unwrap_err()
            .contains("授权")
    );
    uart.close();
}
