//! Minimal embedded-window UI peer used by host integration tests.
use std::io::{self, BufRead, Write};

fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let start = line.find(&format!("\"{key}\":"))? + key.len() + 3;
    let rest = &line[start..];
    if let Some(rest) = rest.strip_prefix('"') {
        rest.find('"').map(|end| &rest[..end])
    } else {
        rest.split([',', '}']).next()
    }
}

fn send(text: &str) {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes()).unwrap();
    out.write_all(b"\n").unwrap();
    out.flush().unwrap();
}

fn main() {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line).unwrap() == 0 {
            return;
        }
        let kind = field(&line, "type").unwrap_or("");
        match kind {
            "hello" => {
                let api = field(&line, "api").unwrap_or("7");
                send(&format!(
                    r#"{{"type":"ready","api":{api},"plugin":"test.embedded"}}"#
                ));
            }
            "ui_window_init" => {
                let id = field(&line, "id").unwrap_or("1");
                send(&format!(
                    r#"{{"type":"ui_window","id":{id},"handle":4660}}"#
                ));
                send(&format!(
                    r#"{{"type":"result","id":{id},"output":"ready"}}"#
                ));
            }
            "ui_visible" => {
                if field(&line, "visible").unwrap_or("false") == "true" {
                    send(
                        r#"{"type":"ui_command","request":7,"command":"noop","input":"hello"}"#,
                    );
                }
            }
            "ui_command_result" => {
                let request = field(&line, "request").unwrap_or("0");
                let _ = request;
                send(r#"{"type":"ui_window","id":0,"handle":22136}"#);
            }
            "ui_host_state" => {
                send(
                    r#"{"type":"ui_host_action","request":9,"action":{"type":"select_port","port":"COM9"}}"#,
                );
            }
            "ui_host_result" => {
                send(r#"{"type":"ui_window","id":0,"handle":13398}"#);
            }
            "ui_panel" => {
                send(
                    r#"{"type":"ui_command","request":13,"command":"noop","input":"panel-ok"}"#,
                );
            }
            "invoke" => {
                let id = field(&line, "id").unwrap_or("1");
                send(&format!(
                    r#"{{"type":"result","id":{id},"output":"impl-output"}}"#
                ));
                return;
            }
            _ => {}
        }
    }
}
