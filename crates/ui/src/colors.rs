use super::*;
use rustcom_analysis::{
    highlight::{Engine, Settings},
    stream::{Line, Lines, Record, Stream},
};
use std::{
    fs,
    path::Path,
    sync::mpsc::{self, Receiver, SyncSender},
};

fn path() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("RustCOM").join("highlight.json"))
        .ok_or_else(|| "未找到 LOCALAPPDATA".into())
}
const LIMIT: u64 = 256 * 1024;
fn read(path: &Path) -> Result<Settings, String> {
    use std::io::Read;
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(e.to_string()),
    };
    let mut data = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > LIMIT {
        return Err("配置文件过大".into());
    }
    serde_json::from_slice(&data).map_err(|e| e.to_string())
}
fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(settings)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other("配置文件过大"));
    }
    write_atomic(path, &data)
}

pub(super) fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let written = file.write_all(data).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

// One outstanding batch per view. Dropping the channels invalidates results
// on capture resets, regrouping and rule edits without blocking the serial loop.
struct Worker {
    send: SyncSender<Vec<Record>>,
    recv: Receiver<Lines>,
    busy: bool,
    cursor: Option<(u64, u64)>,
}
impl Worker {
    fn new(engine: Engine, ansi: bool) -> Self {
        let (send, jobs) = mpsc::sync_channel::<Vec<Record>>(1);
        let (results, recv) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut stream = Stream::default();
            while let Ok(records) = jobs.recv() {
                if results
                    .send(stream.process(&records, &engine, ansi))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            send,
            recv,
            busy: false,
            cursor: None,
        }
    }
}
pub(super) struct Colors {
    pub(super) settings: Settings,
    engine: Engine,
    worker: Option<Worker>,
    cache: Lines,
    pub(super) index: search::Index,
    versions: std::collections::BTreeMap<u64, u64>,
    pub(super) revision: u64,
}
impl Colors {
    fn changed(&mut self, changed: bool) -> bool {
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }
    pub(super) fn load() -> (Self, String) {
        let loaded = if cfg!(test) {
            Ok(Settings::default())
        } else {
            path().and_then(|p| read(&p))
        };
        let (settings, engine, message) =
            match loaded.and_then(|s| Engine::compile(&s).map(|e| (s, e))) {
                Ok((s, e)) => (s, e, String::new()),
                Err(e) => {
                    let s = Settings::default();
                    let engine = Engine::compile(&s).unwrap();
                    (s, engine, format!("高亮配置读取失败，已使用默认设置：{e}"))
                }
            };
        (
            Self {
                settings,
                engine,
                worker: None,
                cache: Lines::new(),
                index: Default::default(),
                versions: Default::default(),
                revision: 0,
            },
            message,
        )
    }
    pub(super) fn reset(&mut self) {
        self.worker = None;
        self.cache.clear();
        self.index = Default::default();
        self.versions.clear();
        self.revision = self.revision.wrapping_add(1);
    }
    pub(super) fn busy(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.busy)
    }
    pub(super) fn set_search(&mut self, q: Option<rustcom_analysis::highlight::Search>) {
        self.reset();
        self.engine.set_search(q);
    }
    pub(super) fn cached(&self, seq: u64, line: usize) -> Option<&Line> {
        self.cache.get(&(seq, line))
    }
    pub(super) fn line(&self, b: &uart::Block, line: usize) -> Option<&Line> {
        if self.versions.get(&b.seq) != Some(&b.last_seq()) {
            return None;
        }
        self.cache.get(&(b.seq, line))
    }
    pub(super) fn tick(&mut self, blocks: &VecDeque<uart::Block>) -> bool {
        let Some(first) = blocks.front() else {
            return false;
        };
        let w = self
            .worker
            .get_or_insert_with(|| Worker::new(self.engine.clone(), self.settings.ansi));
        let mut changed = false;
        while self
            .cache
            .first_key_value()
            .is_some_and(|((seq, _), _)| *seq < first.seq)
        {
            if let Some((key, old)) = self.cache.pop_first() {
                self.index.remove(key, &old);
                changed = true;
            }
        }
        if w.busy {
            let Ok(lines) = w.recv.try_recv() else {
                if changed {
                    self.index.sync(&mut self.cache);
                }
                return self.changed(changed);
            };
            for (key, line) in lines {
                self.index.replace(&mut self.cache, key, line, first.seq);
            }
            w.busy = false;
            changed = true;
        }
        while self
            .versions
            .first_key_value()
            .is_some_and(|(seq, _)| *seq < first.seq)
        {
            self.versions.pop_first();
        }
        let start = w.cursor.map_or(0, |(seq, last)| {
            match blocks.binary_search_by_key(&seq, |b| b.seq) {
                Ok(i) => i + usize::from(blocks[i].last_seq() == last),
                Err(i) => i,
            }
        });
        if start < blocks.len() {
            let mut records = Vec::new();
            let mut bytes = 0;
            for b in blocks.range(start..).take(512) {
                if self.versions.insert(b.seq, b.last_seq()).is_some() {
                    for i in 0..uart::MAX_VISIBLE_LINES {
                        let key = (b.seq, i);
                        let Some(old) = self.cache.remove(&key) else {
                            break;
                        };
                        self.index.remove(key, &old);
                        changed = true;
                    }
                }
                w.cursor = Some((b.seq, b.last_seq()));
                records.push(Record::from(b));
                bytes += b.bytes.len();
                if bytes >= 256 * 1024 {
                    break;
                }
            }
            w.busy = w.send.try_send(records).is_ok();
        }
        if changed {
            self.index.sync(&mut self.cache);
        }
        self.changed(changed)
    }
}
impl Desktop {
    pub(super) fn apply_colors(&mut self, settings: Settings) -> Result<(), String> {
        let mut engine = Engine::compile(&settings)?;
        engine.set_search(self.find.query.clone());
        if !cfg!(test) {
            save(&path()?, &settings).map_err(|e| format!("高亮配置保存失败：{e}"))?;
        }
        self.colors.reset();
        self.colors.settings = settings;
        self.colors.engine = engine;
        self.find.reset();
        self.refresh_colors();
        self.refresh_embedded_states(&[]);
        Ok(())
    }
    /// Temporarily apply highlight settings in memory (e.g. while replaying an
    /// exported `.rcomlog` snapshot) without overwriting `highlight.json`.
    pub(super) fn preview_colors(&mut self, settings: Settings) -> Result<(), String> {
        let mut engine = Engine::compile(&settings)?;
        engine.set_search(self.find.query.clone());
        self.colors.reset();
        self.colors.settings = settings;
        self.colors.engine = engine;
        self.find.reset();
        self.refresh_colors();
        self.refresh_embedded_states(&[]);
        Ok(())
    }
}
pub(super) fn styled(
    text: &str,
    line: Option<&Line>,
    current: Option<rustcom_analysis::stream::Anchor>,
) -> StyledText {
    let label = if text.is_empty() {
        "（空行）"
    } else {
        text
    };
    let spans = line.map(|l| l.display_spans(current)).unwrap_or_default();
    StyledText::new(label.to_owned()).with_highlights(spans.iter().map(|span| {
        let s = span.style;
        (
            span.range.clone(),
            HighlightStyle {
                color: s
                    .fg
                    .or(s.bg)
                    .map(|_| appearance::foreground(s.fg, s.bg).into()),
                background_color: s.bg.map(|c| gpui::rgb(c).into()),
                font_weight: s.bold.then_some(FontWeight::BOLD),
                ..Default::default()
            },
        )
    }))
}
#[cfg(test)]
mod tests {
    use super::{fs, read, save};
    #[test]
    fn settings_replace_and_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("highlight.json");
        let mut s = read(&path).unwrap();
        save(&path, &s).unwrap();
        s.ansi = false;
        save(&path, &s).unwrap();
        assert_eq!(read(&path).unwrap(), s);
        fs::write(&path, b"{").unwrap();
        assert!(read(&path).is_err());
    }
}
