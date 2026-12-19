//! Byte addresses refer to raw capture events, independent of display grouping or encoding.
pub mod ansi;
pub mod device;
pub mod highlight;
pub mod stream;
use rustcom_core::{Direction, Event};
use std::{collections::VecDeque, time::Duration};

pub const MAX_BOOKMARKS: usize = 128;
pub const MAX_BOOKMARK_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BytePosition {
    pub seq: u64,
    pub offset: usize,
}

/// Nonempty [start, end) in a single direction. End belongs to the last
/// included event, so its offset can equal that event's byte length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteRange {
    pub capture: u64,
    pub start: BytePosition,
    pub end: BytePosition,
}

fn event_index(events: &VecDeque<Event>, seq: u64) -> Result<usize, String> {
    events
        .binary_search_by_key(&seq, |e| e.seq)
        .map_err(|_| "原始事件已过期或不存在".into())
}

/// Visit consecutive events from the given anchor, rejecting gaps even in the skipped prefix.
fn contiguous(events: &VecDeque<Event>, index: usize) -> impl Iterator<Item = &Event> {
    let first = &events[index];
    events
        .range(index..)
        .enumerate()
        .take_while(move |(i, e)| {
            first.seq.checked_add(*i as u64) == Some(e.seq) && first.dir == e.dir
        })
        .map(|(_, e)| e)
}

impl ByteRange {
    /// Translate a block-relative selection to stable event-local endpoints.
    pub fn from_block(
        capture: u64,
        events: &VecDeque<Event>,
        seq: u64,
        mut offset: usize,
        mut len: usize,
    ) -> Result<Self, String> {
        if len == 0 {
            return Err("请选择至少一个字节".into());
        }
        let mut start = None;
        for event in contiguous(events, event_index(events, seq)?) {
            if offset >= event.bytes.len() {
                offset -= event.bytes.len();
                continue;
            }
            let seq = event.seq;
            let first = *start.get_or_insert(BytePosition { seq, offset });
            let available = event.bytes.len() - offset;
            if len <= available {
                return Ok(Self {
                    capture,
                    start: first,
                    end: BytePosition {
                        seq,
                        offset: offset + len,
                    },
                });
            }
            len -= available;
            offset = 0;
        }
        Err("字节范围越界、事件不连续或收发方向变化".into())
    }

    /// Validate both endpoints and every intervening event against the current capture.
    pub fn validate(&self, capture: u64, events: &VecDeque<Event>) -> Result<(), String> {
        if capture != self.capture || self.start >= self.end || self.end.offset == 0 {
            return Err("采集标识或字节范围无效".into());
        }
        let index = event_index(events, self.start.seq)?;
        if self.start.offset >= events[index].bytes.len() {
            return Err("起始偏移越界".into());
        }
        for event in contiguous(events, index) {
            if event.seq == self.end.seq {
                return if self.end.offset <= event.bytes.len() {
                    Ok(())
                } else {
                    Err("结束偏移越界".into())
                };
            }
        }
        Err("事件缺失或收发方向变化".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationKind {
    Frame,
    Field,
    Warning,
    Error,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub range: ByteRange,
    pub kind: AnnotationKind,
    pub label: String,
}

impl Annotation {
    pub fn validate(&self, capture: u64, events: &VecDeque<Event>) -> Result<(), String> {
        if self.label.trim().is_empty() {
            return Err("标注名称不能为空".into());
        }
        self.range.validate(capture, events)
    }
}

#[derive(Clone, Debug)]
pub struct Bookmark {
    pub id: u64,
    pub capture: u64,
    pub seq: u64,
    pub offset: usize,
    pub end: BytePosition,
    pub port: String,
    pub bytes: Vec<u8>,
    pub elapsed: Duration,
    pub dir: Direction,
    pub note: String,
}

#[derive(Default)]
pub struct Bookmarks {
    last_id: u64,
    entries: VecDeque<Bookmark>,
}

impl Bookmarks {
    /// Copy only the selected bytes. Failed selections never evict an existing bookmark.
    pub fn add(
        &mut self,
        capture: u64,
        port: &str,
        events: &VecDeque<Event>,
        seq: u64,
        offset: usize,
        len: usize,
    ) -> Result<u64, String> {
        if len > MAX_BOOKMARK_BYTES {
            return Err("书签最多保存 16 KiB 原始数据".into());
        }
        let range = ByteRange::from_block(capture, events, seq, offset, len)?;
        let BytePosition { seq, offset } = range.start;
        let index = event_index(events, seq)?;
        let first = &events[index];
        let mut bytes = Vec::with_capacity(len);
        for event in events.range(index..) {
            let from = if event.seq == seq { offset } else { 0 };
            let chunk = &event.bytes[from..];
            bytes.extend_from_slice(&chunk[..chunk.len().min(len - bytes.len())]);
            if bytes.len() == len {
                break;
            }
        }
        let id = self.last_id.checked_add(1).ok_or("书签编号已耗尽")?;
        self.last_id = id;
        if self.entries.len() == MAX_BOOKMARKS {
            self.entries.pop_back();
        }
        self.entries.push_front(Bookmark {
            id,
            capture,
            seq,
            offset,
            end: range.end,
            port: port.into(),
            bytes,
            elapsed: first.elapsed,
            dir: first.dir,
            note: String::new(),
        });
        Ok(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Bookmark> {
        self.entries.iter()
    }

    pub fn remove(&mut self, id: u64) {
        self.entries.retain(|entry| entry.id != id);
    }

    pub fn set_note(&mut self, id: u64, note: String) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.note = note;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rx(seq: u64, bytes: &[u8]) -> Event {
        Event::recorded(seq, Duration::from_millis(seq), Direction::Rx, bytes)
    }

    #[test]
    fn snapshot_resolves_offset_and_survives_eviction() {
        let mut events =
            VecDeque::from([rx(5, b"ab"), rx(6, b""), rx(7, b"xyz"), rx(8, b"\0\xff!")]);
        let mut marks = Bookmarks::default();
        let id = marks.add(42, "COM3", &events, 5, 3, 4).unwrap();
        events.clear();
        marks.set_note(id, "test".into());
        let mark = marks.iter().next().unwrap();
        assert_eq!((mark.capture, mark.seq, mark.offset), (42, 7, 1));
        assert_eq!(mark.elapsed, Duration::from_millis(7));
        assert_eq!(mark.end, BytePosition { seq: 8, offset: 2 });
        assert_eq!(mark.bytes, b"yz\0\xff");
        assert_eq!(mark.note, "test");
        marks.remove(id);
        assert!(marks.iter().next().is_none());
    }

    #[test]
    fn validate_annotation_against_source() {
        let mut events = VecDeque::from([rx(1, b"a"), rx(2, b"bc")]);
        let mut annotation = Annotation {
            range: ByteRange::from_block(3, &events, 1, 0, 3).unwrap(),
            kind: AnnotationKind::Frame,
            label: "frame".into(),
        };
        assert!(annotation.validate(3, &events).is_ok());
        assert!(annotation.validate(4, &events).is_err());
        annotation.label.clear();
        assert!(annotation.validate(3, &events).is_err());
        annotation.label.push('x');
        annotation.range.end.offset = 3;
        assert!(annotation.validate(3, &events).is_err());
        annotation.range.end.offset = 2;
        events[1].dir = Direction::Tx;
        assert!(annotation.validate(3, &events).is_err());
        assert!(ByteRange::from_block(3, &events, 1, 1, 1).is_err());
    }

    #[test]
    fn exact_boundary_and_missing_data() {
        let events = VecDeque::from([rx(1, b"a"), rx(3, b"bc")]);
        let range = ByteRange::from_block(1, &events, 1, 0, 1).unwrap();
        assert_eq!(range.end, BytePosition { seq: 1, offset: 1 });
        for (seq, offset, len) in [
            (1, 0, 2),
            (2, 0, 1),
            (3, 0, 0),
            (3, usize::MAX, 1),
            (3, 1, usize::MAX),
        ] {
            assert!(ByteRange::from_block(1, &events, seq, offset, len).is_err());
        }
    }

    #[test]
    fn byte_and_entry_limits_are_atomic() {
        let events = VecDeque::from([rx(0, &vec![0; MAX_BOOKMARK_BYTES + 1])]);
        let mut marks = Bookmarks::default();
        let oldest = marks
            .add(1, "p", &events, 0, 0, MAX_BOOKMARK_BYTES)
            .unwrap();
        for _ in 1..MAX_BOOKMARKS {
            marks.add(1, "p", &events, 0, 0, 1).unwrap();
        }
        assert!(
            marks
                .add(1, "p", &events, 0, 0, MAX_BOOKMARK_BYTES + 1)
                .is_err()
        );
        assert_eq!(marks.iter().last().unwrap().id, oldest);
        let newest = marks.add(1, "p", &events, 0, 0, 1).unwrap();
        assert_eq!(marks.iter().next().unwrap().id, newest);
        assert_eq!(marks.iter().count(), MAX_BOOKMARKS);
        assert!(marks.iter().all(|entry| entry.id != oldest));
    }
}
