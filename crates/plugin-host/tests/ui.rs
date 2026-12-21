use rustcom_plugin_host::{Host, RuntimeUiEvent, UiDocument};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const ID: &str = "test.ui";

fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn static_schema() -> Value {
    json!({
        "version": 1,
        "root": {
            "type": "stack",
            "children": [
                {"type": "badge", "text": "static", "tone": "info"},
                {
                    "type": "button",
                    "id": "refresh",
                    "label": "Refresh",
                    "action": {"type": "event", "event": "refresh", "payload": ""}
                }
            ]
        }
    })
}

fn setup(tmp: &Path) -> Host {
    let exe = tmp.join("test-ui.exe");
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/ui.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let manifest = json!({
        "schema": 1,
        "id": ID,
        "name": "Runtime UI",
        "version": "1.0.0",
        "api_min": 7,
        "api_max": 7,
        "entry": "test-ui.exe",
        "capabilities": ["command", "ui", "ui.runtime"],
        "commands": [{"id": "noop", "title": "Noop"}],
        "contributes": {
            "tabs": [{
                "id": "main",
                "title": "Main",
                "ui": static_schema()
            }]
        }
    });
    fs::write(tmp.join("plugin.json"), manifest.to_string()).unwrap();
    let mut host = Host::at(tmp).unwrap();
    host.import(tmp).unwrap();
    host.set_enabled(ID, true).unwrap();
    host
}

fn schema_text(schema: &UiDocument) -> Option<&str> {
    match &schema.root {
        rustcom_plugin_host::UiNode::Stack { children } => children.first().and_then(|node| {
            if let rustcom_plugin_host::UiNode::Badge { text, .. } = node {
                Some(text.as_str())
            } else {
                None
            }
        }),
        _ => None,
    }
}

#[test]
fn runtime_ui_registers_and_updates_declared_tab() {
    let tmp = tempfile::tempdir().unwrap();
    let mut host = setup(tmp.path());
    assert!(!host.ui_running(ID));
    host.start_ui(ID).unwrap();
    let mut initial = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Schema {
                plugin,
                registration,
                schema,
            } = event
            {
                assert_eq!(plugin, ID);
                assert_eq!(registration, "main");
                initial = Some(schema);
                return true;
            }
        }
        false
    });
    assert_eq!(schema_text(&initial.unwrap()), Some("initial"));

    host.ui_event(ID, "refresh", "refresh", "hello").unwrap();
    let mut updated = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Schema { schema, .. } = event {
                updated = Some(schema);
                return true;
            }
        }
        false
    });
    assert_eq!(schema_text(&updated.unwrap()), Some("event:refresh:hello"));

    host.set_enabled(ID, false).unwrap();
    assert!(!host.ui_running(ID));
}

#[test]
fn runtime_ui_requires_capability() {
    let tmp = tempfile::tempdir().unwrap();
    let mut host = setup(tmp.path());
    host.set_enabled(ID, false).unwrap();
    // Disabled plugins cannot start a worker.
    assert!(host.start_ui(ID).is_err());
}
