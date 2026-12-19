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
    if std::path::Path::new("slow-start").exists() {
        std::thread::sleep(std::time::Duration::from_millis(5250));
    }
    send(&format!(
        r#"{{"type":"ready","api":{api},"plugin":"test.stream"}}"#
    ));
    let first = receive(&mut input).unwrap();
    let bound = field(&first, "type") == Some("bind");
    let invoke = if bound {
        receive(&mut input).unwrap()
    } else {
        first
    };
    let mode = field(&invoke, "input").unwrap_or("echo");
    let id = field(&invoke, "id").unwrap().parse::<u64>().unwrap();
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
