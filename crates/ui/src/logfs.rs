//! Unified host-managed log file storage (`logfs`) for built-in Serial and plugins.
//!
//! Directory layout under `<preferences_root>/history`:
//! - Built-in serial: `<root>/` (keeps existing `.rcomlog` and `.log` files)
//! - Plugins:         `<root>/plugins/<plugin_id>/<YYYYMMDD-HHMMSS>-<session>.<ext>`

use crate::preferences;
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const ALLOWED_EXTS: [&str; 4] = ["log", "jsonl", "txt", "csv"];

struct ActiveLog {
    path: PathBuf,
    writer: BufWriter<File>,
}

#[derive(Clone, Debug)]
pub(super) struct PluginLogFile {
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) size: u64,
    pub(super) modified: Option<SystemTime>,
}

pub(super) struct LogFs {
    root: Option<PathBuf>,
    active: HashMap<(String, String), ActiveLog>,
}

impl Default for LogFs {
    fn default() -> Self {
        Self::new(preferences::root().map(|p| p.join("history")))
    }
}

impl LogFs {
    pub(super) fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            active: HashMap::new(),
        }
    }

    pub(super) fn plugin_dir(&self, plugin_id: &str) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        let safe_id = sanitize_segment(plugin_id, "plugin");
        Some(root.join("plugins").join(safe_id))
    }

    pub(super) fn start(
        &mut self,
        plugin_id: &str,
        session: &str,
        ext: Option<&str>,
    ) -> io::Result<PathBuf> {
        let key = (plugin_id.to_owned(), session.to_owned());
        if let Some(mut old) = self.active.remove(&key) {
            let _ = old.writer.flush();
        }
        let dir = self
            .plugin_dir(plugin_id)
            .ok_or_else(|| io::Error::other("个人目录不可用"))?;
        fs::create_dir_all(&dir)?;

        let safe_session = sanitize_segment(session, "session");
        let safe_ext = sanitize_ext(ext);
        let stamp = format_timestamp(SystemTime::now());
        let mut path = dir.join(format!("{stamp}-{safe_session}.{safe_ext}"));
        let mut suffix = 1u32;
        while path.exists() && suffix < 1000 {
            path = dir.join(format!("{stamp}-{safe_session}-{suffix}.{safe_ext}"));
            suffix += 1;
        }
        let file = OpenOptions::new().create_new(true).write(true).open(&path)?;
        self.active.insert(
            key,
            ActiveLog {
                path: path.clone(),
                writer: BufWriter::new(file),
            },
        );
        Ok(path)
    }

    pub(super) fn write(
        &mut self,
        plugin_id: &str,
        session: &str,
        content: &str,
    ) -> io::Result<usize> {
        let key = (plugin_id.to_owned(), session.to_owned());
        if !self.active.contains_key(&key) {
            self.start(plugin_id, session, None)?;
        }
        let entry = self
            .active
            .get_mut(&key)
            .ok_or_else(|| io::Error::other("日志会话未就绪"))?;
        entry.writer.write_all(content.as_bytes())?;
        entry.writer.flush()?;
        Ok(content.len())
    }

    pub(super) fn stop(&mut self, plugin_id: &str, session: &str) -> io::Result<Option<PathBuf>> {
        let key = (plugin_id.to_owned(), session.to_owned());
        let Some(mut entry) = self.active.remove(&key) else {
            return Ok(None);
        };
        entry.writer.flush()?;
        Ok(Some(entry.path))
    }

    pub(super) fn stop_all(&mut self) {
        for (_, mut entry) in self.active.drain() {
            let _ = entry.writer.flush();
        }
    }

    pub(super) fn is_active(&self, plugin_id: &str) -> bool {
        self.active.keys().any(|(pid, _)| pid == plugin_id)
    }

    pub(super) fn is_file_active(&self, path: &Path) -> bool {
        self.active.values().any(|entry| entry.path == path)
    }

    pub(super) fn delete_file(&self, path: &Path) -> io::Result<()> {
        if self.is_file_active(path) {
            return Err(io::Error::other("该日志正在记录中，请先停止记录后再删除"));
        }
        fs::remove_file(path)
    }
}

impl Drop for LogFs {
    fn drop(&mut self) {
        self.stop_all();
    }
}

pub(super) fn sanitize_segment(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch);
        } else if ch.is_whitespace() || matches!(ch, '/' | '\\' | ':') {
            if !out.ends_with('_') {
                out.push('_');
            }
        }
        if out.len() >= 64 {
            break;
        }
    }
    let trimmed = out.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn sanitize_ext(ext: Option<&str>) -> &'static str {
    let Some(raw) = ext else {
        return "log";
    };
    let lower = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    for allowed in ALLOWED_EXTS {
        if lower == allowed {
            return allowed;
        }
    }
    "log"
}

fn format_timestamp(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil date from Unix days (Howard Hinnant algorithm, UTC)
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}{m:02}{d:02}-{hour:02}{min:02}{sec:02}")
}

pub(super) fn list_plugin_files(root: &Path, plugin_id: &str) -> io::Result<Vec<PluginLogFile>> {
    let dir = root.join("plugins").join(sanitize_segment(plugin_id, "plugin"));
    if !dir.try_exists()? {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file() {
            continue;
        }
        let ok_ext = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| {
                ALLOWED_EXTS
                    .iter()
                    .any(|allowed| ext.eq_ignore_ascii_case(allowed))
            });
        if !ok_ext {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        files.push(PluginLogFile {
            path,
            name,
            size: meta.len(),
            modified: meta.modified().ok(),
        });
    }
    files.sort_unstable_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.name.cmp(&a.name))
    });
    Ok(files)
}

pub(super) fn list_existing_plugin_ids(root: &Path) -> Vec<String> {
    let plugins_dir = root.join("plugins");
    let Ok(entries) = fs::read_dir(&plugins_dir) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.is_empty() && list_plugin_files(root, &name).is_ok_and(|f| !f.is_empty()) {
                ids.push(name);
            }
        }
    }
    ids.sort();
    ids
}

pub(super) fn read_preview(path: &Path, max_bytes: usize) -> io::Result<(String, bool)> {
    let mut file = File::open(path)?;
    let total = file.metadata()?.len() as usize;
    let limit = max_bytes.max(256);
    let mut buf = Vec::with_capacity(total.min(limit));
    io::Read::by_ref(&mut file).take(limit as u64).read_to_end(&mut buf)?;
    let truncated = total > buf.len();
    let text = String::from_utf8_lossy(&buf).into_owned();
    Ok((text, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("rustcom-logfs-test-{tag}-{nanos}"))
    }

    #[test]
    fn sanitize_prevents_path_traversal() {
        assert_eq!(sanitize_segment("../evil/path:1", "fallback"), "evil_path_1");
        assert_eq!(sanitize_segment("...", "fallback"), "fallback");
        assert_eq!(sanitize_ext(Some("JSONL")), "jsonl");
        assert_eq!(sanitize_ext(Some("exe")), "log");
    }

    #[test]
    fn logfs_write_list_preview_and_delete_lifecycle() {
        let root = temp_root("lifecycle");
        let mut logfs = LogFs::new(Some(root.clone()));

        let path = logfs
            .start("rustcom.mqtt", "rx-stream", Some("jsonl"))
            .expect("start log");
        assert!(logfs.is_active("rustcom.mqtt"));
        assert!(logfs.is_file_active(&path));
        assert!(logfs.delete_file(&path).is_err());

        logfs
            .write("rustcom.mqtt", "rx-stream", "{\"topic\":\"a/b\"}\n")
            .expect("write line");
        let stopped = logfs.stop("rustcom.mqtt", "rx-stream").expect("stop log");
        assert_eq!(stopped.as_deref(), Some(path.as_path()));
        assert!(!logfs.is_active("rustcom.mqtt"));

        let ids = list_existing_plugin_ids(&root);
        assert_eq!(ids, vec!["rustcom.mqtt".to_string()]);

        let files = list_plugin_files(&root, "rustcom.mqtt").expect("list files");
        assert_eq!(files.len(), 1);
        assert!(files[0].name.ends_with("-rx-stream.jsonl"));

        let (text, truncated) = read_preview(&path, 1024).expect("preview");
        assert_eq!(text, "{\"topic\":\"a/b\"}\n");
        assert!(!truncated);

        logfs.delete_file(&path).expect("delete closed log");
        assert!(list_plugin_files(&root, "rustcom.mqtt").unwrap().is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
