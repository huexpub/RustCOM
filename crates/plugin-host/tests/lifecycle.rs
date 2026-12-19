use rustcom_core::{Config, Session, Status};
use rustcom_plugin_host::Host;
use serde_json::{Value, json};
use std::{
    fs,
    process::Command,
    time::{Duration, Instant},
};
const ID: &str = "test.fault";
fn manifest() -> Value {
    json!({"schema":1,"id":ID,"name":"Test","version":"1.0.0","api_min":1,"api_max":1,"entry":"test.exe","capabilities":["command"],"commands":[{"id":"check","title":"Check"}]})
}
fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn invalid_packages_never_register() {
    let tmp = tempfile::tempdir().unwrap();
    let mut host = Host::at(&tmp).unwrap();
    let dir = tmp.path().join("package");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("test.exe"), []).unwrap();
    fs::write(tmp.path().join("outside.exe"), []).unwrap();
    for (key, value) in [
        ("entry", json!("../outside.exe")),
        ("entry", json!("..\\outside.exe")),
        ("entry", json!("missing.exe")),
        ("api_min", json!(2)),
        ("api_max", json!(0)),
        ("schema", json!(2)),
        ("version", json!("bad")),
        ("capabilities", json!(["command", "serial.read"])),
        ("id", json!("..")),
        (
            "commands",
            json!([{"id":"a","title":"A"},{"id":"a","title":"B"}]),
        ),
    ] {
        let mut m = manifest();
        m[key] = value;
        fs::write(dir.join("plugin.json"), m.to_string()).unwrap();
        assert!(host.import(&dir).is_err(), "{key}");
    }
    assert!(host.list().is_empty());
}
#[test]
fn faulty_plugins_are_reaped_while_uart_keeps_working() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let exe = dir.join("test.exe");
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/fault.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    fs::write(dir.join("plugin.json"), manifest().to_string()).unwrap();
    let mut host = Host::at(&tmp).unwrap();
    host.import(dir).unwrap();
    host.set_enabled(ID, true).unwrap();
    let marker = dir.join("started");
    assert!(!marker.exists());
    let mut uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    let mut count = 0;
    for (mode, expected) in [
        ("invalid", "响应无效"),
        ("oversize", "过长"),
        ("unknown", "握手"),
        ("wrong", "不匹配"),
        ("crash", "提前退出"),
        ("stall", "超时"),
        ("cancel", "取消"),
        ("disable", "取消"),
        ("remove", "取消"),
    ] {
        if mode == "remove" {
            host.set_enabled(ID, true).unwrap();
        }
        let waiting = matches!(mode, "cancel" | "disable" | "remove");
        fs::write(dir.join("mode"), if waiting { "stall" } else { mode }).unwrap();
        host.invoke(ID, "check", "01").unwrap();
        assert!(host.invoke(ID, "check", "02").is_err());
        until(|| marker.exists());
        if waiting || mode == "stall" {
            uart.write(vec![42]).unwrap();
            count += 1;
            until(|| uart.read(0).rx == count);
        }
        match mode {
            "cancel" => host.cancel(),
            "disable" => host.set_enabled(ID, false).unwrap(),
            "remove" => host.remove(ID).unwrap(),
            _ => {}
        }
        let mut r = None;
        until(|| {
            r = host.poll();
            r.is_some()
        });
        let e = r.unwrap().1.unwrap_err();
        assert!(e.contains(expected), "{mode}: {e}");
        assert!(host.running().is_none());
        fs::remove_file(&marker).unwrap();
        uart.write(vec![1]).unwrap();
        count += 1;
        until(|| uart.read(0).rx == count);
    }
    assert_eq!(
        fs::metadata(dir.join("last-plugin.stderr.log"))
            .unwrap()
            .len(),
        65536
    );
    assert!(host.list().is_empty());
    fs::remove_file(exe).unwrap();
    uart.close();
}

#[test]
fn observer_cannot_write_and_failed_transactions_release_the_queue() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/fault.rs", "-o"])
            .arg(dir.join("test.exe"))
            .status()
            .unwrap()
            .success()
    );
    let mut m = manifest();
    m["api_min"] = json!(2);
    m["api_max"] = json!(2);
    m["commands"][0]["serial"] = json!(true);
    m["capabilities"] = json!(["command", "serial.observe", "serial.exchange"]);
    fs::write(dir.join("plugin.json"), m.to_string()).unwrap();
    let mut host = Host::at(dir).unwrap();
    host.import(dir).unwrap();
    host.set_enabled(ID, true).unwrap();
    let uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    host.bind(Some(uart.access()));
    fs::write(dir.join("mode"), "serial-observer").unwrap();
    host.observe(ID).unwrap();
    uart.write(vec![42]).unwrap();
    until(|| {
        host.drain()
            .iter()
            .any(|u| u.panel.logs.iter().any(|l| l.contains("只读观察")))
    });
    assert_eq!(uart.read(0).tx, 1);
    for (mode, error) in [
        ("serial-crash", "提前退出"),
        ("serial-timeout", "超时"),
        ("serial-cancel", "取消"),
    ] {
        fs::write(dir.join("mode"), mode).unwrap();
        let cursor = uart.read(0).next;
        host.invoke(ID, "check", "").unwrap();
        uart.write(vec![77]).unwrap();
        until(|| uart.read(cursor).events.len() >= 2);
        if mode == "serial-cancel" {
            host.set_enabled(ID, false).unwrap();
        }
        until(|| {
            let Some((_, result)) = host.poll() else {
                return false;
            };
            let msg = result.unwrap_err();
            assert!(msg.contains(error), "{msg}");
            true
        });
        until(|| uart.read(cursor).events.len() >= 4);
        let events = uart.read(cursor).events;
        assert_eq!(
            events.iter().map(|e| e.bytes[0]).collect::<Vec<_>>(),
            [65, 65, 77, 77]
        );
        assert_eq!(uart.owner(), None);
    }
}

#[test]
fn optional_python_transport() {
    let Some(path) = std::env::var_os("RUSTCOM_TEST_PYTHON_DIR") else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let mut host = Host::at(&tmp).unwrap();
    host.import(std::path::Path::new(&path)).unwrap();
    let id = "rustcom.python-echo";
    host.set_enabled(id, true).unwrap();
    let uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    host.bind(Some(uart.access()));
    host.invoke(id, "echo", "").unwrap();
    until(|| {
        let Some((_, r)) = host.poll() else {
            return false;
        };
        assert_eq!(r.unwrap(), "[模拟] Python · one / two");
        true
    });
    assert_eq!(uart.read(0).tx, 8);
    assert_eq!(uart.read(0).rx, 8);
}

#[test]
fn two_processes_receive_the_same_binary_events_as_the_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let exe = dir.join("peer.exe");
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/fault.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let mut host = Host::at(dir).unwrap();
    let uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    host.bind(Some(uart.access()));
    let ids = ["capture.one", "capture.two"];
    for id in ids {
        let package = dir.join(id);
        fs::create_dir(&package).unwrap();
        fs::copy(&exe, package.join("test.exe")).unwrap();
        fs::write(package.join("mode"), id).unwrap();
        let mut m = manifest();
        m["id"] = json!(id);
        m["api_min"] = json!(2);
        m["api_max"] = json!(2);
        m["commands"] = json!([]);
        m["capabilities"] = json!(["serial.observe"]);
        fs::write(package.join("plugin.json"), m.to_string()).unwrap();
        host.import(&package).unwrap();
        host.set_enabled(id, true).unwrap();
        host.observe(id).unwrap();
    }
    for i in 0..16 {
        uart.write((0..4096).map(|n| (n + i) as u8).collect())
            .unwrap();
    }
    until(|| uart.read(0).rx == 65536);
    let terminal = uart.read(0).events;
    let mut offsets = [0, 0];
    until(|| {
        for u in host.drain() {
            let offset = &mut offsets[ids.iter().position(|&id| id == u.plugin).unwrap()];
            assert!(u.panel.logs.is_empty(), "{:?}", u.panel.logs);
            let raw =
                fs::read(dir.join(u.plugin).join(format!("batch-{}", u.panel.title))).unwrap();
            assert!(raw.len() <= 65536);
            let rustcom_plugin_api::Request::Events {
                events, skipped, ..
            } = serde_json::from_slice(&raw).unwrap()
            else {
                panic!()
            };
            assert_eq!(skipped, 0);
            for event in events {
                let expected = &terminal[*offset];
                assert_eq!(event.seq, expected.seq);
                assert_eq!(event.rx, expected.dir == rustcom_core::Direction::Rx);
                assert_eq!(hex::decode(event.hex).unwrap().as_slice(), &*expected.bytes);
                *offset += 1;
            }
        }
        offsets == [terminal.len(); 2]
    });
}

#[test]
fn control_lines_require_v3_capability_and_are_restored() {
    for (allowed, expected) in [(true, None), (false, Some("控制线"))] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(
            Command::new("rustc")
                .args(["--edition=2024", "tests/fixtures/fault.rs", "-o"])
                .arg(dir.join("test.exe"))
                .status()
                .unwrap()
                .success()
        );
        let mut m = manifest();
        m["api_min"] = json!(3);
        m["api_max"] = json!(3);
        m["commands"][0]["serial"] = json!(true);
        m["capabilities"] = json!(["command", "serial.exchange"]);
        if allowed {
            m["capabilities"]
                .as_array_mut()
                .unwrap()
                .push(json!("serial.control"));
        }
        fs::write(dir.join("plugin.json"), m.to_string()).unwrap();
        fs::write(dir.join("mode"), "lines").unwrap();
        let mut host = Host::at(dir).unwrap();
        host.import(dir).unwrap();
        host.set_enabled(ID, true).unwrap();
        let mut uart = Session::open(Config::default()).unwrap();
        until(|| uart.read(0).status == Status::Connected);
        host.bind(Some(uart.access()));
        host.invoke(ID, "check", "").unwrap();
        if allowed {
            until(|| uart.control().dtr && !uart.control().rts);
        }
        until(|| {
            if let Some((_, result)) = host.poll() {
                match expected {
                    Some(word) => {
                        let error = result.unwrap_err();
                        assert!(error.contains(word), "{error}");
                    }
                    None => assert_eq!(result.unwrap(), "ok"),
                }
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
            false
        });
        assert_eq!(uart.control(), rustcom_core::ControlLines::default());
        uart.close();
    }
}
