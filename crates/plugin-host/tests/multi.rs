use rustcom_core::{Config, Session, Status};
use rustcom_plugin_host::Host;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn setup_plugin(root: &Path, id: &str, observe: bool) {
    let dir = root.join(id);
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("test.exe");
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/multi.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let mut caps = vec!["command", "serial.exchange"];
    if observe {
        caps.push("serial.observe");
    }
    let commands = json!([{"id":"check","title":"Check","serial":true}]);
    let manifest: Value = json!({
        "schema": 1, "id": id, "name": id, "version": "1.0.0",
        "api_min": 2, "api_max": 2, "entry": "test.exe",
        "capabilities": caps, "commands": commands
    });
    fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
}

fn connect_demo() -> Session {
    let uart = Session::open(Config::default()).unwrap();
    until(|| uart.read(0).status == Status::Connected);
    uart
}

fn host_with_plugins(root: &Path, observe: bool) -> Host {
    setup_plugin(root, "test.a", observe);
    setup_plugin(root, "test.b", observe);
    let mut host = Host::at(root).unwrap();
    host.import(&root.join("test.a")).unwrap();
    host.import(&root.join("test.b")).unwrap();
    host.set_enabled("test.a", true).unwrap();
    host.set_enabled("test.b", true).unwrap();
    host
}

fn wait_one(host: &mut Host) -> (String, Result<String, String>) {
    let mut result = None;
    until(|| {
        result = host.poll();
        result.is_some()
    });
    result.unwrap()
}

fn collect(host: &mut Host, expected: usize) -> Vec<(String, Result<String, String>)> {
    let mut results = Vec::new();
    until(|| {
        while let Some(result) = host.poll() {
            results.push(result);
        }
        results.len() == expected
    });
    results
}

#[test]
fn separate_ports_share_nothing_and_run_commands_concurrently() {
    let root = tempfile::tempdir().unwrap();
    let mut host = host_with_plugins(root.path(), false);
    let uart_a = connect_demo();
    let uart_b = connect_demo();
    assert_ne!(uart_a.access().generation(), uart_b.access().generation());
    assert!(host.bind_plugin("test.a", Some(uart_a.access())));
    assert!(host.bind_plugin("test.b", Some(uart_b.access())));
    host.invoke("test.a", "check", "410a").unwrap();
    host.invoke("test.b", "check", "420a").unwrap();
    assert!(host.running_for("test.a") && host.running_for("test.b"));
    let mut results = collect(&mut host, 2);
    results.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(results[0].0, "test.a");
    assert_eq!(results[0].1.as_deref().unwrap(), "410a");
    assert_eq!(results[1].0, "test.b");
    assert_eq!(results[1].1.as_deref().unwrap(), "420a");
    assert_eq!((uart_a.read(0).rx, uart_a.read(0).tx), (2, 2));
    assert_eq!((uart_b.read(0).rx, uart_b.read(0).tx), (2, 2));

    // Two independent long jobs can run at once; cancelling one keeps the other.
    host.invoke("test.a", "check", "wait").unwrap();
    host.invoke("test.b", "check", "wait").unwrap();
    until(|| host.running_count() == 2);
    host.cancel_plugin("test.a");
    let first = wait_one(&mut host);
    assert_eq!(first.0, "test.a");
    assert!(first.1.unwrap_err().contains("取消"));
    assert!(host.running_for("test.b"));
    assert!(host.poll().is_none());
    host.cancel_plugin("test.b");
    let second = wait_one(&mut host);
    assert_eq!(second.0, "test.b");
    assert!(second.1.unwrap_err().contains("取消"));
    assert_eq!(host.running_count(), 0);
}

#[test]
fn same_port_sharing_is_arbitrated_and_rebinding_cancels_only_that_plugin() {
    let root = tempfile::tempdir().unwrap();
    let mut host = host_with_plugins(root.path(), false);
    let uart = connect_demo();
    host.bind_plugin("test.a", Some(uart.access()));
    host.bind_plugin("test.b", Some(uart.access()));
    host.invoke("test.a", "check", "wait").unwrap();
    // Same Access is a single write transaction scheduler: a second transaction
    // is rejected until the first completes/cancels, just like terminal + plugin.
    let error = host.invoke("test.b", "check", "wait").unwrap_err();
    assert!(error.contains("串口忙"), "{error}");
    host.cancel_plugin("test.a");
    assert!(wait_one(&mut host).1.unwrap_err().contains("取消"));

    let other_a = connect_demo();
    let other_b = connect_demo();
    host.bind_plugin("test.a", Some(other_a.access()));
    host.bind_plugin("test.b", Some(other_b.access()));
    host.invoke("test.a", "check", "wait").unwrap();
    host.invoke("test.b", "check", "wait").unwrap();
    until(|| host.running_count() == 2);
    // Changing only plugin A's port cancels only A's serial job.
    let third = connect_demo();
    assert!(host.bind_plugin("test.a", Some(third.access())));
    let result = wait_one(&mut host);
    assert_eq!(result.0, "test.a");
    assert!(result.1.unwrap_err().contains("取消"));
    assert!(host.running_for("test.b"));
    assert!(host.poll().is_none());
    host.cancel_plugin("test.b");
    assert!(wait_one(&mut host).1.unwrap_err().contains("取消"));
}

#[test]
fn observers_follow_their_own_plugin_binding() {
    let root = tempfile::tempdir().unwrap();
    let mut host = host_with_plugins(root.path(), true);
    let uart_a = connect_demo();
    let uart_b = connect_demo();
    host.bind_plugin("test.a", Some(uart_a.access()));
    host.bind_plugin("test.b", Some(uart_b.access()));
    host.observe("test.a").unwrap();
    host.observe("test.b").unwrap();
    uart_a.write(b"a\n".to_vec()).unwrap();
    uart_b.write(b"b\n".to_vec()).unwrap();
    let mut seen_a = false;
    let mut seen_b = false;
    until(|| {
        for update in host.drain() {
            if update.plugin == "test.a" && update.panel.title == "obs-test.a" {
                seen_a = true;
                assert_eq!(update.generation, uart_a.access().generation());
            }
            if update.plugin == "test.b" && update.panel.title == "obs-test.b" {
                seen_b = true;
                assert_eq!(update.generation, uart_b.access().generation());
            }
        }
        seen_a && seen_b
    });
    // Replacing only A's binding cancels only A's observer and preserves B's.
    let other = connect_demo();
    host.bind_plugin("test.a", Some(other.access()));
    until(|| {
        host.drain();
        !host.observing("test.a")
    });
    assert!(host.observing("test.b"));
    host.unobserve("test.b");
}

#[test]
fn v6_same_port_queues_before_spawning_and_rebind_cancels_waiter() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::at(root.path()).unwrap();
    let uart = connect_demo();
    for id in ["test.a", "test.b"] {
        setup_plugin(root.path(), id, false);
        let dir = root.path().join(id);
        let path = dir.join("plugin.json");
        let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        m["api_min"] = json!(6);
        m["api_max"] = json!(6);
        fs::write(path, m.to_string()).unwrap();
        host.import(&dir).unwrap();
        host.set_enabled(id, true).unwrap();
        host.bind_plugin(id, Some(uart.access()));
    }
    let held = uart.access().begin("hold").unwrap();
    host.invoke("test.a", "check", "410a").unwrap();
    uart.write(b"M\n".to_vec()).unwrap();
    host.invoke("test.b", "check", "420a").unwrap();
    assert_eq!(host.running_count(), 2);
    held.finish();
    for (_, result) in collect(&mut host, 2) {
        result.unwrap();
    }
    let bytes: Vec<_> = uart
        .read(0)
        .events
        .iter()
        .filter(|e| e.dir == rustcom_core::Direction::Tx)
        .flat_map(|e| e.bytes.iter().copied())
        .collect();
    assert_eq!(bytes, b"A\nM\nB\n");
    let held = uart.access().begin("hold").unwrap();
    host.invoke("test.b", "check", "430a").unwrap();
    host.bind_plugin("test.b", None);
    assert!(wait_one(&mut host).1.unwrap_err().contains("取消"));
    held.finish();
    assert_eq!(uart.read(0).tx, 6);
}
