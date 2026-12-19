use rustcom_plugin_api::{API, MAX_LINE, Request, Response};
use std::io::{self, BufRead, Read, Write};

const ID: &str = "rustcom.crc16";
fn calculate(input: &str) -> Result<String, &'static str> {
    let compact: String = input.split_whitespace().collect();
    let data = hex::decode(compact).map_err(|_| "请输入成对的 HEX 字节")?;
    if data.is_empty() {
        return Err("请输入待校验的数据");
    }
    let mut crc = 0xffff_u16;
    for &byte in &data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    let [lo, hi] = crc.to_le_bytes();
    Ok(format!(
        "{} B  ·  CRC 0x{crc:04X}  ·  发送顺序 {lo:02X} {hi:02X}",
        data.len()
    ))
}
fn reply(msg: Response) -> io::Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &msg)?;
    writeln!(out)?;
    out.flush()
}
fn main() -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut read = || -> io::Result<Request> {
        let mut line = String::new();
        stdin.by_ref().take(MAX_LINE as u64).read_line(&mut line)?;
        if !line.ends_with('\n') {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(serde_json::from_str(&line)?)
    };
    if !matches!(read()?, Request::Hello {api:API,plugin} if plugin==ID) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    reply(Response::Ready {
        api: API,
        plugin: ID.into(),
    })?;
    let Request::Invoke { id, command, input } = read()? else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    reply(match command.as_str() {
        "crc16" => match calculate(&input) {
            Ok(output) => Response::Result { id, output },
            Err(message) => Response::Error {
                id,
                code: "invalid_hex".into(),
                message: message.into(),
            },
        },
        _ => Response::Error {
            id,
            code: "unknown_command".into(),
            message: "未知命令".into(),
        },
    })
}
