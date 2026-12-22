//! One owner per serial session. Views consume independent cursors, never the device.
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
pub use tokio_serial::{DataBits, FlowControl, Parity, StopBits};
mod lines;
mod ports;
pub use lines::{Block, MAX_VISIBLE_LINES, PushResult, TextBlocks, raw_lines};
pub use ports::{PortFilter, PortInfo, PortKind, filter_ports, ports};
mod access;
pub use access::{Access, SessionStats, Subscription, Ticket, Transaction};
mod hub;
pub use hub::{PortConsumer, PortSnapshot, SessionHub, same_port};
mod session;
pub use session::{ControlLine, ControlLines, Session};
pub const DEMO: &str = "模拟回环";
pub const LIMIT: usize = 8192;
pub const MAX_SEND: usize = 4096;
pub const MAX_READ: usize = 4096;
pub const MAX_MANUAL_QUEUE: usize = 32;
pub const MAX_TICKET_QUEUE: usize = 32;
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub port: String,
    pub baud: u32,
    pub bits: DataBits,
    pub parity: Parity,
    pub stop: StopBits,
    pub flow: FlowControl,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            port: DEMO.into(),
            baud: 115200,
            bits: DataBits::Eight,
            parity: Parity::None,
            stop: StopBits::One,
            flow: FlowControl::None,
        }
    }
}
impl Config {
    /// UART bits per character on the wire: start + data + parity + stop.
    pub fn char_bits(&self) -> u32 {
        let data = match self.bits {
            DataBits::Five => 5,
            DataBits::Six => 6,
            DataBits::Seven => 7,
            DataBits::Eight => 8,
        };
        let parity = match self.parity {
            Parity::None => 0,
            Parity::Odd | Parity::Even => 1,
        };
        let stop = match self.stop {
            StopBits::One => 1,
            StopBits::Two => 2,
        };
        1 + data + parity + stop
    }
    /// Estimated wire time of one character in microseconds; 0 when baud is 0.
    pub fn char_us(&self) -> u32 {
        line_char_us(self.char_bits(), self.baud)
    }
}
/// Estimated wire time of one UART character in microseconds, rounded up.
pub fn line_char_us(line_bits: u32, baud: u32) -> u32 {
    if line_bits == 0 || baud == 0 {
        return 0;
    }
    (u64::from(line_bits) * 1_000_000).div_ceil(u64::from(baud)).min(u64::from(u32::MAX)) as u32
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Opening,
    Connected,
    Closed,
    Failed(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Rx,
    Tx,
}
#[derive(Debug, Clone)]
pub struct Event {
    pub seq: u64,
    pub elapsed: Duration,
    /// Wall-clock capture time. Offline reconstructed events use the Unix epoch.
    pub timestamp: SystemTime,
    pub dir: Direction,
    pub bytes: Arc<[u8]>,
    pub owner: Option<Arc<str>>,
    pub transaction: Option<u64>,
    after_reconnect: bool,
    prefix: Prefix,
    /// Wire time of one UART character in microseconds at reception; 0 when unknown.
    char_us: u32,
}

// Keep at most three unfinished bytes per direction without decoding binary traffic.
#[derive(Default, Debug, Clone, Copy)]
struct Prefix {
    bytes: [u8; 3],
    len: usize,
}
impl Prefix {
    fn slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
    fn update(&mut self, data: &[u8]) {
        let mut tail = [0; 6];
        let last = &data[data.len().saturating_sub(3)..];
        tail[..self.len].copy_from_slice(self.slice());
        tail[self.len..self.len + last.len()].copy_from_slice(last);
        let end = self.len + last.len();
        self.len = 0;
        for n in 1..=end.min(3) {
            let part = &tail[end - n..end];
            if std::str::from_utf8(part)
                .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
            {
                self.bytes[..n].copy_from_slice(part);
                self.len = n;
                break;
            }
        }
    }
}
impl Event {
    /// Construct an event from a saved capture for offline playback and tests.
    pub fn recorded(seq: u64, elapsed: Duration, dir: Direction, bytes: impl AsRef<[u8]>) -> Self {
        Self {
            seq,
            elapsed,
            timestamp: UNIX_EPOCH,
            dir,
            bytes: Arc::from(bytes.as_ref()),
            owner: None,
            transaction: None,
            after_reconnect: false,
            prefix: Prefix::default(),
            char_us: 0,
        }
    }

    /// Attach an explicit capture time, useful for deterministic display and playback.
    pub fn with_timestamp(mut self, timestamp: SystemTime) -> Self {
        self.timestamp = timestamp;
        self
    }

    /// Wire time of one UART character in microseconds when this event was captured.
    pub fn char_us(&self) -> u32 {
        self.char_us
    }

    /// Attach the wire character time, for replay backfill and tests.
    pub fn with_char_us(mut self, char_us: u32) -> Self {
        self.char_us = char_us;
        self
    }

    /// Backfill the wire character time on a legacy replay event.
    pub fn set_char_us(&mut self, char_us: u32) {
        self.char_us = char_us;
    }

    /// Persist the decoder state so playback can start at any event.
    pub fn playback_context(&self) -> (bool, &[u8]) {
        (self.after_reconnect, self.prefix.slice())
    }

    pub fn restore_playback_context(
        &mut self,
        after_reconnect: bool,
        bytes: &[u8],
    ) -> io::Result<()> {
        let mut prefix = Prefix::default();
        prefix.update(bytes);
        if prefix.slice() != bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid UTF-8 prefix",
            ));
        }
        self.prefix = prefix;
        self.after_reconnect = after_reconnect;
        Ok(())
    }

    /// Characters split across reads are displayed on the row where they complete.
    pub fn text(&self) -> String {
        let mut joined = self.prefix.slice().to_vec();
        joined.extend_from_slice(&self.bytes);
        let mut pending = Prefix::default();
        pending.update(&joined);
        joined.truncate(joined.len() - pending.len);
        String::from_utf8_lossy(&joined).into_owned()
    }
}
struct Log {
    connected_once: bool,
    boundary: bool,
    schedule: access::Schedule,
    start: Instant,
    tails: [Prefix; 2],
    status: Status,
    events: VecDeque<Event>,
    next: u64,
    rx: u64,
    tx: u64,
    /// Wire bits per character for this session; 0 when unknown.
    line_bits: u32,
}
impl Log {
    fn new() -> Self {
        Self {
            connected_once: false,
            boundary: false,
            schedule: Default::default(),
            start: Instant::now(),
            tails: Default::default(),
            status: Status::Opening,
            events: VecDeque::new(),
            next: 0,
            rx: 0,
            tx: 0,
            line_bits: 0,
        }
    }
    fn char_us_at(&self, baud: u32) -> u32 {
        line_char_us(self.line_bits, baud)
    }
    #[cfg(test)]
    fn push(&mut self, dir: Direction, data: &[u8]) {
        self.push_with_char_us(dir, data, 0);
    }
    fn push_with_char_us(&mut self, dir: Direction, data: &[u8], char_us: u32) {
        if self.events.len() == LIMIT {
            self.events.pop_front();
        }
        let tail = &mut self.tails[dir as usize];
        let e = Event {
            owner: None,
            transaction: None,
            after_reconnect: std::mem::take(&mut self.boundary),
            prefix: *tail,
            char_us,
            seq: self.next,
            elapsed: self.start.elapsed(),
            timestamp: SystemTime::now(),
            dir,
            bytes: data.into(),
        };
        tail.update(data);
        self.next += 1;
        match dir {
            Direction::Rx => self.rx += data.len() as u64,
            Direction::Tx => self.tx += data.len() as u64,
        };
        self.events.push_back(e);
    }
    fn since(&self, cursor: u64) -> Batch {
        self.batch(cursor, LIMIT)
    }
    fn batch(&self, cursor: u64, limit: usize) -> Batch {
        let first = self.next - self.events.len() as u64;
        let from = cursor.clamp(first, self.next);
        Batch {
            events: self
                .events
                .range((from - first) as usize..)
                .take(limit)
                .cloned()
                .collect(),
            next: self.next.min(from.saturating_add(limit as u64)),
            skipped: first.saturating_sub(cursor),
            status: self.status.clone(),
            rx: self.rx,
            tx: self.tx,
        }
    }
}
pub struct Batch {
    pub events: Vec<Event>,
    pub next: u64,
    pub skipped: u64,
    pub status: Status,
    pub rx: u64,
    pub tx: u64,
}
type Shared = Arc<Mutex<Log>>;
pub fn encode(text: &str, hex: bool, ending: &str) -> Result<Vec<u8>, String> {
    let mut data = if hex {
        let compact: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
        if !compact.len().is_multiple_of(2) || !compact.iter().all(u8::is_ascii_hexdigit) {
            return Err("HEX 需要成对的十六进制数字，例如 41 54".into());
        }
        compact
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect()
    } else {
        text.as_bytes().to_vec()
    };
    data.extend_from_slice(ending.as_bytes());
    Ok(data)
}
#[cfg(test)]
mod stress_tests;
#[cfg(test)]
mod tests;
