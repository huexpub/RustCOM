use rustcom_plugin_host::{Host, RuntimeUiEvent, UiHostAction, UiHostState};
use rustcom_plugin_api::{Note, Panel};
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const ID: &str = "test.embedded";

fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn setup(tmp: &Path) -> Host {
    let exe = tmp.join("test-embedded.exe");
    assert!(
        Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/embedded.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    let manifest = json!({
        "schema": 1,
        "id": ID,
        "name": "Embedded UI",
        "version": "1.0.0",
        "api_min": 7,
        "api_max": 7,
        "entry": "test-embedded.exe",
        "ui_presentation": "embedded_window",
        "capabilities": ["command", "ui", "ui.embedded"],
        "commands": [{"id": "noop", "title": "Noop"}],
    });
    fs::write(tmp.join("plugin.json"), manifest.to_string()).unwrap();
    let mut host = Host::at(tmp).unwrap();
    host.import(tmp).unwrap();
    host.set_enabled(ID, true).unwrap();
    host
}

#[test]
fn embedded_window_registers_handle_and_routes_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let mut host = setup(tmp.path());
    host.start_ui(ID).unwrap();

    let mut registered = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Window { plugin, handle } = event {
                assert_eq!(plugin, ID);
                registered = Some(handle);
                return true;
            }
        }
        false
    });
    assert_eq!(registered, Some(0x1234));

    host.ui_visible(ID, true).unwrap();
    let mut requested = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Command {
                plugin,
                request,
                command,
                input,
            } = event
            {
                assert_eq!(plugin, ID);
                requested = Some((request, command, input));
                return true;
            }
        }
        false
    });
    assert_eq!(
        requested,
        Some((7, "noop".into(), "hello".into()))
    );

    host.invoke_ui(ID, "noop", "hello", 7).unwrap();
    let mut result = None;
    until(|| {
        while let Some(event) = host.poll() {
            result = Some(event.1);
        }
        result.is_some()
    });
    assert_eq!(result.unwrap(), Ok("impl-output".into()));

    let mut roundtrip = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Window { handle, .. } = event {
                roundtrip = Some(handle);
                return true;
            }
        }
        false
    });
    assert_eq!(roundtrip, Some(0x5678));

    host.set_enabled(ID, false).unwrap();
    assert!(!host.ui_running(ID));
}

#[test]
fn embedded_host_state_actions_and_panels_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let mut host = setup(tmp.path());
    host.start_ui(ID).unwrap();

    let mut registered = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Window { handle, .. } = event {
                registered = Some(handle);
                return true;
            }
        }
        false
    });
    assert_eq!(registered, Some(0x1234));

    host.ui_host_state(ID, UiHostState::default()).unwrap();
    let mut action = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::HostAction {
                plugin,
                request,
                action: received,
            } = event
            {
                assert_eq!(plugin, ID);
                action = Some((request, received));
                return true;
            }
        }
        false
    });
    assert_eq!(
        action,
        Some((
            9,
            UiHostAction::SelectPort {
                port: Some("COM9".into())
            }
        ))
    );

    host.ui_host_result(ID, 9, true, "ok".into()).unwrap();
    let mut result_seen = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Window { handle, .. } = event {
                result_seen = Some(handle);
                return true;
            }
        }
        false
    });
    assert_eq!(result_seen, Some(13398));

    let panel = Panel {
        title: "设备信息".into(),
        rows: vec![["状态".into(), "在线".into()]],
        logs: vec!["TX 00".into()],
        notes: vec![],
    };
    host.ui_panel(ID, &panel).unwrap();
    let mut panel_seen = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Command {
                request,
                command,
                input,
                ..
            } = event
            {
                panel_seen = Some((request, command, input));
                return true;
            }
        }
        false
    });
    assert_eq!(
        panel_seen,
        Some((13, "noop".into(), "panel-ok".into()))
    );

    let oversized = Panel {
        title: "oversized".into(),
        rows: vec![["k".repeat(400), "v".repeat(400)]; 32],
        logs: vec!["l".repeat(400); 32],
        notes: (0..64)
            .map(|i| Note {
                first: i,
                last: i + 1,
                start: 0,
                end: 1,
                text: "n".repeat(500),
            })
            .collect(),
    };
    host.ui_panel(ID, &oversized).unwrap();
    let mut after_oversized = None;
    until(|| {
        for event in host.drain_ui() {
            if let RuntimeUiEvent::Command { input, .. } = event {
                after_oversized = Some(input);
                return true;
            }
        }
        false
    });
    assert_eq!(after_oversized, Some("panel-ok".into()));

    host.set_enabled(ID, false).unwrap();
    assert!(!host.ui_running(ID));
}
