//! Tiny multi-port process peer compiled by host integration tests.
//! It echoes hello fields for any manifest ID, can hold a serial job, or echo bytes.
use std::{
    fs,
    io::{self, BufRead, Write},
    time::Duration,
};

fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("\"{key}\":");
    let start = line.find(&marker)? + marker.len();
    let rest = line[start..].trim_start();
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

fn receive(stdin: &mut impl BufRead) -> Option<String> {
    let mut line = String::new();
    (stdin.read_line(&mut line).unwrap() > 0).then_some(line)
}

fn main() {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let hello = receive(&mut input).unwrap();
    let api = field(&hello, "api").unwrap_or("2");
    let plugin = field(&hello, "plugin").unwrap_or("test.multi");
    fs::write(format!("started-{plugin}"), b"yes").unwrap();
    send(&format!(
        r#"{{"type":"ready","api":{api},"plugin":"{plugin}"}}"#
    ));
    let request = receive(&mut input).unwrap();
    let request = if field(&request, "type") == Some("bind") {
        receive(&mut input).unwrap()
    } else {
        request
    };
    if field(&request, "type") == Some("events") {
        let mut event = request;
        loop {
            let id = field(&event, "id").unwrap();
            send(&format!(
                r#"{{"type":"view","id":{id},"panel":{{"title":"obs-{plugin}","logs":["seen-{plugin}"]}}}}"#
            ));
            let Some(next) = receive(&mut input) else {
                return;
            };
            event = next;
        }
    }
    let invoke = request;
    let id = field(&invoke, "id").unwrap();
    let input_hex = field(&invoke, "input").unwrap_or("");
    if input_hex == "wait" {
        std::thread::sleep(Duration::from_secs(30));
        return;
    }
    send(&format!(
        r#"{{"type":"exchange","id":{id},"tx":"{input_hex}","until":"0a","timeout_ms":1500}}"#
    ));
    let reply = receive(&mut input).unwrap();
    let hex = field(&reply, "hex").unwrap_or("");
    send(&format!(
        r#"{{"type":"result","id":{id},"output":"{hex}"}}"#
    ));
}
