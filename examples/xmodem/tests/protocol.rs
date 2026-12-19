mod common;

use common::TempDir;
use rustcom_xmodem::args::{parse_fields, required};
use rustcom_xmodem::files::{
    MAX_FILENAME_BYTES, MAX_PATH_BYTES, prepare_receive_target, read_send_file, save_new_file,
    validate_filename,
};
use rustcom_xmodem::protocol::{
    ACK, BLOCK_DATA, CAN, CANCEL, CRC_REQUEST, EOT, FRAME_LEN, Failure, FrameError, Link,
    MAX_FILE_SIZE, MAX_RETRIES, NAK, READ_TIMEOUT_MS, SOH, STX, SendSummary, crc16_xmodem,
    decode_frame, encode_frame, receive, send,
};
use std::collections::VecDeque;
use std::fs;

#[test]
fn crc_known_vector_and_frame_layout() {
    assert_eq!(crc16_xmodem(b""), 0x0000);
    assert_eq!(crc16_xmodem(b"123456789"), 0x31C3);
    assert_eq!(crc16_xmodem(&[0x00, 0xFF, 0x1A]), 0xB084);

    let frame = encode_frame(9, b"ABC").unwrap();
    assert_eq!(frame.len(), FRAME_LEN);
    assert_eq!(frame[0], SOH);
    assert_eq!(frame[1], 9);
    assert_eq!(frame[2], !9);
    assert_eq!(&frame[3..6], b"ABC");
    assert!(frame[6..131].iter().all(|&byte| byte == 0x1A));
    let crc = crc16_xmodem(&frame[3..131]);
    assert_eq!(&frame[131..133], &crc.to_be_bytes());

    let decoded = decode_frame(&frame).unwrap();
    assert_eq!(decoded.block_number, 9);
    assert_eq!(&decoded.data[..3], b"ABC");

    assert!(matches!(
        encode_frame(1, &[0u8; BLOCK_DATA + 1]),
        Err(FrameError::Length(129))
    ));
    assert!(matches!(
        decode_frame(&frame[..132]),
        Err(FrameError::Length(132))
    ));
    let mut wrong_start = frame;
    wrong_start[0] = STX;
    assert_eq!(decode_frame(&wrong_start), Err(FrameError::Start(STX)));
    let mut wrong_complement = frame;
    wrong_complement[2] ^= 1;
    assert!(matches!(
        decode_frame(&wrong_complement),
        Err(FrameError::Complement { block: 9, .. })
    ));
    let mut corrupt_crc = frame;
    corrupt_crc[132] ^= 1;
    assert!(matches!(
        decode_frame(&corrupt_crc),
        Err(FrameError::Crc { declared, computed })
            if declared == crc ^ 1 && computed == crc
    ));
}

fn binary_payload(len: usize) -> Vec<u8> {
    let pattern = [
        0x00, 0xFF, 0x1A, 0x01, 0x7F, 0x80, b'C', 0xAA, 0x55, 0x1A, 0x00,
    ];
    let mut data = Vec::with_capacity(len);
    for index in 0..len {
        data.push(pattern[index % pattern.len()]);
    }
    if let Some(last) = data.last_mut() {
        *last = 0x42; // do not end in 0x1A (padding ambiguity)
    }
    assert!(data.contains(&0x00));
    assert!(data.contains(&0xFF));
    assert!(data.contains(&0x1A));
    assert_ne!(data.last().copied(), Some(0x1A));
    data
}

struct MockReceiver {
    outgoing: VecDeque<u8>,
    expected_seq: u8,
    received: Vec<u8>,
    blocks: u32,
    invalid_frames: u32,
    duplicate_frames: u32,
    wrong_sequences: u32,
    writes: Vec<Vec<u8>>,
    reads: Vec<(usize, u64)>,
    progress: Vec<(usize, Option<usize>)>,
    canceled: bool,
    cancel_writes: u32,
    eot_seen: u32,
    nak_once: Option<u8>,
    nak_once_used: bool,
    drop_ack_seq: Option<u8>,
    drop_ack_done: bool,
    drop_eot_ack_once: bool,
    drop_eot_done: bool,
    always_nak: bool,
    fail_read_at: Option<(usize, &'static str)>,
    fail_write_at: Option<(usize, &'static str)>,
    progress_error_at: Option<usize>,
    read_chunk: Option<usize>,
    read_count: usize,
    write_count: usize,
    protocol_mistakes: Vec<String>,
}

impl MockReceiver {
    fn new() -> Self {
        let mut outgoing = VecDeque::new();
        outgoing.push_back(CRC_REQUEST);
        Self {
            outgoing,
            expected_seq: 1,
            received: Vec::new(),
            blocks: 0,
            invalid_frames: 0,
            duplicate_frames: 0,
            wrong_sequences: 0,
            writes: Vec::new(),
            reads: Vec::new(),
            progress: Vec::new(),
            canceled: false,
            cancel_writes: 0,
            eot_seen: 0,
            nak_once: None,
            nak_once_used: false,
            drop_ack_seq: None,
            drop_ack_done: false,
            drop_eot_ack_once: false,
            drop_eot_done: false,
            always_nak: false,
            fail_read_at: None,
            fail_write_at: None,
            progress_error_at: None,
            read_chunk: None,
            read_count: 0,
            write_count: 0,
            protocol_mistakes: Vec::new(),
        }
    }

    fn trimmed_payload(&self) -> Vec<u8> {
        let mut data = self.received.clone();
        while data.last() == Some(&0x1A) {
            data.pop();
        }
        data
    }
}

impl Link for MockReceiver {
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.write_count += 1;
        self.writes.push(bytes.to_vec());
        if let Some((at, message)) = self.fail_write_at
            && at == self.write_count
        {
            return Err(message.to_string());
        }
        if bytes == CANCEL.as_slice() {
            self.canceled = true;
            self.cancel_writes += 1;
            return Ok(());
        }
        if bytes.len() == 1 && bytes[0] == EOT {
            self.eot_seen += 1;
            if self.drop_eot_ack_once && !self.drop_eot_done {
                self.drop_eot_done = true;
            } else {
                self.outgoing.push_back(ACK);
            }
            return Ok(());
        }
        if bytes.len() == FRAME_LEN && bytes[0] == SOH {
            match decode_frame(bytes) {
                Ok(frame) => {
                    if self.always_nak {
                        self.outgoing.push_back(NAK);
                    } else if frame.block_number == self.expected_seq {
                        if self.nak_once == Some(frame.block_number) && !self.nak_once_used {
                            self.nak_once_used = true;
                            self.outgoing.push_back(NAK);
                        } else {
                            self.received.extend_from_slice(&frame.data);
                            self.blocks += 1;
                            self.expected_seq = self.expected_seq.wrapping_add(1);
                            if self.drop_ack_seq == Some(frame.block_number) && !self.drop_ack_done
                            {
                                self.drop_ack_done = true;
                            } else {
                                self.outgoing.push_back(ACK);
                            }
                        }
                    } else if self.blocks > 0
                        && frame.block_number == self.expected_seq.wrapping_sub(1)
                    {
                        self.duplicate_frames += 1;
                        self.outgoing.push_back(ACK);
                    } else {
                        self.wrong_sequences += 1;
                        self.outgoing.push_back(NAK);
                    }
                }
                Err(_) => {
                    self.invalid_frames += 1;
                    self.outgoing.push_back(NAK);
                }
            }
            return Ok(());
        }
        self.protocol_mistakes
            .push(format!("unexpected plugin write: {}", hex::encode(bytes)));
        Ok(())
    }

    fn read(&mut self, max_bytes: usize, timeout_ms: u64) -> Result<Option<Vec<u8>>, String> {
        assert!(
            (1..=BLOCK_DATA * 32).contains(&max_bytes),
            "invalid read bound {max_bytes}"
        );
        self.read_count += 1;
        self.reads.push((max_bytes, timeout_ms));
        if let Some((at, message)) = self.fail_read_at
            && at == self.read_count
        {
            return Err(message.to_string());
        }
        if self.outgoing.is_empty() {
            return Ok(None);
        }
        let take = self
            .read_chunk
            .unwrap_or(max_bytes)
            .min(max_bytes)
            .min(self.outgoing.len());
        let bytes: Vec<u8> = self.outgoing.drain(..take).collect();
        Ok(Some(bytes))
    }

    fn progress(&mut self, done_blocks: usize, total: Option<usize>) -> Result<(), String> {
        self.progress.push((done_blocks, total));
        if self.progress_error_at == Some(self.progress.len()) {
            return Err("view failed".into());
        }
        Ok(())
    }
}

struct MockSender {
    payload: Vec<u8>,
    total_blocks: usize,
    next_index: usize,
    pending: Vec<u8>,
    started: bool,
    ignore_starts: bool,
    read_chunk: Option<usize>,
    reads: Vec<(usize, u64)>,
    writes: Vec<Vec<u8>>,
    read_count: usize,
    write_count: usize,
    fail_read_at: Option<(usize, &'static str)>,
    fail_write_at: Option<(usize, &'static str)>,
    corrupt_once: Option<usize>,
    corrupt_used: bool,
    duplicate_after_ack: Option<usize>,
    duplicate_done: bool,
    stall_once: Option<(usize, usize)>,
    stall_done: bool,
    naks_received: u32,
    acks_received: u32,
    resends: u32,
    premature_acks: u32,
    canceled: bool,
    finished: bool,
    progress: Vec<(usize, Option<usize>)>,
    progress_error_at: Option<usize>,
    protocol_mistakes: Vec<String>,
}

impl MockSender {
    fn new(payload: Vec<u8>) -> Self {
        let total_blocks = payload.len().div_ceil(BLOCK_DATA);
        Self {
            payload,
            total_blocks,
            next_index: 0,
            pending: Vec::new(),
            started: false,
            ignore_starts: false,
            read_chunk: None,
            reads: Vec::new(),
            writes: Vec::new(),
            read_count: 0,
            write_count: 0,
            fail_read_at: None,
            fail_write_at: None,
            corrupt_once: None,
            corrupt_used: false,
            duplicate_after_ack: None,
            duplicate_done: false,
            stall_once: None,
            stall_done: false,
            naks_received: 0,
            acks_received: 0,
            resends: 0,
            premature_acks: 0,
            canceled: false,
            finished: false,
            progress: Vec::new(),
            progress_error_at: None,
            protocol_mistakes: Vec::new(),
        }
    }

    fn load_current(&mut self) {
        self.pending.clear();
        if self.next_index > self.total_blocks {
            return;
        }
        if self.next_index == self.total_blocks {
            self.pending.push(EOT);
            return;
        }
        let start = self.next_index * BLOCK_DATA;
        let end = (start + BLOCK_DATA).min(self.payload.len());
        let block_number = (self.next_index as u8).wrapping_add(1);
        let mut frame = encode_frame(block_number, &self.payload[start..end])
            .expect("encode mock sender frame")
            .to_vec();
        if self.corrupt_once == Some(self.next_index) && !self.corrupt_used {
            self.corrupt_used = true;
            frame[FRAME_LEN - 1] ^= 0xFF;
        }
        if let Some((index, bytes)) = self.stall_once
            && !self.stall_done
            && index == self.next_index
        {
            self.stall_done = true;
            frame.truncate(bytes);
        }
        self.pending = frame;
    }
}

impl Link for MockSender {
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.write_count += 1;
        self.writes.push(bytes.to_vec());
        if let Some((at, message)) = self.fail_write_at
            && at == self.write_count
        {
            return Err(message.to_string());
        }
        if bytes == CANCEL.as_slice() {
            self.canceled = true;
            self.pending.clear();
            return Ok(());
        }
        if bytes.len() == 1 && bytes[0] == CRC_REQUEST {
            if self.ignore_starts {
                return Ok(());
            }
            if !self.started {
                self.started = true;
                self.load_current();
            }
            return Ok(());
        }
        if bytes.len() == 1 && bytes[0] == ACK {
            self.acks_received += 1;
            if !self.started {
                self.protocol_mistakes.push("ACK before start".into());
                return Ok(());
            }
            if !self.pending.is_empty() {
                self.premature_acks += 1;
            }
            if self.next_index < self.total_blocks {
                if self.duplicate_after_ack == Some(self.next_index) && !self.duplicate_done {
                    self.duplicate_done = true;
                    self.load_current();
                } else {
                    self.next_index += 1;
                    self.load_current();
                }
            } else if self.next_index == self.total_blocks {
                self.finished = true;
                self.next_index += 1;
                self.pending.clear();
            } else {
                self.protocol_mistakes.push("extra ACK after EOT".into());
            }
            return Ok(());
        }
        if bytes.len() == 1 && bytes[0] == NAK {
            self.naks_received += 1;
            if self.started && self.next_index < self.total_blocks {
                self.resends += 1;
                self.load_current();
            } else {
                self.protocol_mistakes.push("unexpected NAK".into());
            }
            return Ok(());
        }
        self.protocol_mistakes
            .push(format!("unexpected plugin write: {}", hex::encode(bytes)));
        Ok(())
    }

    fn read(&mut self, max_bytes: usize, timeout_ms: u64) -> Result<Option<Vec<u8>>, String> {
        assert!(
            (1..=4096).contains(&max_bytes),
            "invalid read bound {max_bytes}"
        );
        self.read_count += 1;
        self.reads.push((max_bytes, timeout_ms));
        if let Some((at, message)) = self.fail_read_at
            && at == self.read_count
        {
            return Err(message.to_string());
        }
        if self.pending.is_empty() {
            return Ok(None);
        }
        let take = self
            .read_chunk
            .unwrap_or(max_bytes)
            .min(max_bytes)
            .min(self.pending.len());
        let bytes: Vec<u8> = self.pending.drain(..take).collect();
        Ok(Some(bytes))
    }

    fn progress(&mut self, done_blocks: usize, total: Option<usize>) -> Result<(), String> {
        self.progress.push((done_blocks, total));
        if self.progress_error_at == Some(self.progress.len()) {
            return Err("view failed".into());
        }
        Ok(())
    }
}

struct FaultLink {
    reads: VecDeque<Result<Option<Vec<u8>>, String>>,
    writes: Vec<Vec<u8>>,
    write_error: Option<String>,
    progress_error: Option<String>,
    progress: Vec<(usize, Option<usize>)>,
    read_count: usize,
    write_count: usize,
}

impl FaultLink {
    fn new(reads: Vec<Result<Option<Vec<u8>>, String>>) -> Self {
        Self {
            reads: reads.into(),
            writes: Vec::new(),
            write_error: None,
            progress_error: None,
            progress: Vec::new(),
            read_count: 0,
            write_count: 0,
        }
    }
}

impl Link for FaultLink {
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.write_count += 1;
        self.writes.push(bytes.to_vec());
        if let Some(message) = &self.write_error {
            return Err(message.clone());
        }
        Ok(())
    }

    fn read(&mut self, max_bytes: usize, _timeout_ms: u64) -> Result<Option<Vec<u8>>, String> {
        assert!((1..=4096).contains(&max_bytes));
        self.read_count += 1;
        if let Some(result) = self.reads.pop_front() {
            result
        } else {
            Ok(None)
        }
    }

    fn progress(&mut self, done_blocks: usize, total: Option<usize>) -> Result<(), String> {
        self.progress.push((done_blocks, total));
        if let Some(message) = &self.progress_error {
            return Err(message.clone());
        }
        Ok(())
    }
}

#[test]
fn sender_success_roundtrips_binary_payload_across_several_blocks() {
    let payload = binary_payload(500);
    let mut peer = MockReceiver::new();
    let summary = send(&mut peer, &payload).expect("send success");
    let blocks = payload.len().div_ceil(BLOCK_DATA);
    assert_eq!(
        summary,
        SendSummary {
            blocks: blocks as u32,
            bytes: payload.len(),
            retries: 0,
        }
    );
    assert_eq!(peer.trimmed_payload(), payload);
    assert_eq!(peer.received.len(), blocks * BLOCK_DATA);
    assert_eq!(peer.blocks, blocks as u32);
    assert!(!peer.canceled);
    assert!(peer.eot_seen == 1);
    assert!(peer.invalid_frames == 0 && peer.wrong_sequences == 0 && peer.duplicate_frames == 0);
    assert!(
        peer.protocol_mistakes.is_empty(),
        "{:?}",
        peer.protocol_mistakes
    );
    assert_eq!(
        peer.progress,
        (1..=blocks)
            .map(|done| (done, Some(blocks)))
            .collect::<Vec<_>>()
    );
    assert!(
        peer.reads
            .iter()
            .all(|&(max, timeout)| { max == 4096 && timeout == READ_TIMEOUT_MS })
    );
    // blocks frames + one EOT write.
    assert_eq!(peer.writes.len(), blocks + 1);
    for (index, frame) in peer.writes[..blocks].iter().enumerate() {
        assert_eq!(frame.len(), FRAME_LEN);
        let decoded = decode_frame(frame).unwrap();
        assert_eq!(decoded.block_number, (index + 1) as u8);
    }
    assert_eq!(peer.writes[blocks], [EOT]);
}

#[test]
fn sequence_numbers_wrap_after_255_in_both_directions() {
    let payload = binary_payload(256 * BLOCK_DATA + 50);
    let blocks = 257usize;

    let mut receiver_peer = MockReceiver::new();
    let sent = send(&mut receiver_peer, &payload).expect("wrap send");
    assert_eq!(sent.blocks, blocks as u32);
    assert_eq!(receiver_peer.trimmed_payload(), payload);
    // Frame 256 (1-based) carries block number 0 after 255.
    assert_eq!(receiver_peer.writes[255][1], 0);
    assert_eq!(receiver_peer.writes[256][1], 1);

    let mut sender_peer = MockSender::new(payload.clone());
    let received = receive(&mut sender_peer).expect("wrap receive");
    assert_eq!(received.blocks, blocks as u32);
    assert_eq!(received.data, payload);
    assert_eq!(
        received.padding_trimmed,
        blocks * BLOCK_DATA - payload.len()
    );
    assert!(sender_peer.finished);
    assert!(sender_peer.protocol_mistakes.is_empty());
}

#[test]
fn sender_retries_after_nak_and_dropped_ack() {
    // Rejected valid frame (NAK) then retransmitted.
    let payload = binary_payload(300);
    let mut peer = MockReceiver::new();
    peer.nak_once = Some(2);
    let summary = send(&mut peer, &payload).expect("send after NAK");
    assert_eq!(summary.retries, 1);
    assert_eq!(peer.trimmed_payload(), payload);
    assert_eq!(peer.blocks, 3);
    assert!(peer.duplicate_frames == 0);
    // Block #2 frame appears twice in the write log.
    let block_two_frames = peer
        .writes
        .iter()
        .filter(|bytes| bytes.len() == FRAME_LEN && bytes[1] == 2)
        .count();
    assert_eq!(block_two_frames, 2);

    // Receiver accepted the block but its ACK was dropped: sender times out,
    // retransmits, and the receiver ACKs the duplicate without appending it.
    let mut peer = MockReceiver::new();
    peer.drop_ack_seq = Some(2);
    let summary = send(&mut peer, &payload).expect("send after dropped ACK");
    assert_eq!(summary.retries, 1);
    assert_eq!(peer.trimmed_payload(), payload);
    assert_eq!(peer.blocks, 3);
    assert_eq!(peer.duplicate_frames, 1);
    assert!(peer.protocol_mistakes.is_empty());

    // Dropped EOT ACK is retried too.
    let mut peer = MockReceiver::new();
    peer.drop_eot_ack_once = true;
    let summary = send(&mut peer, &payload).expect("send after dropped EOT ACK");
    assert_eq!(summary.retries, 1);
    assert_eq!(peer.eot_seen, 2);
    assert_eq!(peer.trimmed_payload(), payload);
}

#[test]
fn sender_retry_exhaustion_and_timeout_emit_cancel_without_success() {
    let payload = binary_payload(300);
    let mut peer = MockReceiver::new();
    peer.always_nak = true;
    let failure = send(&mut peer, &payload).expect_err("NAK exhaustion must fail");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("重试")),
        "{failure}"
    );
    assert!(peer.canceled);
    assert_eq!(peer.cancel_writes, 1);
    assert_eq!(peer.writes.last(), Some(&CANCEL.to_vec()));
    assert_eq!(
        peer.writes
            .iter()
            .filter(|bytes| bytes.len() == FRAME_LEN)
            .count(),
        MAX_RETRIES as usize
    );
    assert!(peer.received.is_empty());
    assert!(peer.progress.is_empty());
    assert_eq!(peer.eot_seen, 0);

    // Handshake timeout: ten empty reads then CAN CAN.
    let mut link = FaultLink::new(Vec::new());
    let failure = send(&mut link, &payload).expect_err("handshake timeout must fail");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("等待接收端发送 C 超时")),
        "{failure}"
    );
    assert_eq!(link.read_count, MAX_RETRIES as usize);
    assert_eq!(link.writes, vec![CANCEL.to_vec()]);
    assert!(link.progress.is_empty());
}

#[test]
fn sender_handles_can_peer_cancel_disconnect_and_progress_failure() {
    // Peer sends CAN instead of ACK for the first block.
    let payload = binary_payload(200);
    let mut link = FaultLink::new(vec![Ok(Some(vec![CRC_REQUEST])), Ok(Some(vec![CAN]))]);
    let failure = send(&mut link, &payload).expect_err("peer CAN");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("CAN")),
        "{failure}"
    );
    assert_eq!(link.writes.len(), 1);
    assert!(link.progress.is_empty());

    // Disconnect/cancel propagates as a link failure before any frame.
    let mut link = FaultLink::new(vec![Err("host disconnected".into())]);
    let failure = send(&mut link, &payload).expect_err("disconnect");
    assert_eq!(failure, Failure::Link("host disconnected".into()));
    assert!(link.writes.is_empty());

    // Progress/view failure is a host-link failure after a block was accepted.
    let mut link = FaultLink::new(vec![Ok(Some(vec![CRC_REQUEST])), Ok(Some(vec![ACK]))]);
    link.progress_error = Some("view failed".into());
    let failure = send(&mut link, &payload).expect_err("progress failure");
    assert_eq!(failure, Failure::Link("view failed".into()));
    assert_eq!(link.writes.len(), 1);
    assert_eq!(link.progress.len(), 1);

    // If sending CAN itself fails, propagate a link failure rather than
    // pretending a protocol error was delivered.
    let mut link = FaultLink::new(Vec::new());
    link.write_error = Some("host closed".into());
    let failure = send(&mut link, &payload).expect_err("CAN write failure");
    assert!(
        matches!(failure, Failure::Link(ref message) if message.contains("发送 CAN 失败") && message.contains("host closed")),
        "{failure}"
    );
    assert_eq!(link.writes, vec![CANCEL.to_vec()]);
}

#[test]
fn receiver_success_roundtrips_binary_payload_with_chunked_reads() {
    let payload = binary_payload(500);
    let mut peer = MockSender::new(payload.clone());
    peer.read_chunk = Some(37);
    let summary = receive(&mut peer).expect("receive success");
    let blocks = payload.len().div_ceil(BLOCK_DATA);
    assert_eq!(summary.blocks, blocks as u32);
    assert_eq!(summary.raw_bytes, blocks * BLOCK_DATA);
    assert_eq!(summary.data, payload);
    assert_eq!(summary.padding_trimmed, blocks * BLOCK_DATA - payload.len());
    assert_eq!(summary.retries, 0);
    assert!(peer.finished);
    assert!(!peer.canceled);
    assert!(peer.naks_received == 0);
    assert!(peer.premature_acks == 0);
    assert!(
        peer.protocol_mistakes.is_empty(),
        "{:?}",
        peer.protocol_mistakes
    );
    assert_eq!(peer.acks_received, blocks as u32 + 1);
    assert_eq!(
        peer.progress,
        (1..=blocks).map(|done| (done, None)).collect::<Vec<_>>()
    );
    assert!(peer.read_chunk.is_some());
    assert!(
        peer.reads
            .iter()
            .all(|&(max, timeout)| { max == 4096 && timeout == READ_TIMEOUT_MS })
    );
    // Receiver writes C, one ACK per block, and an ACK for EOT.
    assert_eq!(peer.writes.len(), blocks + 2);
    assert_eq!(peer.writes[0], [CRC_REQUEST]);
    assert!(peer.writes[1..].iter().all(|bytes| bytes == &[ACK]));
}

#[test]
fn receiver_retries_corrupted_crc_and_handles_duplicate_blocks() {
    // Corrupted CRC on block 2 -> NAK -> sender resends cleanly -> success.
    let payload = binary_payload(300);
    let mut peer = MockSender::new(payload.clone());
    peer.corrupt_once = Some(1);
    let summary = receive(&mut peer).expect("receive after CRC corruption");
    assert_eq!(summary.data, payload);
    assert_eq!(summary.blocks, 3);
    assert_eq!(summary.retries, 1);
    assert_eq!(peer.naks_received, 1);
    assert!(peer.finished);
    assert!(peer.protocol_mistakes.is_empty());

    // Partial frame timeout -> receiver discards partial bytes, sends NAK,
    // and accepts the full retransmission.
    let mut peer = MockSender::new(payload.clone());
    peer.stall_once = Some((0, 50));
    let summary = receive(&mut peer).expect("receive after partial timeout");
    assert_eq!(summary.data, payload);
    assert_eq!(summary.retries, 1);
    assert_eq!(peer.naks_received, 1);
    assert_eq!(peer.resends, 1);
    assert!(peer.finished);

    // Sender repeats block 1 because it never saw our ACK. Receiver ACKs the
    // duplicate without appending the data twice.
    let mut peer = MockSender::new(payload.clone());
    peer.duplicate_after_ack = Some(0);
    let summary = receive(&mut peer).expect("receive duplicate block");
    assert_eq!(summary.data, payload);
    assert_eq!(summary.blocks, 3);
    assert_eq!(summary.raw_bytes, 3 * BLOCK_DATA);
    assert_eq!(summary.retries, 0);
    assert_eq!(peer.acks_received, 3 + 2);
    assert!(peer.finished);
    assert!(peer.protocol_mistakes.is_empty());
}

#[test]
fn receiver_timeout_exhaustion_and_protocol_failures_emit_cancel() {
    // No sender after initial C: C prompt resends, then CAN CAN.
    let mut peer = MockSender::new(vec![1, 2, 3]);
    peer.ignore_starts = true;
    let failure = receive(&mut peer).expect_err("initial timeout");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("等待发送端数据超时")),
        "{failure}"
    );
    assert!(peer.canceled);
    assert_eq!(peer.writes.last(), Some(&CANCEL.to_vec()));
    assert_eq!(
        peer.writes
            .iter()
            .filter(|bytes| bytes.as_slice() == [CRC_REQUEST])
            .count(),
        MAX_RETRIES as usize
    );
    assert!(peer.progress.is_empty());

    // Timeout after the first block uses NAK prompts, not C.
    let first = encode_frame(1, b"abc").unwrap();
    let mut link = FaultLink::new(vec![Ok(Some(first.to_vec()))]);
    let failure = receive(&mut link).expect_err("timeout after first block");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("等待发送端数据超时")),
        "{failure}"
    );
    assert_eq!(link.writes[0], [CRC_REQUEST]);
    assert_eq!(link.writes[1], [ACK]);
    let naks = link
        .writes
        .iter()
        .filter(|bytes| bytes.as_slice() == [NAK])
        .count();
    assert_eq!(naks, MAX_RETRIES as usize - 1);
    assert_eq!(link.writes.last(), Some(&CANCEL.to_vec()));
    assert_eq!(link.progress.len(), 1);

    // Repeated invalid CRC never claims success.
    // The receiver keeps getting the same corrupted frame -> NAK/CAN.
    let bad_frame = {
        let mut frame = encode_frame(1, b"data").unwrap();
        frame[FRAME_LEN - 1] ^= 0xFF;
        frame.to_vec()
    };
    let mut link = FaultLink::new(Vec::new());
    for _ in 0..MAX_RETRIES + 2 {
        link.reads.push_back(Ok(Some(bad_frame.clone())));
    }
    let failure = receive(&mut link).expect_err("repeated bad CRC");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("重试")),
        "{failure}"
    );
    assert_eq!(
        link.writes
            .iter()
            .filter(|bytes| bytes.as_slice() == [NAK])
            .count(),
        MAX_RETRIES as usize - 1
    );
    assert_eq!(link.writes.last(), Some(&CANCEL.to_vec()));
    assert!(link.progress.is_empty());

    // STX (unsupported 1K block) is rejected with CAN.
    let mut link = FaultLink::new(vec![Ok(Some(vec![STX]))]);
    let failure = receive(&mut link).expect_err("STX unsupported");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("STX")),
        "{failure}"
    );
    assert_eq!(link.writes, vec![[CRC_REQUEST].to_vec(), CANCEL.to_vec()]);

    // EOT with zero data blocks is refused without claiming success.
    let mut peer = MockSender::new(Vec::new());
    let failure = receive(&mut peer).expect_err("empty transfer");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("没有收到任何数据块")),
        "{failure}"
    );
    assert!(peer.canceled);
    assert!(!peer.finished);
}

#[test]
fn receiver_handles_peer_cancel_disconnect_and_progress_failure() {
    let mut link = FaultLink::new(vec![Ok(Some(vec![CAN]))]);
    let failure = receive(&mut link).expect_err("peer CAN");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("CAN")),
        "{failure}"
    );
    assert_eq!(link.writes, vec![[CRC_REQUEST].to_vec()]);

    let mut link = FaultLink::new(vec![Err("host cancelled".into())]);
    let failure = receive(&mut link).expect_err("disconnect");
    assert_eq!(failure, Failure::Link("host cancelled".into()));
    assert_eq!(link.writes, vec![[CRC_REQUEST].to_vec()]);

    let frame = encode_frame(1, b"abc").unwrap();
    let mut link = FaultLink::new(vec![Ok(Some(frame.to_vec()))]);
    link.progress_error = Some("view failed".into());
    let failure = receive(&mut link).expect_err("progress failure");
    assert_eq!(failure, Failure::Link("view failed".into()));
    assert_eq!(link.progress.len(), 1);
}

#[test]
fn receiver_trims_trailing_padding_and_documents_0x1a_ambiguity() {
    let payload = b"abc\x1a\x1a".to_vec();
    let mut peer = MockSender::new(payload);
    let summary = receive(&mut peer).expect("receive trailing 0x1A");
    assert_eq!(summary.data, b"abc");
    assert_eq!(summary.raw_bytes, BLOCK_DATA);
    assert_eq!(summary.padding_trimmed, BLOCK_DATA - 3);
}

#[test]
fn transfer_size_bounds_are_enforced_without_success() {
    let mut link = FaultLink::new(Vec::new());
    let failure = send(&mut link, &[]).expect_err("empty send");
    assert!(matches!(failure, Failure::Protocol(ref message) if message.contains("为空")));
    assert_eq!(link.read_count, 0);
    assert!(link.writes.is_empty());

    let oversized = vec![0u8; MAX_FILE_SIZE + 1];
    let failure = send(&mut link, &oversized).expect_err("oversized send");
    assert!(matches!(failure, Failure::Protocol(ref message) if message.contains("4 MiB")));
    assert_eq!(link.read_count, 0);
    assert!(link.writes.is_empty());

    // Receiver accepts up to 4 MiB (32768 blocks) and aborts with CAN before
    // accepting one more block.
    let mut peer = MockSender::new(vec![0u8; MAX_FILE_SIZE + 1]);
    let failure = receive(&mut peer).expect_err("oversized receive");
    assert!(
        matches!(failure, Failure::Protocol(ref message) if message.contains("4 MiB")),
        "{failure}"
    );
    assert!(peer.canceled);
    assert_eq!(peer.writes.last(), Some(&CANCEL.to_vec()));
    assert_eq!(peer.acks_received, (MAX_FILE_SIZE / BLOCK_DATA) as u32);
    assert!(!peer.finished);
    assert_eq!(peer.progress.len(), MAX_FILE_SIZE / BLOCK_DATA);
}

#[test]
fn command_argument_validation_is_strict() {
    let fields = parse_fields(r#"{"file":"  C:\\fw.bin  "}"#, &["file"]).unwrap();
    assert_eq!(required(&fields, "file").unwrap(), r"C:\fw.bin");

    for input in [
        "",
        "  ",
        "[]",
        "\"text\"",
        "{\"file\":123}",
        "{\"other\":\"x\"}",
        "{\"file\":\"a\",\"extra\":\"b\"}",
        "{\"file\":\"a\",\"file2\":\"b\"}",
    ] {
        assert!(parse_fields(input, &["file"]).is_err(), "{input}");
    }
    let empty = parse_fields(r#"{"file":"  "}"#, &["file"]).unwrap();
    let missing = parse_fields(r#"{"filename":"a.bin"}"#, &["folder", "filename"]).unwrap();
    assert!(required(&empty, "file").is_err());
    assert!(required(&missing, "folder").is_err());
}

#[test]
fn filename_and_path_validation_refuses_traversal_and_overwrite() {
    for valid in ["received.bin", "firmware.BIN", "A-b_1.bin", "固件.bin"] {
        assert_eq!(validate_filename(valid).unwrap(), valid, "{valid}");
    }
    let long_name = format!("{}.bin", "a".repeat(MAX_FILENAME_BYTES));
    let long_traversal = format!("../{}", "a".repeat(MAX_FILENAME_BYTES));
    let long_name_2 = format!("{}x.bin", "a".repeat(MAX_FILENAME_BYTES));
    for invalid in [
        "",
        ".",
        "..",
        "../evil.bin",
        r"..\evil.bin",
        "/abs.bin",
        r"C:\evil.bin",
        "C:evil.bin",
        "sub/file.bin",
        r"sub\file.bin",
        "a:b.bin",
        "a*b.bin",
        "a?b.bin",
        "a\"b.bin",
        "a<b.bin",
        "a>b.bin",
        "a|b.bin",
        "CON.bin",
        "com1.bin",
        "LPT9.bin",
        "noext",
        "file.txt",
        ".bin",
        "..bin",
        "trail.bin.",
        "has\u{0}nul.bin",
        "tab\tname.bin",
        long_name.as_str(),
        long_traversal.as_str(),
        long_name_2.as_str(),
    ] {
        assert!(validate_filename(invalid).is_err(), "{invalid:?}");
    }

    let temp = TempDir::new("files");
    let folder = temp.path().to_string_lossy().to_string();
    let target = prepare_receive_target(&folder, "received.bin").unwrap();
    assert_eq!(target.filename, "received.bin");
    assert_eq!(target.directory, fs::canonicalize(temp.path()).unwrap());
    assert_eq!(target.path.parent(), Some(target.directory.as_path()));

    let long_folder = format!("{}{folder}", "a".repeat(MAX_PATH_BYTES));
    for bad in [
        ("", "received.bin"),
        (&folder, "../evil.bin"),
        (&folder, "sub/received.bin"),
        (&folder, "file.txt"),
        (long_folder.as_str(), "received.bin"),
        ("", "received.bin"),
    ] {
        assert!(prepare_receive_target(bad.0, bad.1).is_err(), "{bad:?}");
    }
    let file = temp.path().join("plain.txt");
    fs::write(&file, b"not a directory").unwrap();
    assert!(prepare_receive_target(&file.to_string_lossy(), "a.bin").is_err());
    assert!(
        prepare_receive_target(&temp.path().join("missing").to_string_lossy(), "a.bin").is_err()
    );

    // Refuse overwriting an existing receive file and leave it untouched.
    let existing = temp.path().join("received.bin");
    fs::write(&existing, b"old data").unwrap();
    let error = prepare_receive_target(&folder, "received.bin").unwrap_err();
    assert!(error.contains("拒绝覆盖"), "{error}");
    assert_eq!(fs::read(&existing).unwrap(), b"old data");

    // Save a new file, verify bytes, and refuse the second write without
    // altering the first.
    let target = prepare_receive_target(&folder, "fresh.bin").unwrap();
    save_new_file(&target, b"hello\x00\xff\x1a").unwrap();
    assert_eq!(fs::read(&target.path).unwrap(), b"hello\x00\xff\x1a");
    assert_eq!(target.path.parent(), Some(target.directory.as_path()));
    let error = save_new_file(&target, b"replacement").unwrap_err();
    assert!(error.contains("拒绝覆盖"), "{error}");
    assert_eq!(fs::read(&target.path).unwrap(), b"hello\x00\xff\x1a");
    let error = save_new_file(&target, &vec![0u8; MAX_FILE_SIZE + 1]).unwrap_err();
    assert!(error.contains("4 MiB"), "{error}");
}

#[test]
fn local_send_file_validation_checks_type_size_and_bounds() {
    let temp = TempDir::new("send-files");
    let data = binary_payload(400);
    let file = temp.path().join("firmware.bin");
    fs::write(&file, &data).unwrap();
    let (read, label) = read_send_file(&file.to_string_lossy()).unwrap();
    assert_eq!(read, data);
    assert_eq!(label, "firmware.bin");

    let empty = temp.path().join("empty.bin");
    fs::write(&empty, []).unwrap();
    let error = read_send_file(&empty.to_string_lossy()).unwrap_err();
    assert!(error.contains("为空"), "{error}");

    let oversized = temp.path().join("large.bin");
    fs::write(&oversized, vec![0u8; MAX_FILE_SIZE + 1]).unwrap();
    let error = read_send_file(&oversized.to_string_lossy()).unwrap_err();
    assert!(error.contains("4 MiB"), "{error}");

    let error = read_send_file(&temp.path().to_string_lossy()).unwrap_err();
    assert!(error.contains("不是文件"), "{error}");
    assert!(read_send_file("  ").unwrap_err().contains("请选择"));
    assert!(
        read_send_file(&temp.path().join("missing.bin").to_string_lossy())
            .unwrap_err()
            .contains("无法读取")
    );
    let long_path = format!("{}x", "a".repeat(MAX_PATH_BYTES));
    assert!(read_send_file(&long_path).unwrap_err().contains("路径过长"));
}
