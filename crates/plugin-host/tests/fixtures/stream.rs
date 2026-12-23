//! Minimal v5/v6 stream peer compiled by host integration tests.
use std::{
    fs,
    io::{self, BufRead, Write},
};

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

fn receive(mut stdin: impl BufRead) -> Option<String> {
    let mut line = String::new();
    (stdin.read_line(&mut line).unwrap() > 0).then_some(line)
}

fn main() {
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("worker") {
        use std::os::windows::fs::OpenOptionsExt;
        let _lock = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .open("worker.lock")
            .unwrap();
        fs::write("worker.ready", b"yes").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(20));
        return;
    }
    let stdin = io::stdin();
    let mut input = stdin.lock();
    fs::write("started", b"yes").unwrap();
    let hello = receive(&mut input).unwrap();
    let api = field(&hello, "api").unwrap();
    let plugin_id = field(&hello, "plugin").unwrap_or("test.stream");
    if std::path::Path::new("slow-start").exists() {
        std::thread::sleep(std::time::Duration::from_millis(5250));
    }
    send(&format!(
        r#"{{"type":"ready","api":{api},"plugin":{plugin_id:?}}}"#
    ));
    let first = receive(&mut input).unwrap();
    let bound = field(&first, "type") == Some("bind");
    let invoke = if bound {
        receive(&mut input).unwrap()
    } else {
        first
    };
    if field(&invoke, "type") == Some("events") {
        assert!(bound);
        let mut event = invoke;
        loop {
            let id = field(&event, "id").unwrap();
            send(&format!(
                r#"{{"type":"view","id":{id},"panel":{{"title":"Observer","rows":[["mode","passive"]],"logs":["seen"]}}}}"#
            ));
            let Some(next) = receive(&mut input) else { return };
            event = next;
        }
    }
    let mode = field(&invoke, "input").unwrap_or("echo");
    let command = field(&invoke, "command").unwrap_or("echo");
    let id = field(&invoke, "id").unwrap().parse::<u64>().unwrap();
    if command == "page_describe" {
        assert!(!bound);
        let payload = r#"{"version":1,"title":"Stream page","description":"test extension","quick_actions":[{"id":"echo","label":"Echo"}],"requests":[{"id":"req","label":"Req","preview":true,"submit_label":"Go","fields":[{"id":"mode","label":"Mode","kind":"text","default":"a"}]}]}"#;
        send(&format!(
            "{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}",
            payload
        ));
        return;
    }
    if command == "page_preview" {
        assert!(!bound);
        let payload = if invoke.contains("bad") {
            r#"{"version":1,"valid":false,"error":"bad parameter"}"#
        } else {
            r#"{"version":1,"valid":true,"title":"Frame","summary":"demo","hex":"01 02 03 04","confirm":"确认写操作？"}"#
        };
        send(&format!(
            "{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}",
            payload
        ));
        return;
    }
    if command == "page_execute" || command == "offline_execute" {
        assert_eq!(bound, command == "page_execute");
        let payload = r#"{"version":1,"title":"Done","summary":"executed","fields":[{"name":"status","value":"ok"}],"logs":["log line"]}"#;
        send(&format!(
            "{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}",
            payload
        ));
        return;
    }
    if command == "decode" {
        assert!(!bound);
        let payload = if invoke.contains("decode-bad") {
            "offline"
        } else {
            r#"{"version":2,"applicable":true,"title":"Test","summary":"ok","fields":[]}"#
        };
        send(&format!(
            "{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}",
            payload
        ));
        return;
    }
    #[cfg(windows)]
    if mode == "worker" {
        std::process::Command::new(std::env::current_exe().unwrap())
            .arg("worker")
            .status()
            .unwrap();
        return;
    }
    if mode == "offline" {
        assert!(!bound);
        assert!(receive(&mut input).is_none());
        send(&format!(
            r#"{{"type":"result","id":{id},"output":"offline"}}"#
        ));
        return;
    }
    if mode == "decode" || mode == "decode-bad" {
        assert!(!bound);
        let payload = if mode == "decode" {
            r#"{"version":1,"title":"Test","summary":"ok","fields":[]}"#
        } else {
            "offline"
        };
        send(&format!(
            "{{\"type\":\"result\",\"id\":{id},\"output\":{:?}}}",
            payload
        ));
        return;
    }
    if mode == "query" {
        send(&format!(
            r#"{{"type":"configure","id":{id},"purge":false}}"#
        ));
        return;
    }
    if mode == "configure" || mode == "limit" {
        if mode == "configure" {
            send(&format!(
                r#"{{"type":"exchange","id":{id},"tx":"68656c6c6f0a","until":"","timeout_ms":1000}}"#
            ));
            receive(&mut input).unwrap();
            send(&format!(
                r#"{{"type":"read","id":{id},"max_bytes":1,"timeout_ms":1000}}"#
            ));
            assert_eq!(field(&receive(&mut input).unwrap(), "hex"), Some("68"));
        }
        let count = if mode == "limit" { 257 } else { 100 };
        for i in 0..count {
            let change = if mode == "limit" {
                r#", "purge":true"#
            } else if i == 99 {
                r#", "baud":230400, "purge":true"#
            } else {
                ""
            };
            send(&format!(r#"{{"type":"configure","id":{id}{change}}}"#));
            let Some(reply) = receive(&mut input) else {
                return;
            };
            assert_eq!(field(&reply, "type"), Some("configured"));
            assert_eq!(field(&reply, "id").unwrap().parse::<u64>().unwrap(), id);
            let expected = if mode == "configure" && i < 99 {
                "5"
            } else {
                "0"
            };
            assert_eq!(field(&reply, "waiting"), Some(expected));
        }
        send(&format!(r#"{{"type":"result","id":{id},"output":"ok"}}"#));
        return;
    }
    if mode == "wait" {
        loop {
            send(&format!(
                r#"{{"type":"read","id":{id},"max_bytes":16,"timeout_ms":20}}"#
            ));
            if receive(&mut input).is_none() {
                return;
            }
        }
    }
    if mode == "bad-size" {
        send(&format!(
            r#"{{"type":"read","id":{id},"max_bytes":4097,"timeout_ms":20}}"#
        ));
        return;
    }
    // A read timeout returns an empty reply and keeps the lease usable.
    send(&format!(
        r#"{{"type":"read","id":{id},"max_bytes":8,"timeout_ms":20}}"#
    ));
    let first = receive(&mut input).unwrap();
    let first = field(&first, "hex").unwrap();
    send(&format!(
        r#"{{"type":"exchange","id":{id},"tx":"68656c6c6f0a","until":"","timeout_ms":1000}}"#
    ));
    let _written = receive(&mut input).unwrap();
    let mut got = String::new();
    let mut empty = false;
    for _ in 0..32 {
        let limit = if got.is_empty() { 4 } else { 16 };
        send(&format!(
            r#"{{"type":"read","id":{id},"max_bytes":{limit},"timeout_ms":1000}}"#
        ));
        let reply = receive(&mut input).unwrap();
        let data = field(&reply, "hex").unwrap();
        if data.is_empty() {
            empty = true;
            break;
        }
        got.push_str(data);
        if got.len() >= 12 {
            break;
        }
    }
    // A second timeout after draining the tail must still be accepted.
    send(&format!(
        r#"{{"type":"read","id":{id},"max_bytes":16,"timeout_ms":20}}"#
    ));
    let tail = receive(&mut input).unwrap();
    let tail = field(&tail, "hex").unwrap();
    let tail_empty = tail.is_empty();
    let output = format!("ok:{first}:{got}:{empty}:{tail_empty}");
    send(&format!(
        r#"{{"type":"result","id":{id},"output":"{output}"}}"#
    ));
}
