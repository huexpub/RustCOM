use super::{Direction, Event, LIMIT};
use std::{collections::VecDeque, time::Duration};

/// Safety limits only. Normal grouping is controlled by the receive idle time.
const MAX_BLOCK_BYTES: usize = 16 * 1024;
const MAX_BLOCK_READS: usize = 256;
/// The UI may collapse very long blocks visually; raw bytes are never discarded.
pub const MAX_VISIBLE_LINES: usize = 128;

/// One display record: a contiguous receive burst bounded by the idle timeout.
/// CR/LF bytes are never used to split records; they only format text inside
/// a record so logger suffixes such as `\r\r\n` cannot create phantom records.
#[derive(Clone, Debug)]
pub struct Block {
    pub seq: u64,
    pub elapsed: Duration,
    /// Wall-clock timestamp of the first read in this block.
    pub timestamp: std::time::SystemTime,
    pub dir: Direction,
    pub bytes: std::sync::Arc<[u8]>,
    pub text: String,
    pub after_reconnect: bool,
    reads: usize,
}

impl Block {
    pub fn last_seq(&self) -> u64 {
        self.seq + (self.reads - 1) as u64
    }
    /// Whether this display block covers the given raw event number.
    pub fn contains_seq(&self, seq: u64) -> bool {
        seq >= self.seq && seq <= self.last_seq()
    }
    /// Number of raw reads coalesced into this block.
    pub fn reads(&self) -> usize {
        self.reads
    }
    pub fn raw_lines(&self) -> impl Iterator<Item = &[u8]> {
        raw_lines(&self.bytes)
    }

    pub fn line_count(&self) -> usize {
        if self.text.is_empty() {
            1
        } else {
            self.text.split('\n').count()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushResult {
    /// An empty read changed nothing.
    Unchanged,
    /// Bytes extended the most recent RX block (still bounded by the idle gap).
    Joined,
    /// A new record was appended; slice `old_len..old_len` to insert it in a UI list.
    Appended,
    /// A new record was appended and the oldest record was evicted.
    Evicted,
}

/// Time-based segmentation of raw events. Consecutive RX events form one block
/// while the estimated line-idle gap stays below `idle_ms`. An event carries the
/// wire time of one character so the transfer time of the newly received chunk is
/// discounted: USB-UART bridges such as CH340/CH343 deliver 32-byte packets, and
/// a 32-byte packet at 9600 baud takes ~33 ms on the wire. Comparing raw read
/// completion timestamps alone would mistake that transfer time for idle time.
/// TX events are explicit operations and each becomes its own record.
#[derive(Default)]
pub struct TextBlocks {
    blocks: VecDeque<Block>,
    last: Option<(u64, Duration, Direction)>,
}

impl TextBlocks {
    pub fn blocks(&self) -> &VecDeque<Block> {
        &self.blocks
    }

    pub fn push(&mut self, event: &Event, idle_ms: u64) -> PushResult {
        let previous = self.last.replace((event.seq, event.elapsed, event.dir));
        if event.bytes.is_empty() {
            return PushResult::Unchanged;
        }
        let join = !event.after_reconnect
            && previous.is_some_and(|(seq, at, dir)| {
                event.dir == Direction::Rx
                    && dir == Direction::Rx
                    && seq + 1 == event.seq
                    && idle_ms != 0
                    && {
                        // Time spent receiving this chunk on the UART line is not idle.
                        let wire = Duration::from_micros(
                            u64::from(event.char_us()) * event.bytes.len() as u64,
                        );
                        event.elapsed.saturating_sub(at)
                            < Duration::from_millis(idle_ms).saturating_add(wire)
                    }
            });
        if join
            && let Some(last) = self.blocks.back_mut()
            && last.dir == Direction::Rx
            && last.reads < MAX_BLOCK_READS
            && last.bytes.len() + event.bytes.len() <= MAX_BLOCK_BYTES
        {
            let mut bytes = Vec::with_capacity(last.bytes.len() + event.bytes.len());
            bytes.extend_from_slice(&last.bytes);
            bytes.extend_from_slice(&event.bytes);
            last.bytes = bytes.into();
            last.text = normalize_text(&last.bytes);
            last.reads += 1;
            return PushResult::Joined;
        }
        self.blocks.push_back(Block {
            seq: event.seq,
            elapsed: event.elapsed,
            timestamp: event.timestamp,
            dir: event.dir,
            bytes: event.bytes.clone(),
            text: normalize_text(&event.bytes),
            after_reconnect: event.after_reconnect,
            reads: 1,
        });
        if self.blocks.len() > LIMIT {
            self.blocks.pop_front();
            PushResult::Evicted
        } else {
            PushResult::Appended
        }
    }
}

/// Keep the exact terminator with each displayed line, including repeated CRs.
pub fn raw_lines(mut rest: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut end = rest
            .iter()
            .position(|b| matches!(b, b'\r' | b'\n'))
            .unwrap_or(rest.len());
        while rest.get(end) == Some(&b'\r') {
            end += 1;
        }
        if rest.get(end) == Some(&b'\n') {
            end += 1;
        }
        let (line, tail) = rest.split_at(end);
        rest = tail;
        Some(line)
    })
}

fn normalize_text(bytes: &[u8]) -> String {
    let mut cleaned = Vec::with_capacity(bytes.len());
    for (i, line) in raw_lines(bytes).enumerate() {
        if i != 0 {
            cleaned.push(b'\n');
        }
        let end = line
            .iter()
            .rposition(|b| !matches!(b, b'\r' | b'\n'))
            .map_or(0, |i| i + 1);
        cleaned.extend_from_slice(&line[..end]);
    }
    String::from_utf8_lossy(&cleaned).replace('\0', "␀")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Log;

    fn blocks(samples: &[(u64, &[u8])], idle: u64) -> Vec<Block> {
        let mut log = Log::new();
        let mut text = TextBlocks::default();
        for &(ms, bytes) in samples {
            log.push(Direction::Rx, bytes);
            let event = log.events.back_mut().unwrap();
            event.elapsed = Duration::from_millis(ms);
            text.push(event, idle);
        }
        text.blocks.into_iter().collect()
    }

    #[test]
    fn displayed_lines_preserve_original_bytes() {
        let data = b"\xff\0\r\r\n\nabc\rxyz\n";
        let result = blocks(&[(0, data)], 50);
        let lines = result[0].raw_lines().collect::<Vec<_>>();
        assert_eq!(lines, [&b"\xff\0\r\r\n"[..], b"\n", b"abc\r", b"xyz\n"]);
        assert_eq!(lines.concat(), data);
        assert_eq!(lines.len(), result[0].line_count());
    }

    #[test]
    fn idle_time_is_the_primary_boundary() {
        let chunks: &[(u64, &[u8])] = &[(0, b"a"), (40, b"b"), (80, b"c"), (130, b"d")];
        let result = blocks(chunks, 50);
        assert_eq!(result.len(), 2);
        assert_eq!(&*result[0].bytes, b"abc");
        assert_eq!(result[0].text, "abc");
        assert_eq!(&*result[1].bytes, b"d");
        assert_eq!(blocks(chunks, 0).len(), 4);
        assert_eq!(blocks(chunks, 100).len(), 1);
    }

    #[test]
    fn rx_usb_split_within_idle_merges_into_one_block() {
        let mut first = vec![0xFE, 0xA5];
        first.extend((0..30).map(|i| i as u8));
        assert_eq!(first.len(), 32);
        let second = [0xE2, 0xB5];
        let mut expected = first.clone();
        expected.extend_from_slice(&second);
        let result = blocks(&[(0, &first), (11, &second)], 20);
        assert_eq!(result.len(), 1);
        assert_eq!(&*result[0].bytes, expected.as_slice());
        assert_eq!(result[0].reads(), 2);
        assert_eq!(result[0].last_seq(), 1);
        assert!(result[0].contains_seq(0));
        assert!(result[0].contains_seq(1));
        assert_eq!(blocks(&[(0, &first), (11, &second)], 50).len(), 1);
        assert_eq!(blocks(&[(0, &first), (11, &second)], 10).len(), 2);
    }

    #[test]
    fn newlines_do_not_split_records_or_duplicate_logger_line_breaks() {
        let result = blocks(
            &[
                (0, b"[I]: header\r\r\n[I]: body\r\r\n"),
                (15, b"tail\r\r\n"),
            ],
            50,
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "[I]: header\n[I]: body\ntail");
        assert_eq!(
            &*result[0].bytes,
            b"[I]: header\r\r\n[I]: body\r\r\ntail\r\r\n"
        );
    }

    #[test]
    fn crlf_across_reads_has_one_line_break_inside_same_time_block() {
        let result = blocks(&[(0, b"one\r"), (5, b"\r\n"), (10, b"\ntwo\r\n")], 50);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "one\n\ntwo");
    }

    #[test]
    fn real_blank_lines_and_independent_lf_are_preserved() {
        let result = blocks(&[(0, b"A\r\r\n\r\nB\n\nC\r\rD")], 50);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "A\n\nB\n\nC\nD");
        assert_eq!(result[0].line_count(), 6);
    }

    #[test]
    fn trailing_newlines_do_not_create_a_phantom_record_and_keep_real_blank_lines() {
        let result = blocks(&[(0, b"line\r\r\n")], 50);
        assert_eq!(result[0].text, "line");
        assert_eq!(result[0].line_count(), 1);
        let with_blank = blocks(&[(0, b"line\r\r\n\r\n")], 50);
        assert_eq!(with_blank.len(), 1);
        assert_eq!(with_blank[0].text, "line\n");
        assert_eq!(with_blank[0].line_count(), 2);
    }

    #[test]
    fn send_events_are_separate_records_and_directions_change_block() {
        let mut log = Log::new();
        let mut text = TextBlocks::default();
        log.push(Direction::Rx, b"rx1\r\n");
        text.push(log.events.back().unwrap(), 50);
        log.push(Direction::Tx, b"AT\r\n");
        text.push(log.events.back().unwrap(), 50);
        log.push(Direction::Rx, b"rx2\r\n");
        text.push(log.events.back().unwrap(), 50);
        assert_eq!(text.blocks.len(), 3);
        assert_eq!(text.blocks[0].text, "rx1");
        assert_eq!(text.blocks[1].text, "AT");
        assert_eq!(text.blocks[2].text, "rx2");
    }

    #[test]
    fn text_decodes_utf8_split_across_reads_in_one_time_block() {
        let first = &"中".as_bytes()[..2];
        let second = &"中".as_bytes()[2..];
        let result = blocks(&[(0, first), (10, second)], 50);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "中");
    }

    fn chunks_with_char_us(samples: &[(u64, u64, &[u8], u32)], idle: u64) -> Vec<Block> {
        let mut text = TextBlocks::default();
        for &(seq, ms, bytes, char_us) in samples {
            let event = Event::recorded(seq, Duration::from_millis(ms), Direction::Rx, bytes)
                .with_char_us(char_us);
            text.push(&event, idle);
        }
        text.blocks.into_iter().collect()
    }

    #[test]
    fn usb_packet_transfer_time_does_not_count_as_line_idle() {
        // 9600 8N1 takes 1042 us per character. An 80-byte reply delivered as
        // 32 + 32 + 16 byte USB packets completes ~23 ms and ~10 ms apart.
        let first = [0xFE; 32];
        let second = [0xA5; 32];
        let third = [0xB5; 16];
        let events = [
            (0, 0, &first[..], 1042),
            (1, 23, &second[..], 1042),
            (2, 33, &third[..], 1042),
        ];
        let joined = chunks_with_char_us(&events, 20);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].bytes.len(), 80);
        assert_eq!(joined[0].reads(), 3);

        // Without recorded line timing the old completion-gap rule splits.
        let legacy: Vec<_> = events
            .iter()
            .map(|&(seq, ms, bytes, _)| (seq, ms, bytes, 0))
            .collect();
        assert_eq!(chunks_with_char_us(&legacy, 20).len(), 2);
    }

    #[test]
    fn wire_time_only_discounts_the_new_chunk_and_keeps_real_idle_gaps() {
        let head = [0xFE; 32];
        let tail = [0xB5; 2];
        // 34-byte frame split as 32 bytes + 2 bytes, 11 ms apart at 9600 8N1.
        assert_eq!(
            chunks_with_char_us(&[(0, 0, &head[..], 1042), (1, 11, &tail[..], 1042)], 10).len(),
            1
        );
        // A real idle gap beyond 20 ms + 32 chars * 1042 us (~53.3 ms) starts a new block.
        assert_eq!(
            chunks_with_char_us(
                &[(0, 0, &head[..], 1042), (1, 54, &head[..], 1042)],
                20
            )
            .len(),
            2
        );
        // Unknown timing falls back to the plain idle threshold.
        assert_eq!(
            chunks_with_char_us(&[(0, 0, &head[..], 0), (1, 21, &tail[..], 0)], 20).len(),
            2
        );
        // With 2-byte wire time (~2.1 ms), the same 21 ms gap stays within threshold.
        assert_eq!(
            chunks_with_char_us(&[(0, 0, &head[..], 1042), (1, 21, &tail[..], 1042)], 20).len(),
            1
        );
        // Idle disabled keeps raw read boundaries.
        assert_eq!(
            chunks_with_char_us(&[(0, 0, &head[..], 1042), (1, 1, &tail[..], 1042)], 0).len(),
            2
        );
    }

    #[test]
    fn safety_limits_split_without_losing_bytes() {
        let data = vec![65; 20_000];
        let sessions: Vec<(u64, &[u8])> = data.chunks(4096).map(|c| (0, c)).collect();
        let result = blocks(&sessions, 50);
        assert_eq!(result.len(), 2);
        let joined: Vec<u8> = result
            .iter()
            .flat_map(|b| b.bytes.iter().copied())
            .collect();
        assert_eq!(joined, data);
        let mut log = Log::new();
        let mut text = TextBlocks::default();
        for _ in 0..300 {
            log.push(Direction::Rx, b"x");
            text.push(log.events.back().unwrap(), 1000);
        }
        assert_eq!(text.blocks.len(), 2);
        let total: usize = text.blocks.iter().map(|b| b.bytes.len()).sum();
        assert_eq!(total, 300);
    }

    #[test]
    fn blocks_keep_first_read_timestamp_when_joined_and_rebuilt_events_keep_their_own() {
        let first_time = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let later_time = first_time + Duration::from_millis(5);
        let mut text = TextBlocks::default();
        let first = Event::recorded(0, Duration::from_millis(10), Direction::Rx, b"a")
            .with_timestamp(first_time);
        let joined = Event::recorded(1, Duration::from_millis(15), Direction::Rx, b"b")
            .with_timestamp(later_time);
        assert_eq!(first.timestamp, first_time);
        assert_eq!(joined.timestamp, later_time);
        assert_eq!(text.push(&first, 100), PushResult::Appended);
        assert_eq!(text.push(&joined, 100), PushResult::Joined);
        assert_eq!(text.blocks()[0].timestamp, first_time);
        let replay = Event::recorded(2, Duration::ZERO, Direction::Tx, b"tx");
        assert_eq!(replay.timestamp, std::time::UNIX_EPOCH);
    }

    #[test]
    fn push_results_follow_append_join_evict_contract() {
        let mut log = Log::new();
        let mut text = TextBlocks::default();
        log.push(Direction::Rx, b"a");
        let mut event = log.events.back().unwrap().clone();
        assert_eq!(text.push(&event, 50), PushResult::Appended);
        event.seq += 1;
        event.elapsed = Duration::from_millis(10);
        assert_eq!(text.push(&event, 50), PushResult::Joined);
        let mut evicted = false;
        for _ in 0..LIMIT {
            log.push(Direction::Rx, b"z");
            event = log.events.back().unwrap().clone();
            evicted |= text.push(&event, 0) == PushResult::Evicted;
        }
        assert!(evicted);
        assert_eq!(text.blocks.len(), LIMIT);
        assert_eq!(text.blocks.front().unwrap().bytes.as_ref(), b"z");
        log.push(Direction::Rx, b"z");
        event = log.events.back().unwrap().clone();
        assert_eq!(text.push(&event, 0), PushResult::Evicted);
    }
}
