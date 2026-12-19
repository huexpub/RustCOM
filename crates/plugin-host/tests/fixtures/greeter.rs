//! Tiny standalone API v1/v2 test plugin compiled by the offline package tests.
use std::io::{self, Write};

const TAG: &str = "TAG_PLACEHOLDER";

fn field(line: &str, key: &str) -> Option<String> {
    let marker = format!("\"{key}\":");
    let start = line.find(&marker)? + marker.len();
    let rest = line[start..].trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = stripped.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                other => out.push(other),
            }
        }
        None
    } else {
        let end = rest
            .find(|c: char| c == ',' || c == '}')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

fn main() {
    let _ = std::fs::write("started", b"yes");
    let mut line = String::new();
    if io::stdin().read_line(&mut line).unwrap() == 0 {
        return;
    }
    let plugin = field(&line, "plugin").unwrap_or_else(|| "unknown".into());
    let api = field(&line, "api").unwrap_or_else(|| "1".into());
    println!("{{\"type\":\"ready\",\"api\":{api},\"plugin\":\"{plugin}\"}}");
    io::stdout().flush().unwrap();
    line.clear();
    if io::stdin().read_line(&mut line).unwrap() == 0 {
        return;
    }
    let id = field(&line, "id").unwrap_or_else(|| "1".into());
    let input = field(&line, "input").unwrap_or_default();
    println!("{{\"type\":\"result\",\"id\":{id},\"output\":\"{TAG}:{input}\"}}");
    io::stdout().flush().unwrap();
}
