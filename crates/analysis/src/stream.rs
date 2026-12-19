//! Stream matching across display records. A joined tail replaces its previous snapshot.
use crate::{
    ansi::Decoder,
    highlight::{Engine, Span},
};
use rustcom_core::{Block, Direction, MAX_VISIBLE_LINES, raw_lines};
use std::{collections::BTreeMap, sync::Arc};

pub struct Record {
    pub seq: u64,
    last: u64,
    rx: bool,
    reset: bool,
    bytes: Arc<[u8]>,
}
impl From<&Block> for Record {
    fn from(b: &Block) -> Self {
        Self {
            seq: b.seq,
            last: b.last_seq(),
            rx: b.dir == Direction::Rx,
            reset: b.after_reconnect,
            bytes: b.bytes.clone(),
        }
    }
}
#[derive(Debug)]
pub struct Line {
    pub text: String,
    pub spans: Vec<Span>,
    pub hits: Vec<Hit>,
    pub limited: bool,
}
pub type Anchor = (u64, usize, usize);
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub anchor: Anchor,
    pub range: std::ops::Range<usize>,
}
impl Line {
    pub fn display_spans(&self, current: Option<Anchor>) -> std::borrow::Cow<'_, [Span]> {
        if self.hits.is_empty() {
            return std::borrow::Cow::Borrowed(&self.spans);
        }
        let mut spans = self.spans.clone();
        for h in &self.hits {
            let active = current == Some(h.anchor);
            spans.push(Span {
                range: h.range.clone(),
                style: crate::highlight::Style {
                    fg: Some(if active { 0x101821 } else { 0xfff2bf }),
                    bg: Some(if active { 0xffc953 } else { 0x654817 }),
                    bold: active,
                },
            });
        }
        std::borrow::Cow::Owned(crate::highlight::merge(spans))
    }
}
type Key = (u64, usize);
pub type Lines = BTreeMap<Key, Line>;
#[derive(Clone, Default)]
struct Pending {
    text: String,
    ansi: Vec<Span>,
    pieces: Vec<(Key, usize)>,
}
impl Pending {
    fn append(&mut self, (text, mut spans): (String, Vec<Span>)) {
        for span in &mut spans {
            span.range.start += self.text.len();
            span.range.end += self.text.len();
        }
        self.text.push_str(&text);
        self.ansi.extend(spans);
    }
    fn paint(&self, engine: &Engine, rx: bool, out: &mut Lines) {
        if self.pieces.is_empty() {
            return;
        }
        let runs = engine.apply(&self.text, rx, &self.ansi);
        let (matches, limited) = engine
            .search
            .as_ref()
            .map(|q| q.ranges(&self.text, rx))
            .unwrap_or_default();
        let mut start = 0;
        for &(key, end) in &self.pieces {
            let spans = runs[runs.partition_point(|s| s.range.end <= start)..]
                .iter()
                .take_while(|s| s.range.start < end)
                .filter(|_| end > start)
                .map(|s| Span {
                    range: s.range.start.saturating_sub(start)..s.range.end.min(end) - start,
                    style: s.style,
                })
                .collect();
            // The first visible byte owns a match. Later pieces share its anchor.
            let hits = matches
                .iter()
                .skip_while(|m| m.end <= start)
                .take_while(|m| m.start < end)
                .filter(|_| end > start)
                .map(|m| {
                    let owner = self.pieces.partition_point(|(_, stop)| *stop <= m.start);
                    let ((seq, line), _) = self.pieces[owner];
                    let offset = if owner == 0 {
                        0
                    } else {
                        self.pieces[owner - 1].1
                    };
                    Hit {
                        anchor: (seq, line, m.start - offset),
                        range: m.start.saturating_sub(start)..m.end.min(end) - start,
                    }
                })
                .collect();
            out.insert(
                key,
                Line {
                    text: self.text[start..end].to_owned(),
                    spans,
                    hits,
                    limited,
                },
            );
            start = end;
        }
    }
}
#[derive(Clone, Default)]
struct Channel {
    decoder: Decoder,
    pending: Pending,
}
#[derive(Clone, Default)]
struct State {
    channels: [Channel; 2],
    next: Option<u64>,
}
#[derive(Default)]
pub struct Stream {
    state: State,
    checkpoint: Option<(u64, State)>,
}
impl Stream {
    pub fn process(&mut self, records: &[Record], engine: &Engine, ansi: bool) -> Lines {
        let mut out = Lines::new();
        if let Some((seq, prior)) = self.checkpoint.take()
            && records.first().is_some_and(|r| r.seq == seq)
        {
            self.state = prior;
        }
        for (index, r) in records.iter().enumerate() {
            if index + 1 == records.len() {
                self.checkpoint = Some((r.seq, self.state.clone()));
            }
            if r.reset || self.state.next != Some(r.seq) {
                self.preview(engine, &mut out);
                self.state = State::default();
            }
            self.state.next = r.last.checked_add(1);
            let ch = &mut self.state.channels[r.rx as usize];
            for (i, raw) in raw_lines(&r.bytes).enumerate() {
                let len = raw
                    .iter()
                    .position(|b| matches!(b, b'\r' | b'\n'))
                    .unwrap_or(raw.len());
                let done = len != raw.len();
                let part = ch.decoder.feed(&raw[..len], ansi);
                if i >= MAX_VISIBLE_LINES {
                    if done {
                        ch.decoder.end_line();
                    }
                    continue;
                }
                let p = &mut ch.pending;
                if p.pieces.len() >= 128 || p.text.len() + part.0.len() > 16384 {
                    std::mem::take(p).paint(engine, r.rx, &mut out);
                }
                p.append(part);
                if done {
                    p.append(ch.decoder.end_line());
                }
                p.pieces.push(((r.seq, i), p.text.len()));
                if done {
                    std::mem::take(p).paint(engine, r.rx, &mut out);
                }
            }
        }
        self.preview(engine, &mut out);
        out
    }
    fn preview(&self, engine: &Engine, out: &mut Lines) {
        for (i, ch) in self.state.channels.iter().enumerate() {
            ch.pending.paint(engine, i == 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustcom_core::{Event, TextBlocks};
    fn record(seq: u64, bytes: &[u8]) -> Record {
        Record {
            seq,
            last: seq,
            bytes: bytes.into(),
            rx: true,
            reset: false,
        }
    }
    #[test]
    fn split_color_utf8_level_and_directions() {
        let e = Engine::compile(&Default::default()).unwrap();
        let mut s = Stream::default();
        s.process(&[record(1, b"\x1b[3")], &e, true);
        let mut tx = record(3, b"ok");
        tx.rx = false;
        let lines = s.process(
            &[
                record(2, b"1m\xe4"),
                tx,
                record(4, b"\xb8\xad ER"),
                record(5, b"ROR\r\r\n"),
            ],
            &e,
            true,
        );
        assert_eq!(lines[&(4, 0)].text, "中 ER");
        assert!(lines[&(3, 0)].spans.is_empty());
        assert_eq!(
            lines[&(4, 0)].spans.last().unwrap().style,
            lines[&(5, 0)].spans[0].style
        );
    }
    #[test]
    fn boundaries_and_esp() {
        let e = Engine::compile(&Default::default()).unwrap();
        let mut s = Stream::default();
        let mut reset = record(3, b"ok");
        reset.reset = true;
        let lines = s.process(
            &[
                record(1, b"\x1b[34mE (42) mq"),
                record(2, b"tt: x\n"),
                reset,
                record(4, b"\x1b[31mx"),
                record(6, b"ok"),
            ],
            &e,
            true,
        );
        assert!(lines[&(1, 0)].spans.len() >= 3);
        assert_eq!(
            lines[&(1, 0)].spans.last().unwrap().style,
            lines[&(2, 0)].spans[0].style
        );
        for seq in [3, 6] {
            assert!(lines[&(seq, 0)].spans.is_empty());
        }
    }
    #[test]
    fn every_fragment_width_matches_unsplit_visible_bytes_and_styles() {
        use crate::highlight::{Rule, Settings, Style};
        let sample = "\x1b[1;34mE (1300) mqtt: 中文 timeout\x1b[0m\r\r\nWARN ok\n".as_bytes();
        let engine = Engine::compile(&Settings {
            rules: vec![Rule {
                pattern: "文 timeout".into(),
                bg: Some(0x315131),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
        let render = |width| {
            let mut stream = Stream::default();
            let mut cache = Lines::new();
            for (seq, bytes) in sample.chunks(width).enumerate() {
                cache.extend(stream.process(&[record(seq as u64, bytes)], &engine, true));
            }
            let mut output = Vec::new();
            for line in cache.values() {
                let mut styles = vec![Style::default(); line.text.len()];
                for span in &line.spans {
                    styles[span.range.clone()].fill(span.style);
                }
                output.extend(line.text.bytes().zip(styles));
            }
            output
        };
        let expected = render(sample.len());
        for width in 1..sample.len() {
            assert_eq!(render(width), expected, "width {width}");
        }
    }

    #[test]
    fn replay_full_log_in_batches() {
        let engine = Engine::compile(&Default::default()).unwrap();
        let mut stream = Stream::default();
        let mut count = 0;
        for batch in 0..16 {
            let records: Vec<_> = (0..512)
                .map(|i| {
                    record(
                        batch * 512 + i,
                        b"\x1b[31mE (1300) mqtt: timeout\x1b[0m\r\n",
                    )
                })
                .collect();
            let lines = stream.process(&records, &engine, true);
            count += lines.len();
            assert!(
                lines
                    .values()
                    .all(|l| l.text == "E (1300) mqtt: timeout" && l.spans.len() >= 3)
            );
        }
        assert_eq!(count, 8192);
    }

    #[test]
    fn joined_tail_replays_once() {
        let mut blocks = TextBlocks::default();
        let mut s = Stream::default();
        let e = Engine::compile(&Default::default()).unwrap();
        for (seq, bytes) in [(1, &b"\x1b[32mER"[..]), (2, b"ROR\r\r\n")] {
            blocks.push(
                &Event::recorded(seq, Default::default(), Direction::Rx, bytes),
                10,
            );
            let b = &blocks.blocks()[0];
            let lines = s.process(&[b.into()], &e, true);
            if seq == 2 {
                assert_eq!(lines[&(1, 0)].text, "ERROR");
                assert_eq!(&*b.bytes, b"\x1b[32mERROR\r\r\n");
            }
        }
    }

    #[test]
    fn search_owns_split_match_once_and_keeps_ansi() {
        use crate::highlight::Search;
        let mut engine = Engine::compile(&Default::default()).unwrap();
        engine.set_search(Some(
            Search::compile("中timeout", false, true, Some(true)).unwrap(),
        ));
        let mut stream = Stream::default();
        let partial = stream.process(&[record(1, "x\x1b[32m中Ti".as_bytes())], &engine, true);
        assert!(partial[&(1, 0)].hits.is_empty());
        let mut tx = record(2, "中timeout\n".as_bytes());
        tx.rx = false;
        let mut lines = stream.process(&[tx, record(3, b"meout\n")], &engine, true);
        assert!(lines[&(2, 0)].hits.is_empty());
        let anchor = (1, 0, 1);
        for key in [(1, 0), (3, 0)] {
            let l = lines.remove(&key).unwrap();
            assert_eq!(l.hits.len(), 1);
            assert_eq!(l.hits[0].anchor, anchor);
            assert!(l.text.get(l.hits[0].range.clone()).is_some());
            assert_ne!(l.display_spans(None), l.display_spans(Some(anchor)));
            assert!(l.spans.iter().all(|s| s.style.bg.is_none()));
        }
    }
    #[test]
    fn search_bounds_gaps_and_replacements() {
        use crate::highlight::Search;
        assert!(Search::compile("(", true, false, None).is_err());
        assert!(Search::compile(&"a".repeat(513), false, false, None).is_err());
        let mut engine = Engine::compile(&Default::default()).unwrap();
        engine.set_search(Some(Search::compile("abc|x", true, false, None).unwrap()));
        let mut stream = Stream::default();
        let lines = stream.process(&[record(1, b"ab"), record(3, b"c\nABC\nx")], &engine, true);
        assert!(lines[&(1, 0)].hits.is_empty());
        assert!(lines[&(3, 1)].hits.is_empty());
        assert_eq!(lines[&(3, 2)].hits[0].anchor, (3, 2, 0));
        let lines = stream.process(&[record(3, &[b'x'; 256])], &engine, true);
        assert_eq!(lines[&(3, 0)].hits.len(), 128);
        assert!(lines[&(3, 0)].limited);
    }
}
