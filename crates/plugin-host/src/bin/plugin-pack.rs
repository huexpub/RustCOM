//! Offline package signing tool for RustCOM plugins.
//!
//! Usage:
//!   plugin-pack keygen <private-key.pk8>
//!   plugin-pack public <private-key.pk8>
//!   plugin-pack pack <plugin-dir> <private-key.pk8> <output.rcom-plugin>

use rustcom_plugin_host::package;
use std::{env, fs, io::Write, path::PathBuf, process::ExitCode};

const USAGE: &str = "用法:
  plugin-pack feed <rustcom|plugin:ID> <version> <url|rustcom.exe> <file> <private-key.pk8> <output.json>
  plugin-pack keygen <private-key.pk8>
  plugin-pack public <private-key.pk8>
  plugin-pack pack <plugin-dir> <private-key.pk8> <output.rcom-plugin>";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("plugin-pack: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(command) = args.first() else {
        eprintln!("{USAGE}");
        return Err("缺少子命令".into());
    };
    match command.as_str() {
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        "keygen" => {
            if args.len() != 2 {
                return Err(format!("keygen 需要且只需要一个私钥路径\n{USAGE}"));
            }
            let path = PathBuf::from(&args[1]);
            if path.exists() {
                return Err(format!("私钥文件已存在，拒绝覆盖 · {}", path.display()));
            }
            let (bytes, public) = package::generate_pkcs8()?;
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent).map_err(|e| format!("无法创建目录 · {e}"))?;
            }
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|e| format!("无法创建私钥文件 · {e}"))?;
            file.write_all(&bytes)
                .map_err(|e| format!("无法写入私钥文件 · {e}"))?;
            file.sync_all()
                .map_err(|e| format!("无法同步私钥文件 · {e}"))?;
            println!("{}", package::public_key_hex(&public));
            Ok(())
        }
        "public" => {
            if args.len() != 2 {
                return Err(format!("public 需要且只需要一个私钥路径\n{USAGE}"));
            }
            let bytes = fs::read(&args[1]).map_err(|e| format!("无法读取私钥文件 · {e}"))?;
            let public = package::public_key_from_pkcs8(&bytes)?;
            println!("{}", package::public_key_hex(&public));
            Ok(())
        }
        "feed" => {
            if args.len() != 7 {
                return Err(USAGE.into());
            }
            let key = fs::read(&args[5]).map_err(|e| e.to_string())?;
            let release = rustcom_plugin_host::updates::Release::sign(
                &args[1],
                &args[2],
                &args[3],
                std::path::Path::new(&args[4]),
                &key,
            )?;
            let data = serde_json::to_vec_pretty(&release).map_err(|e| e.to_string())?;
            fs::write(&args[6], data).map_err(|e| e.to_string())?;
            println!("已生成签名更新清单 · {}", args[6]);
            Ok(())
        }
        "pack" => {
            if args.len() != 4 {
                return Err(format!("pack 需要插件目录、私钥路径和输出文件\n{USAGE}"));
            }
            let input = PathBuf::from(&args[1]);
            let key = fs::read(&args[2]).map_err(|e| format!("无法读取私钥文件 · {e}"))?;
            let output = PathBuf::from(&args[3]);
            let summary = package::pack_directory(&input, &key, &output)?;
            println!(
                "已生成离线插件包 · {} · {} v{} · 入口 {} · sha256 {}",
                output.display(),
                summary.id,
                summary.version,
                summary.entry,
                summary.digest
            );
            Ok(())
        }
        other => Err(format!("未知子命令「{other}」\n{USAGE}")),
    }
}
