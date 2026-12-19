//! Local file and receive-target validation for the XMODEM example.
use crate::protocol::MAX_FILE_SIZE;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

/// Maximum local path length in bytes allowed for file arguments.
pub const MAX_PATH_BYTES: usize = 2048;
/// Maximum receive file-name length in bytes.
pub const MAX_FILENAME_BYTES: usize = 128;

/// A short, control-character-free display label for a local path.
pub fn file_label(path: &str) -> String {
    let name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path);
    let cleaned: String = name
        .chars()
        .filter(|ch| !ch.is_control())
        .take(60)
        .collect();
    if cleaned.is_empty() {
        "?".into()
    } else {
        cleaned
    }
}

/// Read and bound-check a local file chosen for sending.
pub fn read_send_file(path: &str) -> Result<(Vec<u8>, String), String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("请选择要发送的本地文件".into());
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(format!("文件路径过长（上限 {MAX_PATH_BYTES} 字节）"));
    }
    let label = file_label(path);
    let meta = fs::metadata(path).map_err(|error| format!("无法读取文件 {label} · {error}"))?;
    if !meta.is_file() {
        return Err("所选路径不是文件".into());
    }
    if meta.len() == 0 {
        return Err("待发送文件为空".into());
    }
    if meta.len() > MAX_FILE_SIZE as u64 {
        return Err("文件大小超过 4 MiB 样例上限".into());
    }
    let data = fs::read(path).map_err(|error| format!("无法读取文件 {label} · {error}"))?;
    if data.is_empty() {
        return Err("待发送文件为空".into());
    }
    if data.len() > MAX_FILE_SIZE {
        return Err("文件大小超过 4 MiB 样例上限".into());
    }
    Ok((data, label))
}

/// Validate a receive file name as one safe `.bin` path component.
pub fn validate_filename(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("缺少保存文件名".into());
    }
    if name.len() > MAX_FILENAME_BYTES {
        return Err(format!("保存文件名过长（上限 {MAX_FILENAME_BYTES} 字节）"));
    }
    if name == "." || name == ".." {
        return Err("保存文件名不能是 . 或 ..".into());
    }
    if name.chars().any(char::is_control) {
        return Err("保存文件名不能包含控制字符".into());
    }
    if name.chars().any(|ch| matches!(ch, '/' | '\\' | ':')) {
        return Err("保存文件名不能包含路径分隔符或盘符".into());
    }
    if name
        .chars()
        .any(|ch| matches!(ch, '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err("保存文件名包含 Windows 非法字符".into());
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("保存文件名不能以点或空格结尾".into());
    }
    if !name.to_ascii_lowercase().ends_with(".bin") || name.len() <= 4 {
        return Err("保存文件名必须以 .bin 结尾且不能只有扩展名".into());
    }
    let base = &name[..name.len() - 4];
    if base.is_empty() || base == "." || base == ".." {
        return Err("保存文件名的主体不能为空或仅由点组成".into());
    }
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let upper = name.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    if RESERVED.contains(&stem) {
        return Err("保存文件名使用了 Windows 保留设备名".into());
    }
    let path = Path::new(name);
    let mut components = path.components();
    let single_normal =
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
    if !single_normal {
        return Err("保存文件名必须是单个文件名，不能包含路径".into());
    }
    Ok(name.to_string())
}

/// A validated new-file destination inside the selected directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiveTarget {
    pub directory: PathBuf,
    pub filename: String,
    pub path: PathBuf,
}

/// Validate the selected directory and refuse to overwrite an existing file.
pub fn prepare_receive_target(folder: &str, filename: &str) -> Result<ReceiveTarget, String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err("请选择保存目录".into());
    }
    if folder.len() > MAX_PATH_BYTES {
        return Err(format!("保存目录路径过长（上限 {MAX_PATH_BYTES} 字节）"));
    }
    let filename = validate_filename(filename)?;
    let meta = fs::metadata(folder).map_err(|error| format!("无法访问保存目录 · {error}"))?;
    if !meta.is_dir() {
        return Err("所选保存路径不是目录".into());
    }
    let directory =
        fs::canonicalize(folder).map_err(|error| format!("无法解析保存目录 · {error}"))?;
    let path = directory.join(&filename);
    if path.parent() != Some(directory.as_path()) {
        return Err("保存文件名越界".into());
    }
    if path.as_os_str().len() > MAX_PATH_BYTES {
        return Err(format!("保存目标路径过长（上限 {MAX_PATH_BYTES} 字节）"));
    }
    match fs::symlink_metadata(&path) {
        Ok(_) => return Err(format!("目标文件已存在，拒绝覆盖：{filename}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("无法检查目标文件 · {error}")),
    }
    Ok(ReceiveTarget {
        directory,
        filename,
        path,
    })
}

/// Create the receive file without overwriting (`create_new`), write all data,
/// and remove the new file if writing fails.
pub fn save_new_file(target: &ReceiveTarget, data: &[u8]) -> Result<(), String> {
    if data.len() > MAX_FILE_SIZE {
        return Err("接收文件超过 4 MiB 上限".into());
    }
    if target.path.parent() != Some(target.directory.as_path()) {
        return Err("保存文件名越界".into());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target.path)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                format!("目标文件已存在，拒绝覆盖：{}", target.filename)
            } else {
                format!("无法创建接收文件 {} · {error}", target.filename)
            }
        })?;
    if let Err(error) = file.write_all(data).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&target.path);
        return Err(format!("写入接收文件 {} 失败 · {error}", target.filename));
    }
    Ok(())
}
