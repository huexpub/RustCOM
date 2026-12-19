//! XMODEM-CRC (128-byte SOH blocks) sender and receiver.
use std::collections::VecDeque;
use std::fmt;

/// Start of a 128-byte data frame.
pub const SOH: u8 = 0x01;
/// Start of a 1024-byte frame (not supported by this 128-byte sample).
pub const STX: u8 = 0x02;
/// End of transmission.
pub const EOT: u8 = 0x04;
/// Positive acknowledgement.
pub const ACK: u8 = 0x06;
/// Negative acknowledgement / retransmit request.
pub const NAK: u8 = 0x15;
/// Cancel transfer (two consecutive CANs are sent on our own abort).
pub const CAN: u8 = 0x18;
/// Receiver's "start CRC mode" byte.
pub const CRC_REQUEST: u8 = b'C';
/// Two consecutive CAN bytes used when cancelling a failed transfer.
pub const CANCEL: [u8; 2] = [CAN, CAN];
/// Byte used to pad the final short block and the maximum payload per frame.
pub const BLOCK_DATA: usize = 128;
/// SOH + block + complement + 128 data bytes + 2 CRC bytes.
pub const FRAME_LEN: usize = 133;
/// Example file-size upper bound (4 MiB).
pub const MAX_FILE_SIZE: usize = 4 * 1024 * 1024;
/// Maximum consecutive retransmission/timeout attempts before cancelling.
pub const MAX_RETRIES: u32 = 10;
/// Timeout used for each streaming read while waiting for control or frames.
pub const READ_TIMEOUT_MS: u64 = 3_000;
/// Timeout used for write-only frame/control exchanges through the host.
pub const WRITE_TIMEOUT_MS: u64 = 5_000;
/// Maximum bytes requested per host streaming read (host maximum is 4096).
pub const LINK_READ_MAX: usize = 4096;

/// CRC-16/XMODEM: polynomial 0x1021, initial value 0, no reflection, no final
/// XOR. The frame stores the result big-endian over the 128 data bytes only.
pub fn crc16_xmodem(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Errors from frame encoding/decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// The supplied byte slice is not a complete 133-byte frame (or data for
    /// encoding exceeds 128 bytes).
    Length(usize),
    /// Frame does not start with SOH.
    Start(u8),
    /// Block number and one's-complement byte disagree.
    Complement { block: u8, complement: u8 },
    /// CRC stored in the frame differs from the computed CRC over data.
    Crc { declared: u16, computed: u16 },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(length) => write!(f, "无效帧长度 {length} 字节"),
            Self::Start(start) => write!(f, "无效帧起始字节 0x{start:02X}"),
            Self::Complement { block, complement } => {
                write!(f, "块序号补码不匹配（块 {block}，补码 0x{complement:02X}）")
            }
            Self::Crc { declared, computed } => write!(
                f,
                "CRC 不匹配（帧内 0x{declared:04X}，计算 0x{computed:04X}）"
            ),
        }
    }
}

impl std::error::Error for FrameError {}

/// A validated XMODEM-CRC frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub block_number: u8,
    pub data: [u8; BLOCK_DATA],
}

/// Encode one 128-byte SOH frame. Short data is padded with 0x1A; the CRC is
/// computed over the padded 128-byte data field and stored big-endian.
pub fn encode_frame(block_number: u8, data: &[u8]) -> Result<[u8; FRAME_LEN], FrameError> {
    if data.len() > BLOCK_DATA {
        return Err(FrameError::Length(data.len()));
    }
    let mut frame = [0u8; FRAME_LEN];
    frame[0] = SOH;
    frame[1] = block_number;
    frame[2] = !block_number;
    frame[3..3 + data.len()].copy_from_slice(data);
    frame[3 + data.len()..3 + BLOCK_DATA].fill(0x1A);
    let crc = crc16_xmodem(&frame[3..3 + BLOCK_DATA]);
    frame[FRAME_LEN - 2..].copy_from_slice(&crc.to_be_bytes());
    Ok(frame)
}

/// Validate and decode one complete 133-byte SOH frame.
pub fn decode_frame(frame: &[u8]) -> Result<Frame, FrameError> {
    if frame.len() != FRAME_LEN {
        return Err(FrameError::Length(frame.len()));
    }
    if frame[0] != SOH {
        return Err(FrameError::Start(frame[0]));
    }
    if frame[1] != !frame[2] {
        return Err(FrameError::Complement {
            block: frame[1],
            complement: frame[2],
        });
    }
    let declared = u16::from_be_bytes([frame[FRAME_LEN - 2], frame[FRAME_LEN - 1]]);
    let computed = crc16_xmodem(&frame[3..3 + BLOCK_DATA]);
    if declared != computed {
        return Err(FrameError::Crc { declared, computed });
    }
    let mut data = [0u8; BLOCK_DATA];
    data.copy_from_slice(&frame[3..3 + BLOCK_DATA]);
    Ok(Frame {
        block_number: frame[1],
        data,
    })
}

/// Link-level failure from the host transport/SDK (disconnect, cancellation,
/// lost pipe, view failure). The plugin process should exit non-zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Link(String),
    Protocol(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Link(message) => write!(f, "主机通信失败：{message}"),
            Self::Protocol(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Failure {}

/// Minimal byte-stream link used by the protocol core.
///
/// The production adapter implements this with the RustCOM SDK: `write` maps to
/// a write-only v5 exchange (empty delimiter) and `read` maps to the v5
/// streaming read where `Ok(None)` means timeout. Tests substitute a
/// deterministic mock peer.
pub trait Link {
    fn write(&mut self, bytes: &[u8]) -> Result<(), String>;
    fn read(&mut self, max_bytes: usize, timeout_ms: u64) -> Result<Option<Vec<u8>>, String>;
    /// Called after each accepted data block. `total` is known for a sender
    /// and `None` for a receiver.
    fn progress(
        &mut self,
        _done_blocks: usize,
        _total_blocks: Option<usize>,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// Summary of a completed outbound transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendSummary {
    pub blocks: u32,
    pub bytes: usize,
    pub retries: u32,
}

/// Summary of a completed inbound transfer after trimming trailing 0x1A pad.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiveSummary {
    pub blocks: u32,
    pub raw_bytes: usize,
    pub data: Vec<u8>,
    pub padding_trimmed: usize,
    pub retries: u32,
}

fn abort<L: Link>(link: &mut L, reason: impl Into<String>) -> Failure {
    let reason = reason.into();
    match link.write(&CANCEL) {
        Ok(()) => Failure::Protocol(reason),
        Err(error) => Failure::Link(format!("{reason}；发送 CAN 失败：{error}")),
    }
}

fn next_byte<L: Link>(
    link: &mut L,
    buffered: &mut VecDeque<u8>,
    timeout_ms: u64,
) -> Result<Option<u8>, Failure> {
    if let Some(byte) = buffered.pop_front() {
        return Ok(Some(byte));
    }
    match link
        .read(LINK_READ_MAX, timeout_ms)
        .map_err(Failure::Link)?
    {
        Some(bytes) if bytes.is_empty() => Ok(None),
        Some(bytes) => {
            buffered.extend(bytes);
            Ok(buffered.pop_front())
        }
        None => Ok(None),
    }
}

fn retry_or_fail<L: Link>(
    link: &mut L,
    reason: &str,
    prompt: u8,
    consecutive: &mut u32,
    retries: &mut u32,
) -> Result<(), Failure> {
    *consecutive += 1;
    *retries += 1;
    if *consecutive >= MAX_RETRIES {
        return Err(abort(link, format!("{reason}（已重试 {MAX_RETRIES} 次）")));
    }
    link.write(&[prompt]).map_err(Failure::Link)
}

/// Send `data` using 128-byte XMODEM-CRC blocks and finish with EOT/ACK.
///
/// The sender waits for the receiver's `C`, retries each block on NAK or
/// timeout up to [`MAX_RETRIES`], and sends `CAN CAN` before returning a
/// protocol failure if retries are exhausted.
pub fn send<L: Link>(link: &mut L, data: &[u8]) -> Result<SendSummary, Failure> {
    if data.is_empty() {
        return Err(Failure::Protocol("待发送文件为空".into()));
    }
    if data.len() > MAX_FILE_SIZE {
        return Err(Failure::Protocol(format!(
            "待发送文件超过 4 MiB 上限（{} 字节）",
            data.len()
        )));
    }
    let total_blocks = data.len().div_ceil(BLOCK_DATA) as u32;
    let mut retries = 0u32;
    let mut buffered = VecDeque::new();
    let mut receiver_ready = false;
    for attempt in 1..=MAX_RETRIES {
        if attempt > 1 {
            retries += 1;
        }
        match next_byte(link, &mut buffered, READ_TIMEOUT_MS)? {
            Some(CRC_REQUEST) => {
                receiver_ready = true;
                break;
            }
            Some(CAN) => return Err(Failure::Protocol("对端发送 CAN，取消握手".into())),
            Some(_) | None => {}
        }
    }
    if !receiver_ready {
        return Err(abort(
            link,
            format!("等待接收端发送 C 超时（已重试 {MAX_RETRIES} 次）"),
        ));
    }

    let mut block_number: u8 = 1;
    for (index, chunk) in data.chunks(BLOCK_DATA).enumerate() {
        let frame = encode_frame(block_number, chunk)
            .map_err(|error| Failure::Protocol(format!("无法编码第 {} 块：{error}", index + 1)))?;
        let mut acknowledged = false;
        for attempt in 1..=MAX_RETRIES {
            if attempt > 1 {
                retries += 1;
            }
            link.write(&frame).map_err(Failure::Link)?;
            match next_byte(link, &mut buffered, READ_TIMEOUT_MS)? {
                Some(ACK) => {
                    acknowledged = true;
                    break;
                }
                Some(CAN) => {
                    return Err(Failure::Protocol(format!(
                        "对端发送 CAN，取消第 {} 块传输",
                        index + 1
                    )));
                }
                Some(_) | None => {}
            }
        }
        if !acknowledged {
            return Err(abort(
                link,
                format!("第 {} 块重试 {MAX_RETRIES} 次后仍未确认", index + 1),
            ));
        }
        block_number = block_number.wrapping_add(1);
        link.progress(index + 1, Some(total_blocks as usize))
            .map_err(Failure::Link)?;
    }

    let mut eot_acknowledged = false;
    for attempt in 1..=MAX_RETRIES {
        if attempt > 1 {
            retries += 1;
        }
        link.write(&[EOT]).map_err(Failure::Link)?;
        match next_byte(link, &mut buffered, READ_TIMEOUT_MS)? {
            Some(ACK) => {
                eot_acknowledged = true;
                break;
            }
            Some(CAN) => return Err(Failure::Protocol("对端发送 CAN，取消 EOT 确认".into())),
            Some(_) | None => {}
        }
    }
    if !eot_acknowledged {
        return Err(abort(
            link,
            format!("发送 EOT 后等待确认超时（已重试 {MAX_RETRIES} 次）"),
        ));
    }
    Ok(SendSummary {
        blocks: total_blocks,
        bytes: data.len(),
        retries,
    })
}

/// Receive an XMODEM-CRC transfer until EOT, acknowledging each valid block.
///
/// Duplicate blocks after a dropped ACK are re-acknowledged without appending
/// them again. Trailing 0x1A padding is trimmed from the final payload, which
/// means a payload that genuinely ends in 0x1A loses those trailing bytes.
/// On protocol failure this sends `CAN CAN` and returns [`Failure::Protocol`].
pub fn receive<L: Link>(link: &mut L) -> Result<ReceiveSummary, Failure> {
    let mut rx: Vec<u8> = Vec::new();
    let mut received: Vec<u8> = Vec::with_capacity(BLOCK_DATA);
    let mut blocks: u32 = 0;
    let mut expected: u8 = 1;
    let mut consecutive: u32 = 0;
    let mut retries: u32 = 0;

    link.write(&[CRC_REQUEST]).map_err(Failure::Link)?;
    loop {
        if rx.is_empty() {
            match link
                .read(LINK_READ_MAX, READ_TIMEOUT_MS)
                .map_err(Failure::Link)?
            {
                Some(bytes) if !bytes.is_empty() => {
                    rx.extend_from_slice(&bytes);
                    continue;
                }
                _ => {
                    let prompt = if blocks == 0 { CRC_REQUEST } else { NAK };
                    retry_or_fail(
                        link,
                        "等待发送端数据超时",
                        prompt,
                        &mut consecutive,
                        &mut retries,
                    )?;
                    continue;
                }
            }
        }

        match rx[0] {
            EOT => {
                rx.remove(0);
                if blocks == 0 {
                    return Err(abort(link, "收到 EOT 前没有收到任何数据块"));
                }
                let raw_bytes = received.len();
                while received.last() == Some(&0x1A) {
                    received.pop();
                }
                let padding_trimmed = raw_bytes - received.len();
                link.write(&[ACK]).map_err(Failure::Link)?;
                return Ok(ReceiveSummary {
                    blocks,
                    raw_bytes,
                    data: received,
                    padding_trimmed,
                    retries,
                });
            }
            CAN => {
                return Err(Failure::Protocol("发送端发送 CAN，已取消接收".into()));
            }
            SOH => {
                if rx.len() < FRAME_LEN {
                    match link
                        .read(LINK_READ_MAX, READ_TIMEOUT_MS)
                        .map_err(Failure::Link)?
                    {
                        Some(bytes) if !bytes.is_empty() => {
                            rx.extend_from_slice(&bytes);
                            continue;
                        }
                        _ => {
                            rx.clear();
                            retry_or_fail(
                                link,
                                "接收数据帧超时",
                                NAK,
                                &mut consecutive,
                                &mut retries,
                            )?;
                            continue;
                        }
                    }
                }
                let frame: Vec<u8> = rx.drain(..FRAME_LEN).collect();
                match decode_frame(&frame) {
                    Ok(decoded) if decoded.block_number == expected => {
                        if received.len() + BLOCK_DATA > MAX_FILE_SIZE {
                            return Err(abort(
                                link,
                                format!("接收数据超过 4 MiB 上限（第 {} 块）", blocks + 1),
                            ));
                        }
                        received.extend_from_slice(&decoded.data);
                        blocks += 1;
                        expected = expected.wrapping_add(1);
                        consecutive = 0;
                        link.write(&[ACK]).map_err(Failure::Link)?;
                        link.progress(blocks as usize, None)
                            .map_err(Failure::Link)?;
                    }
                    Ok(decoded)
                        if blocks > 0 && decoded.block_number == expected.wrapping_sub(1) =>
                    {
                        // Duplicate of the last accepted block (our ACK was lost).
                        consecutive = 0;
                        link.write(&[ACK]).map_err(Failure::Link)?;
                    }
                    Ok(decoded) => {
                        let reason =
                            format!("收到意外块序号 {}（期望 {expected}）", decoded.block_number);
                        retry_or_fail(link, &reason, NAK, &mut consecutive, &mut retries)?;
                    }
                    Err(error) => {
                        let reason = format!("数据帧校验失败（{error}）");
                        retry_or_fail(link, &reason, NAK, &mut consecutive, &mut retries)?;
                    }
                }
            }
            STX => {
                return Err(abort(
                    link,
                    "收到 STX（1024 字节块），本示例仅支持 128 字节 SOH 块",
                ));
            }
            other => {
                rx.remove(0);
                let reason = format!("收到无效帧头 0x{other:02X}");
                retry_or_fail(link, &reason, NAK, &mut consecutive, &mut retries)?;
            }
        }
    }
}
