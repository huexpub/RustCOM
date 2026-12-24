//! Versioned JSON Lines. A terminating newline commits each record.
use super::{Direction, Event, device, log_time, uart};
use rustcom_analysis::highlight;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::mpsc::{self, SyncSender, TrySendError},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const LINE_LIMIT: usize = 64 * 1024;
const HEADER_LIMIT: usize = 512 * 1024;
const NAME_LIMIT: usize = 4096;
pub(super) const RCOMLOG_EXT: &str = "rcomlog";

/// Optional display, highlight and plugin-recognition snapshot saved in `.rcomlog`
/// headers so re-importing reproduces the exact colors and detected devices.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub(super) struct Meta {
    pub(super) binary: bool,
    pub(super) time_mode: log_time::TimeMode,
    pub(super) idle_ms: u64,
    pub(super) highlight: highlight::Settings,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) associations: Vec<device::Association>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    rustcom: u8,
    port: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meta: Option<Meta>,
}

#[derive(Serialize, Deserialize)]
enum Dir {
    Rx,
    Tx,
}

#[derive(Serialize, Deserialize)]
struct Record {
    seq: u64,
    elapsed: Duration,
    since_epoch: Duration,
    dir: Dir,
    bytes: Vec<u8>,
    owner: Option<String>,
    transaction: Option<u64>,
    after_reconnect: bool,
    prefix: Vec<u8>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    char_us: u32,
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn validate_lengths(bytes: usize, owner: Option<&str>) -> io::Result<()> {
    if bytes > uart::MAX_READ.max(uart::MAX_SEND) || owner.is_some_and(|s| s.len() > NAME_LIMIT) {
        return Err(invalid("日志事件过大"));
    }
    Ok(())
}

impl Record {
    fn from_event(event: Event) -> io::Result<Self> {
        let (after_reconnect, prefix) = event.playback_context();
        Ok(Self {
            seq: event.seq,
            elapsed: event.elapsed,
            since_epoch: event
                .timestamp
                .duration_since(UNIX_EPOCH)
                .map_err(|_| invalid("日志时间早于 Unix 纪元"))?,
            dir: match event.dir {
                Direction::Rx => Dir::Rx,
                Direction::Tx => Dir::Tx,
            },
            bytes: event.bytes.to_vec(),
            owner: event.owner.as_deref().map(str::to_owned),
            transaction: event.transaction,
            after_reconnect,
            prefix: prefix.to_vec(),
            char_us: event.char_us(),
        })
    }

    fn into_event(self) -> io::Result<Event> {
        validate_lengths(self.bytes.len(), self.owner.as_deref())?;
        let timestamp = UNIX_EPOCH
            .checked_add(self.since_epoch)
            .ok_or_else(|| invalid("日志时间超出范围"))?;
        let dir = match self.dir {
            Dir::Rx => Direction::Rx,
            Dir::Tx => Direction::Tx,
        };
        let mut event =
            Event::recorded(self.seq, self.elapsed, dir, self.bytes).with_timestamp(timestamp);
        event.set_char_us(self.char_us);
        event.owner = self.owner.map(Into::into);
        event.transaction = self.transaction;
        event.restore_playback_context(self.after_reconnect, &self.prefix)?;
        Ok(event)
    }
}

fn create_file(dir: &Path, now: SystemTime) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let t = log_time::local_wall_clock(now);
    let stem = format!(
        "{:02}-{:02}-{:02}-{:02}{:02}{:02}",
        t.year.rem_euclid(100),
        t.month,
        t.day,
        t.hour,
        t.minute,
        t.second
    );
    for i in 0u64.. {
        let name = if i == 0 {
            format!("{stem}.log")
        } else {
            format!("{stem}-{i}.log")
        };
        match File::create_new(dir.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            result => return result,
        }
    }
    unreachable!()
}

pub(super) struct Writer {
    sender: Option<SyncSender<Vec<Event>>>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl Writer {
    pub(super) fn create(dir: &Path, port: &str) -> io::Result<Self> {
        if port.is_empty() || port.len() > NAME_LIMIT {
            return Err(invalid("无效的日志端口名"));
        }
        let mut out = BufWriter::new(create_file(dir, SystemTime::now())?);
        serde_json::to_writer(
            &mut out,
            &Header {
                rustcom: 1,
                port: port.into(),
                meta: None,
            },
        )?;
        out.write_all(b"\n")?;
        out.flush()?;
        let (sender, receiver) = mpsc::sync_channel::<Vec<Event>>(2);
        let worker = thread::Builder::new()
            .name("capture".into())
            .spawn(move || {
                // A session can already have traffic when recording starts. Never
                // persist a UTF-8 prefix from bytes received before this file.
                let mut available = [0usize; 2];
                for batch in receiver {
                    for event in batch {
                        let index = event.dir as usize;
                        let mut record = Record::from_event(event)?;
                        if record.after_reconnect {
                            available = [0; 2];
                        }
                        if record.prefix.len() > available[index] {
                            record.prefix.clear();
                        }
                        available[index] = (available[index] + record.bytes.len()).min(3);
                        serde_json::to_writer(&mut out, &record)?;
                        out.write_all(b"\n")?;
                    }
                    out.flush()?;
                }
                out.get_ref().sync_all()
            })?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
        })
    }

    pub(super) fn append(&mut self, events: Vec<Event>) -> io::Result<()> {
        if events.is_empty() && self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return Ok(());
        }
        if events.len() > uart::LIMIT {
            return Err(invalid("日志批次过大"));
        }
        for event in &events {
            validate_lengths(event.bytes.len(), event.owner.as_deref())?;
        }
        let closed = || io::Error::new(io::ErrorKind::BrokenPipe, "日志写入线程已退出");
        match self.sender.as_ref().ok_or_else(closed)?.try_send(events) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "日志写入队列已满",
            )),
            Err(TrySendError::Disconnected(_)) => {
                self.close()?;
                Err(closed())
            }
        }
    }

    fn close(&mut self) -> io::Result<()> {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("日志写入线程异常退出"))??;
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> io::Result<()> {
        self.close()
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

pub(super) struct Chunk {
    pub(super) port: String,
    pub(super) meta: Option<Meta>,
    pub(super) events: VecDeque<Event>,
    pub(super) next: Option<u64>,
    pub(super) truncated: bool,
}

fn read_line_bounded(reader: &mut impl BufRead, line: &mut Vec<u8>, limit: usize) -> io::Result<()> {
    line.clear();
    if reader.take(limit as u64 + 1).read_until(b'\n', line)? > limit {
        return Err(invalid("日志行过长"));
    }
    Ok(())
}

fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<()> {
    read_line_bounded(reader, line, LINE_LIMIT)
}

fn parse<T: serde::de::DeserializeOwned>(line: &[u8]) -> io::Result<T> {
    serde_json::from_slice(line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn header(reader: &mut impl BufRead) -> io::Result<(String, Option<Meta>, u64)> {
    let mut line = Vec::new();
    read_line_bounded(reader, &mut line, HEADER_LIMIT)?;
    let header: Header = parse(&line)?;
    if !line.ends_with(b"\n")
        || !matches!(header.rustcom, 1 | 2)
        || header.port.is_empty()
        || header.port.len() > NAME_LIMIT
    {
        return Err(invalid("无效的 RustCOM 日志头"));
    }
    Ok((header.port, header.meta, line.len() as u64))
}
pub(super) fn port(path: &Path) -> io::Result<String> {
    header(&mut BufReader::new(File::open(path)?)).map(|h| h.0)
}
pub(super) fn write_header(w: &mut impl Write, port: &str, meta: &Meta) -> io::Result<()> {
    if port.is_empty() || port.len() > NAME_LIMIT {
        return Err(invalid("无效的日志端口名"));
    }
    let header = Header {
        rustcom: 2,
        port: port.into(),
        meta: Some(meta.clone()),
    };
    let encoded = serde_json::to_vec(&header).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if encoded.len() + 1 > HEADER_LIMIT {
        return Err(invalid("日志头快照过大"));
    }
    w.write_all(&encoded)?;
    w.write_all(b"\n")
}
pub(super) fn write_record(w: &mut impl Write, event: &Event) -> io::Result<()> {
    let record = Record::from_event(event.clone())?;
    serde_json::to_writer(&mut *w, &record)?;
    w.write_all(b"\n")
}
fn decode(line: &[u8], previous: Option<u64>) -> io::Result<Event> {
    let event = parse::<Record>(line)?.into_event()?;
    if event.bytes.is_empty()
        || event.seq == u64::MAX
        || previous.is_some_and(|seq| seq >= event.seq)
    {
        return Err(invalid("无效日志事件或序号"));
    }
    Ok(event)
}
// Bound an export to the file length at open even if a live writer is appending.
pub(super) fn visit(
    path: &Path,
    mut visit: impl FnMut(Event) -> io::Result<()>,
) -> io::Result<bool> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut reader = BufReader::new(file.take(size));
    header(&mut reader)?;
    let mut line = Vec::new();
    let mut previous = None;
    loop {
        read_line(&mut reader, &mut line)?;
        if !line.ends_with(b"\n") {
            return Ok(!line.is_empty());
        }
        let event = decode(&line, previous)?;
        previous = Some(event.seq);
        visit(event)?;
    }
}
pub(super) fn load(path: &Path, offset: u64) -> io::Result<Chunk> {
    let mut reader = BufReader::new(File::open(path)?);
    let (port, meta, start) = header(&mut reader)?;
    let mut line = Vec::new();
    if offset != 0 {
        if offset < start || offset > reader.get_ref().metadata()?.len() {
            return Err(invalid("无效的日志偏移量"));
        }
        reader.seek(SeekFrom::Start(offset))?;
    }
    let mut chunk = Chunk {
        port,
        meta,
        events: VecDeque::new(),
        next: None,
        truncated: false,
    };
    while chunk.events.len() < uart::LIMIT {
        read_line(&mut reader, &mut line)?;
        if !line.ends_with(b"\n") {
            chunk.truncated = !line.is_empty();
            return Ok(chunk);
        }
        let event = decode(&line, chunk.events.back().map(|e| e.seq))?;
        chunk.events.push_back(event);
    }
    let next = reader.stream_position()?;
    read_line(&mut reader, &mut line)?;
    if line.ends_with(b"\n") {
        chunk.next = Some(next);
    } else {
        chunk.truncated = !line.is_empty();
    }
    Ok(chunk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_second_never_overwrites() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let now = SystemTime::now();
        create_file(dir.path(), now)?.write_all(b"keep")?;
        create_file(dir.path(), now)?;
        let mut names = fs::read_dir(dir.path())?
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        names.sort_by_key(|p| p.as_os_str().len());
        assert_eq!(names.len(), 2);
        assert_eq!(
            names[0].file_name().unwrap().len(),
            "yy-mm-dd-hhmmss.log".len()
        );
        assert_eq!(fs::read(&names[0])?, b"keep");
        assert!(names[1].to_string_lossy().ends_with("-1.log"));
        Ok(())
    }

    #[test]
    fn pages_preserve_binary_and_context() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut writer = Writer::create(dir.path(), "串口\n1")?;
        let mut first: Vec<_> = (0..uart::LIMIT)
            .map(|i| Event::recorded(i as u64, Duration::ZERO, Direction::Rx, [0xff, 0]))
            .collect();
        first.last_mut().unwrap().bytes = (&[0xe4, 0xb8][..]).into();
        writer.append(first)?;
        let timestamp = SystemTime::now();
        let mut second = Event::recorded(
            uart::LIMIT as u64,
            Duration::from_nanos(123),
            Direction::Rx,
            [0xad],
        )
        .with_timestamp(timestamp)
        .with_char_us(1042);
        second.restore_playback_context(false, &[0xe4, 0xb8])?;
        let mut tx = Event::recorded(
            second.seq + 1,
            Duration::from_secs(1),
            Direction::Tx,
            [0, 255],
        );
        tx.owner = Some("owner\t1".into());
        tx.transaction = Some(u64::MAX);
        tx.restore_playback_context(true, &[])?;
        writer.append(vec![second, tx])?;
        writer.finish()?;
        let path = fs::read_dir(dir.path())?.next().unwrap()?.path();
        let page = load(&path, 0)?;
        assert_eq!(page.port, "串口\n1");
        assert_eq!(page.events.len(), uart::LIMIT);
        let page = load(&path, page.next.unwrap())?;
        assert!(!page.truncated && page.next.is_none());
        assert_eq!(page.events.len(), 2);
        let rx = &page.events[0];
        assert_eq!(rx.seq, uart::LIMIT as u64);
        assert_eq!(rx.text(), "中");
        assert_eq!(rx.elapsed, Duration::from_nanos(123));
        assert_eq!(rx.timestamp, timestamp);
        assert_eq!(rx.char_us(), 1042);
        assert!(fs::read_to_string(&path)?.contains("\"char_us\":1042"));
        let tx = &page.events[1];
        assert_eq!(tx.dir, Direction::Tx);
        assert_eq!(&*tx.bytes, &[0, 255]);
        assert_eq!(tx.owner.as_deref(), Some("owner\t1"));
        assert_eq!(tx.transaction, Some(u64::MAX));
        assert!(tx.playback_context().0);
        Ok(())
    }

    #[test]
    fn legacy_records_without_char_time_default_to_zero() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.log");
        fs::write(
            &path,
            concat!(
                "{\"rustcom\":1,\"port\":\"COM1\"}\n",
                "{\"seq\":7,\"elapsed\":{\"secs\":0,\"nanos\":5000000},\"since_epoch\":{\"secs\":1,\"nanos\":0},\"dir\":\"Rx\",\"bytes\":[254,165],\"owner\":null,\"transaction\":null,\"after_reconnect\":false,\"prefix\":[]}\n"
            ),
        )?;
        let page = load(&path, 0)?;
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].char_us(), 0);
        Ok(())
    }

    #[test]
    fn drop_flushes_and_only_unfinished_tail_is_ignored() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut writer = Writer::create(dir.path(), "COM1")?;
        writer.append(vec![Event::recorded(
            1,
            Duration::ZERO,
            Direction::Tx,
            b"ok",
        )])?;
        drop(writer);
        let path = fs::read_dir(dir.path())?.next().unwrap()?.path();
        let mut file = File::options().append(true).open(&path)?;
        file.write_all(b"{")?;
        let page = load(&path, 0)?;
        assert!(page.truncated && page.next.is_none());
        assert_eq!(page.events.len(), 1);
        file.write_all(b"\n")?;
        assert!(load(&path, 0).is_err());
        fs::write(&path, vec![b'a'; LINE_LIMIT + 1])?;
        assert!(load(&path, 0).is_err());
        Ok(())
    }
}
