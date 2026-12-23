use rustcom_core::{Config, Session, Status};
use rustcom_plugin_host::{ExtensionOutcome, Host};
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
    if api >= 6 {
        if !capability {
            capabilities.push("serial.stream");
        }
        capabilities.push("serial.control");
        if capability {
            capabilities.push("serial.configure");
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

fn extension_manifest(api: u32) -> Value {
    let mut m = manifest(api, true);
    m["commands"] = json!([
        {"id": "check", "title": "Check", "serial": true},
        {"id": "offline", "title": "Offline"},
        {"id": "page_describe", "title": "Page describe", "serial": false},
        {"id": "page_preview", "title": "Page preview", "serial": false},
        {"id": "page_execute", "title": "Page execute", "serial": true},
        {"id": "decode", "title": "Decode", "serial": false}
    ]);
    m["serial_extensions"] = json!({
        "version": 4,
        "describe": "page_describe",
        "preview": "page_preview",
        "execute": "page_execute",
        "decode": {"command": "decode"},
        "detection": {
            "title": "Stream device",
            "rx_patterns": [],
            "rx_hex_patterns": ["01 02"],
            "usb": []
        }
    });
    m
}

fn compile_fixture(tmp: &Path) {
    let exe = tmp.join(EXE);
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/stream.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
}

fn wait_extension(host: &mut Host) -> ExtensionOutcome {
    let mut outcome = None;
    until(|| {
        assert!(
            host.poll().is_none(),
            "extension outcome must not surface as a command result"
        );
        outcome = host.drain_extensions().pop();
        outcome.is_some()
    });
    outcome.unwrap()
}

#[test]
fn serial_extensions_v4_only_apply_to_api_8() {
    for api in [7, 8] {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(EXE), []).unwrap();
        let m = extension_manifest(api);
        fs::write(tmp.path().join("plugin.json"), m.to_string()).unwrap();
        let mut host = Host::at(tmp.path()).unwrap();
        host.import(tmp.path()).unwrap();
        host.set_enabled(ID, true).unwrap();
        assert_eq!(
            host.list()[0].serial_extensions.is_some(),
            api >= 8,
            "api={api} manifest={m}"
        );
        if api < 8 {
            assert!(host
                .invoke_extension_describe(ID, 1)
                .unwrap_err()
                .contains("扩展页面"));
        }
    }
}

#[test]
fn extension_describe_preview_execute_follow_activation_and_offline_contracts() {
    let tmp = tempfile::tempdir().unwrap();
    compile_fixture(tmp.path());
    fs::write(
        tmp.path().join("plugin.json"),
        extension_manifest(8).to_string(),
    )
    .unwrap();
    let mut host = Host::at(tmp.path()).unwrap();
    host.import(tmp.path()).unwrap();
    host.set_enabled(ID, true).unwrap();
    let mut uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    host.bind(Some(uart.access()));
    let generation = uart.access().generation();

    // Describe is offline and available before activation; it never touches serial.
    host.invoke_extension_describe(ID, 11).unwrap();
    let ExtensionOutcome::Page {
        plugin,
        token,
        result,
    } = wait_extension(&mut host)
    else {
        panic!("expected page outcome");
    };
    assert_eq!(plugin, ID);
    assert_eq!(token, 11);
    let page = result.unwrap();
    assert_eq!(page.title, "Stream page");
    assert_eq!(page.quick_actions.len(), 1);
    assert_eq!(page.requests.len(), 1);
    assert_eq!(uart.owner(), None);

    let input = json!({
        "version": 1,
        "kind": "request",
        "id": "req",
        "values": {"mode": "a"}
    })
    .to_string();
    assert!(host
        .invoke_extension_preview(ID, 12, &input)
        .unwrap_err()
        .contains("未激活"));
    assert!(host
        .invoke_extension_execute(ID, 13, generation, &input)
        .unwrap_err()
        .contains("未激活"));
    host.set_serial_grant(ID, true).unwrap();
    assert!(host.serial_granted(ID));

    // Preview stays offline even while connected and returns frame plus confirmation text.
    host.invoke_extension_preview(ID, 14, &input).unwrap();
    let ExtensionOutcome::Preview {
        plugin,
        token,
        result,
    } = wait_extension(&mut host)
    else {
        panic!("expected preview outcome");
    };
    assert_eq!((plugin.as_str(), token), (ID, 14));
    let preview = result.unwrap();
    assert!(preview.valid);
    assert_eq!(preview.hex, "01 02 03 04");
    assert_eq!(preview.confirm.as_deref(), Some("确认写操作？"));
    assert_eq!(uart.owner(), None);

    let bad = json!({
        "version": 1,
        "kind": "request",
        "id": "req",
        "values": {"mode": "bad"}
    })
    .to_string();
    host.invoke_extension_preview(ID, 15, &bad).unwrap();
    let ExtensionOutcome::Preview { token, result, .. } = wait_extension(&mut host) else {
        panic!("expected preview outcome");
    };
    assert_eq!(token, 15);
    let preview = result.unwrap();
    assert!(!preview.valid);
    assert_eq!(preview.error, "bad parameter");

    // Execute requires the current serial generation and drains through the shared FIFO.
    assert!(host
        .invoke_extension_execute(ID, 16, generation.wrapping_add(1), &input)
        .unwrap_err()
        .contains("会话已变更"));
    host.invoke_extension_execute(ID, 17, generation, &input)
        .unwrap();
    let ExtensionOutcome::Execute {
        plugin,
        token,
        generation: done_generation,
        result,
    } = wait_extension(&mut host)
    else {
        panic!("expected execute outcome");
    };
    assert_eq!((plugin.as_str(), token, done_generation), (ID, 17, generation));
    let executed = result.unwrap();
    assert_eq!(executed.title, "Done");
    assert!(executed
        .fields
        .iter()
        .any(|field| field.name == "status" && field.value == "ok"));
    assert_eq!(uart.owner(), None);

    // Deactivation blocks preview/execute but leaves page description available.
    host.set_serial_grant(ID, false).unwrap();
    assert!(!host.serial_granted(ID));
    assert!(host
        .invoke_extension_preview(ID, 18, &input)
        .unwrap_err()
        .contains("未激活"));
    assert!(host
        .invoke_extension_execute(ID, 19, generation, &input)
        .unwrap_err()
        .contains("未激活"));
    host.invoke_extension_describe(ID, 20).unwrap();
    let ExtensionOutcome::Page { token, result, .. } = wait_extension(&mut host) else {
        panic!("expected page outcome");
    };
    assert_eq!(token, 20);
    assert_eq!(result.unwrap().title, "Stream page");
    uart.close();
}

fn observer_manifest() -> Value {
    let mut m = manifest(8, false);
    m["capabilities"] = json!(["command", "serial.observe"]);
    m["commands"] = json!([
        {"id":"page_describe", "title":"Describe"},
        {"id":"offline_execute", "title":"Edit"}
    ]);
    m["serial_extensions"] = json!({
        "version":4, "observe":true, "describe":"page_describe", "execute":"offline_execute"
    });
    m
}

#[test]
fn observer_extension_executes_offline_only_while_active() {
    let tmp = tempfile::tempdir().unwrap();
    compile_fixture(tmp.path());
    fs::write(tmp.path().join("plugin.json"), observer_manifest().to_string()).unwrap();
    let mut host = Host::at(tmp.path()).unwrap();
    host.import(tmp.path()).unwrap();
    host.set_enabled(ID, true).unwrap();
    assert!(host.list()[0].serial_extensions.as_ref().unwrap().observe);
    host.invoke_extension_describe(ID, 1).unwrap();
    assert!(matches!(wait_extension(&mut host), ExtensionOutcome::Page { result: Ok(_), .. }));
    let input = r#"{"version":1,"kind":"quick","id":"echo"}"#;
    assert!(host.invoke_extension_execute(ID, 2, 0, input).is_err());
    host.set_serial_grant(ID, true).unwrap();
    host.invoke_extension_execute(ID, 3, 0, input).unwrap();
    assert!(matches!(wait_extension(&mut host), ExtensionOutcome::Execute { token: 3, result: Ok(_), .. }));
    let mut uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    host.bind(Some(uart.access()));
    assert!(!host.observing(ID));
    let generation = uart.access().generation();
    assert!(host.observe_extension(ID, generation.wrapping_add(1)).is_err());
    assert!(!host.observing(ID));
    host.observe_extension(ID, generation).unwrap();
    host.observe_extension(ID, generation).unwrap();
    assert!(host.observe(ID).is_err());
    uart.write(b"sample\n".to_vec()).unwrap();
    until(|| {
        host.drain().into_iter().any(|update| {
            update.observer && update.plugin == ID && update.generation == generation
                && update.panel.title == "Observer" && update.panel.logs == ["seen"]
                && update.panel.rows[0] == ["mode", "passive"]
        })
    });
    assert_eq!(uart.owner(), None);
    host.invoke_extension_execute(ID, 4, 0, input).unwrap();
    host.bind(None);
    assert!(!host.observing(ID));
    assert!(matches!(wait_extension(&mut host), ExtensionOutcome::Execute { token: 4, result: Ok(_), .. }));
    host.bind(Some(uart.access()));
    host.observe_extension(ID, generation).unwrap();
    host.set_serial_grant(ID, false).unwrap();
    assert!(!host.observing(ID));
    assert!(host.observe_extension(ID, generation).is_err());
    assert!(host.invoke_extension_execute(ID, 5, 0, input).is_err());
    uart.close();
}

#[test]
fn observer_extension_requires_permission_and_offline_commands() {
    for serial in [None, Some(0), Some(1)] {
        let tmp = tempfile::tempdir().unwrap();
        let mut m = observer_manifest();
        if let Some(index) = serial {
            m["commands"][index]["serial"] = json!(true);
            m["capabilities"] = json!(["command", "serial.observe", "serial.exchange", "serial.control"]);
        } else {
            m["capabilities"] = json!(["command"]);
        }
        fs::write(tmp.path().join(EXE), b"unused").unwrap();
        fs::write(tmp.path().join("plugin.json"), m.to_string()).unwrap();
        let mut host = Host::at(tmp.path()).unwrap();
        host.import(tmp.path()).unwrap();
        host.set_enabled(ID, true).unwrap();
        assert!(host.list()[0].serial_extensions.is_none());
        assert!(host.set_serial_grant(ID, true).is_err());
    }
}

#[test]
fn decode_invocations_are_offline_and_separate_from_command_results() {
    let tmp = tempfile::tempdir().unwrap();
    compile_fixture(tmp.path());
    let mut m = manifest(8, true);
    m["commands"] = json!([
        {"id": "check", "title": "Check", "serial": true},
        {"id": "offline", "title": "Offline"},
        {"id": "decode", "title": "Decode", "serial": false}
    ]);
    m["serial_extensions"] = json!({"version": 4, "decode": {"command": "decode"}});
    fs::write(tmp.path().join("plugin.json"), m.to_string()).unwrap();
    let mut host = Host::at(tmp.path()).unwrap();
    host.import(tmp.path()).unwrap();
    host.set_enabled(ID, true).unwrap();
    assert_eq!(
        host.list()[0]
            .serial_extensions
            .as_ref()
            .unwrap()
            .decode
            .as_ref()
            .unwrap()
            .command,
        "decode"
    );

    host.invoke_decode(ID, 7, "decode").unwrap();
    assert!(host.invoke_decode(ID, 8, "decode").is_err());
    let mut outcome = None;
    until(|| {
        assert!(
            host.poll().is_none(),
            "decode must not surface as a command result"
        );
        outcome = host.drain_decodes().pop();
        outcome.is_some()
    });
    let outcome = outcome.unwrap();
    assert_eq!(outcome.plugin, ID);
    assert_eq!(outcome.token, 7);
    let decoded = outcome.result.unwrap();
    assert!(decoded.valid());
    assert!(decoded.applicable);
    assert_eq!(decoded.title, "Test");
    assert!(host.drain_decodes().is_empty());

    host.invoke_decode(ID, 9, "decode-bad").unwrap();
    let mut outcome = None;
    until(|| {
        assert!(host.poll().is_none());
        outcome = host.drain_decodes().pop();
        outcome.is_some()
    });
    assert_eq!(outcome.unwrap().result.unwrap_err(), "无效的串口解码结果");
}

#[test]
fn decode_declaration_requires_offline_zero_field_command() {
    for (commands, decode_command, expected) in [
        (
            json!([{"id": "check", "title": "Check", "serial": true}]),
            "check",
            false,
        ),
        (
            json!([
                {"id": "check", "title": "Check", "serial": true},
                {
                    "id": "decode",
                    "title": "Decode",
                    "serial": false,
                    "fields": [{"id": "x", "label": "X"}]
                }
            ]),
            "decode",
            false,
        ),
        (
            json!([
                {"id": "check", "title": "Check", "serial": true},
                {"id": "decode", "title": "Decode", "serial": false}
            ]),
            "decode",
            true,
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(EXE), []).unwrap();
        let mut m = manifest(8, true);
        m["commands"] = commands;
        m["serial_extensions"] = json!({"version": 4, "decode": {"command": decode_command}});
        fs::write(tmp.path().join("plugin.json"), m.to_string()).unwrap();
        let mut host = Host::at(tmp.path()).unwrap();
        host.import(tmp.path()).unwrap();
        host.set_enabled(ID, true).unwrap();
        assert_eq!(
            host.list()[0].serial_extensions.is_some(),
            expected,
            "{m}"
        );
        if !expected {
            assert!(host
                .invoke_decode(ID, 1, "{}")
                .unwrap_err()
                .contains("解码"));
        }
    }
}
