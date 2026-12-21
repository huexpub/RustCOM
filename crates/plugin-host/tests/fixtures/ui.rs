//! Minimal v7 runtime UI peer compiled by host integration tests.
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

fn schema(text: &str) -> String {
    format!(
        r#"{{"version":1,"root":{{"type":"stack","children":[{{"type":"badge","text":"{text}","tone":"info"}},{{"type":"button","id":"refresh","label":"Refresh","action":{{"type":"event","event":"refresh","payload":""}}}}]}}}}"#
    )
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
        if kind == "hello" {
            let api = field(&line, "api").unwrap_or("7");
            send(&format!(
                r#"{{"type":"ready","api":{api},"plugin":"test.ui"}}"#
            ));
        } else if kind == "ui_init" {
            let id = field(&line, "id").unwrap_or("1");
            send(&format!(
                r#"{{"type":"ui_update","id":{id},"registration":"main","schema":{}}}"#,
                schema("initial")
            ));
            send(&format!(r#"{{"type":"result","id":{id},"output":"ready"}}"#));
        } else if kind == "ui_event" {
            let id = field(&line, "id").unwrap_or("1");
            let event = field(&line, "event").unwrap_or("");
            let value = field(&line, "value").unwrap_or("");
            send(&format!(
                r#"{{"type":"ui_update","id":{id},"registration":"main","schema":{}}}"#,
                schema(&format!("event:{event}:{value}"))
            ));
            send(&format!(r#"{{"type":"result","id":{id},"output":"ok"}}"#));
        }
    }
}
