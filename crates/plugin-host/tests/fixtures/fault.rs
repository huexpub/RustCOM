//! Tiny standalone test peer. Compiled only by the fault-recovery test.
use std::{fs, io};
fn main() {
    fs::write("started", b"yes").unwrap();
    let mode = fs::read_to_string("mode").unwrap();
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    if mode.starts_with("capture.") {
        println!(r#"{{"type":"ready","api":2,"plugin":"{mode}"}}"#);
        io::stdin().read_line(&mut line).unwrap();
        for id in 1u64.. {
            line.clear();
            if io::stdin().read_line(&mut line).unwrap() == 0 {
                return;
            }
            fs::write(format!("batch-{id}"), &line).unwrap();
            println!(r#"{{"type":"view","id":{id},"panel":{{"title":"{id}"}}}}"#);
        }
    }
    if mode == "lines" {
        println!(r#"{{"type":"ready","api":3,"plugin":"test.fault"}}"#);
        line.clear();
        io::stdin().read_line(&mut line).unwrap();
        line.clear();
        io::stdin().read_line(&mut line).unwrap();
        let id = line
            .split("\"id\":")
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        println!(r#"{{"type":"lines","id":{id},"dtr":true,"rts":false}}"#);
        line.clear();
        io::stdin().read_line(&mut line).unwrap();
        assert!(line.contains("line_state"), "{line}");
        std::thread::sleep(std::time::Duration::from_millis(150));
        println!(r#"{{"type":"result","id":{id},"output":"ok"}}"#);
        return;
    }
    if mode.starts_with("serial-") {
        println!(r#"{{"type":"ready","api":2,"plugin":"test.fault"}}"#);
        for _ in 0..2 {
            line.clear();
            io::stdin().read_line(&mut line).unwrap();
        }
        let id = line
            .split("\"id\":")
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        let until = if mode == "serial-timeout" { "ff" } else { "41" };
        println!(r#"{{"type":"exchange","id":{id},"tx":"41","until":"{until}","timeout_ms":150}}"#);
        line.clear();
        io::stdin().read_line(&mut line).unwrap();
        if mode == "serial-cancel" {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
        std::process::exit(42);
    }
    match mode.as_str() {
        "crash" => std::process::exit(42),
        "invalid" => println!("not-json"),
        "oversize" => println!("{}", "A".repeat(70000)),
        "unknown" => println!(r#"{{"type":"ready","api":1,"plugin":"other"}}"#),
        _ => {
            println!(r#"{{"type":"ready","api":1,"plugin":"test.fault"}}"#);
            io::stdin().read_line(&mut line).unwrap();
            if mode == "stall" {
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
            eprintln!("{}", "x".repeat(70000));
            println!(r#"{{"type":"result","id":999,"output":"wrong id"}}"#);
        }
    }
}
