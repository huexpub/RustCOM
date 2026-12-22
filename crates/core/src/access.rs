//! Each connection owns its scheduler. No queue or cursor crosses a reconnect.
mod queue;
use super::*;
use crate::session::SharedControl;
pub use queue::Ticket;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::{Notify, mpsc, oneshot};

static GENERATION: AtomicU64 = AtomicU64::new(1);
const RECOVERY: Duration = Duration::from_millis(200);
const INVALID: &str = "事务已失效（断线、取消或接收队列溢出）";
const MAX_REPLY: usize = 1024 * 1024;

#[derive(Clone)]
pub struct Access {
    log: Shared,
    wake: Arc<Notify>,
    generation: u64,
    demo: bool,
    usb_jtag: bool,
    control: SharedControl,
}

pub struct Subscription {
    log: Shared,
    cursor: u64,
}
impl Subscription {
    pub fn read(&mut self, limit: usize) -> Result<Batch, String> {
        let log = self.log.lock().unwrap();
        if !log.connected() {
            return Err("订阅连接已失效".into());
        }
        let batch = log.batch(self.cursor, limit);
        self.cursor = batch.next;
        Ok(batch)
    }
}

pub(super) struct Job {
    pub bytes: Vec<u8>,
    ack: Option<oneshot::Sender<()>>,
    owner: Option<Arc<str>>,
    id: Option<u64>,
}
struct Active {
    owner: Arc<str>,
    id: u64,
    rx: mpsc::Sender<Arc<[u8]>>,
    job: Option<Job>,
    start: Settings,
}
struct Settings {
    lines: ControlLines,
    baud: u32,
}
#[derive(Default)]
pub(super) struct Schedule {
    pub manual: VecDeque<Vec<u8>>,
    waiters: VecDeque<queue::Waiter>,
    active: Option<Active>,
    next_id: u64,
    revoked: bool,
    writing: bool,
    pending_restore: Option<Settings>,
    restore_error: Option<String>,
    recover_until: Option<Instant>,
}
impl Log {
    pub(super) fn connected(&self) -> bool {
        self.status == Status::Connected && !self.schedule.revoked
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub manual_pending: usize,
    pub tickets_waiting: usize,
    pub write_in_flight: bool,
    pub restoring: bool,
    pub recovering_ms: Option<u64>,
    pub active_owner: Option<String>,
    pub revoked: bool,
}
impl Schedule {
    pub fn stats(&self) -> SessionStats {
        SessionStats {
            manual_pending: self.manual.len(),
            tickets_waiting: self.waiters.len(),
            write_in_flight: self.writing,
            restoring: self.pending_restore.is_some() || self.restore_error.is_some(),
            recovering_ms: (!self.revoked)
                .then(|| self.recovering())
                .flatten()
                .map(|until| until.saturating_duration_since(Instant::now()).as_millis() as u64),
            active_owner: self.owner(),
            revoked: self.revoked,
        }
    }
    pub fn owner(&self) -> Option<String> {
        self.active.as_ref().map(|a| a.owner.to_string())
    }
    pub fn exclusive(&self) -> bool {
        self.active.is_some() || self.pending_restore.is_some() || self.recovering().is_some()
    }
    fn recovering(&self) -> Option<Instant> {
        self.recover_until.filter(|d| *d > Instant::now())
    }
    fn release(&mut self, id: u64, failed: bool, control: &SharedControl) {
        if self.active.as_ref().is_some_and(|a| a.id == id) {
            self.pending_restore = Some(self.active.take().unwrap().start);
            // A cancelled driver write must finish at its original speed.
            if !self.writing || self.revoked {
                self.restore(control);
            }
            if failed {
                self.recover_until = Some(Instant::now() + RECOVERY);
            }
            self.signal_front();
        }
    }
    fn restore(&mut self, control: &SharedControl) {
        if let Some(start) = self.pending_restore.take() {
            let mut ctl = control.lock().unwrap();
            let mut error = ctl.restore(start.lines).err();
            if ctl.baud != start.baud
                && let Err(baud_error) = ctl.set_baud(start.baud)
            {
                error.get_or_insert(baud_error);
            }
            if let Some(error) = error {
                self.restore_error = Some(error);
                // Never dispatch queued work at an unknown setting.
                self.revoked = true;
                for waiter in self.waiters.drain(..) {
                    waiter.signal.notify_one();
                }
                self.manual.clear();
            }
        }
    }
}
impl Access {
    #[cfg(test)]
    pub(super) fn new(log: Shared, demo: bool) -> Self {
        use crate::session::{ControlBackend, ControlRuntime};
        let control = Arc::new(Mutex::new(ControlRuntime {
            backend: Some(ControlBackend::Demo),
            lines: ControlLines::default(),
            flow: FlowControl::None,
            baud: Config::default().baud,
        }));
        Self::new_live(log, demo, false, control)
    }
    pub(super) fn new_live(
        log: Shared,
        demo: bool,
        usb_jtag: bool,
        control: SharedControl,
    ) -> Self {
        Self {
            log,
            demo,
            usb_jtag,
            generation: GENERATION.fetch_add(1, Ordering::Relaxed),
            wake: Default::default(),
            control,
        }
    }
    #[cfg(test)]
    pub(super) fn baud(&self) -> u32 {
        self.control.lock().unwrap().baud
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn is_demo(&self) -> bool {
        self.demo
    }
    /// Whether this connection was enumerated as Espressif USB-Serial/JTAG.
    pub fn is_usb_serial_jtag(&self) -> bool {
        self.usb_jtag
    }
    pub fn connected(&self) -> bool {
        self.log.lock().unwrap().connected()
    }
    pub fn control(&self) -> ControlLines {
        self.control.lock().unwrap().lines
    }
    pub(super) fn set_control(
        &self,
        line: ControlLine,
        high: bool,
    ) -> Result<ControlLines, String> {
        let log = self.log.lock().unwrap();
        if !log.connected() {
            return Err("串口未连接".into());
        }
        if log.schedule.exclusive() {
            return Err("串口事务进行中".into());
        }
        let mut ctl = self.control.lock().unwrap();
        if ctl.backend.is_none() {
            return Err("串口已断开".into());
        }
        ctl.apply(line, high)
    }
    fn transaction_log(&self, id: u64) -> Result<std::sync::MutexGuard<'_, Log>, String> {
        let log = self.log.lock().unwrap();
        if !log.connected() || log.schedule.active.as_ref().is_none_or(|a| a.id != id) {
            return Err(INVALID.into());
        }
        Ok(log)
    }
    fn set_transaction_lines(
        &self,
        id: u64,
        dtr: Option<bool>,
        rts: Option<bool>,
    ) -> Result<ControlLines, String> {
        let _log = self.transaction_log(id)?;
        let mut ctl = self.control.lock().unwrap();
        if ctl.backend.is_none() {
            return Err(INVALID.into());
        }
        if let Some(high) = dtr {
            ctl.apply(ControlLine::Dtr, high)?;
        }
        if let Some(high) = rts {
            ctl.apply(ControlLine::Rts, high)?;
        }
        Ok(ctl.lines)
    }
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            log: self.log.clone(),
            cursor: self.log.lock().unwrap().next,
        }
    }
    /// Manual work already accepted must drain before another poll can start.
    pub fn begin(&self, owner: &str) -> Result<Transaction, String> {
        if owner.trim().is_empty() {
            return Err("事务来源不能为空".into());
        }
        let mut log = self.log.lock().unwrap();
        if !log.connected() {
            return Err("串口未连接".into());
        }
        let s = &mut log.schedule;
        if s.exclusive() || s.writing || !s.manual.is_empty() || !s.waiters.is_empty() {
            return Err("串口忙，请稍后重试".into());
        }
        self.start_transaction(&mut log, owner)
    }
    fn start_transaction(&self, log: &mut Log, owner: &str) -> Result<Transaction, String> {
        let s = &mut log.schedule;
        let (sender, rx) = mpsc::channel(256);
        let ctl = self.control.lock().unwrap();
        s.next_id += 1;
        let id = s.next_id;
        s.active = Some(Active {
            owner: owner.into(),
            id,
            rx: sender,
            job: None,
            start: Settings {
                lines: ctl.lines,
                baud: ctl.baud,
            },
        });
        Ok(Transaction {
            lease: Some(Lease {
                access: self.clone(),
                id,
                failed: true,
            }),
            rx,
            tail: Vec::new(),
            cursor: log.rx,
        })
    }
    pub(super) fn is_available_for_open(&self) -> bool {
        !self.log.lock().unwrap().schedule.revoked
    }
    pub fn stats(&self) -> SessionStats {
        self.log.lock().unwrap().schedule.stats()
    }
    pub(super) fn connect(&self) {
        let mut log = self.log.lock().unwrap();
        if !log.schedule.revoked {
            log.connected_once = true;
            log.status = Status::Connected;
        }
    }
    pub(super) fn revoke(&self) {
        let mut log = self.log.lock().unwrap();
        log.schedule.revoked = true;
        for waiter in log.schedule.waiters.drain(..) {
            waiter.signal.notify_one();
        }
        if let Some(a) = &log.schedule.active {
            let id = a.id;
            log.schedule.release(id, true, &self.control);
        }
        log.schedule.restore(&self.control);
        log.schedule.manual.clear();
    }
    pub(super) fn disconnect(&self, status: Status) {
        self.revoke();
        self.log.lock().unwrap().status = status;
    }
    pub(super) fn enqueue(&self, bytes: Vec<u8>) -> Result<(), String> {
        let mut log = self.log.lock().unwrap();
        if !log.connected() {
            return Err("串口未连接".into());
        }
        if log.schedule.manual.len() >= MAX_MANUAL_QUEUE {
            return Err("发送队列已满".into());
        }
        log.schedule.manual.push_back(bytes);
        self.wake.notify_one();
        Ok(())
    }
    pub(super) async fn receive_from(
        &self,
        reader: &mut (impl tokio::io::AsyncRead + Unpin),
        buf: &mut [u8],
    ) -> io::Result<usize> {
        use std::{
            pin::Pin,
            task::{Poll, ready},
        };
        // Reset and handoff cannot slip between a completed read and RX delivery.
        // A pending read releases both locks before yielding to the runtime.
        std::future::poll_fn(|cx| {
            let mut log = self.log.lock().unwrap();
            let mut read = tokio::io::ReadBuf::new(buf);
            ready!(Pin::new(&mut *reader).poll_read(cx, &mut read))?;
            if !read.filled().is_empty() {
                self.deliver(&mut log, read.filled());
            }
            Poll::Ready(Ok(read.filled().len()))
        })
        .await
    }
    #[cfg(test)]
    pub(super) fn receive(&self, bytes: &[u8]) {
        self.deliver(&mut self.log.lock().unwrap(), bytes);
    }
    fn deliver(&self, log: &mut Log, bytes: &[u8]) {
        let char_us = log.char_us_at(self.control.lock().unwrap().baud);
        log.push_with_char_us(Direction::Rx, bytes, char_us);
        if let Some(a) = &log.schedule.active {
            let id = a.id;
            if a.rx
                .try_send(log.events.back().unwrap().bytes.clone())
                .is_err()
            {
                log.schedule.release(id, true, &self.control);
                self.wake.notify_one();
            }
        }
    }
    #[cfg(test)]
    pub(super) async fn next_write(&self) -> Job {
        self.next_write_result().await.unwrap()
    }
    // One writer. Notify retains a permit if an enqueue races the wait below.
    pub(super) async fn next_write_result(&self) -> io::Result<Job> {
        loop {
            let recovery = {
                let mut log = self.log.lock().unwrap();
                let s = &mut log.schedule;
                if let Some(error) = &s.restore_error {
                    return Err(io::Error::other(format!("恢复串口设置失败：{error}")));
                }
                let recovery = s.recovering();
                if recovery.is_none() && !s.revoked && !s.writing {
                    let next = match &mut s.active {
                        Some(a) => a.job.take(),
                        None => s.take_manual().map(|bytes| Job {
                            bytes,
                            ack: None,
                            owner: None,
                            id: None,
                        }),
                    };
                    if let Some(job) = next {
                        s.writing = true;
                        return Ok(job);
                    }
                }
                recovery
            };
            if let Some(deadline) = recovery {
                tokio::time::sleep_until(deadline.into()).await;
            } else {
                self.wake.notified().await;
            }
        }
    }
    pub(super) fn written(&self, job: Job) {
        let mut log = self.log.lock().unwrap();
        let char_us = log.char_us_at(self.control.lock().unwrap().baud);
        log.push_with_char_us(Direction::Tx, &job.bytes, char_us);
        let event = log.events.back_mut().unwrap();
        event.owner = job.owner;
        event.transaction = job.id;
        log.schedule.writing = false;
        log.schedule.restore(&self.control);
        log.schedule.signal_front();
        if let Some(ack) = job.ack {
            // An in-flight write cannot safely be retried or partially cancelled.
            if ack.send(()).is_err() {
                log.schedule.recover_until = Some(Instant::now() + RECOVERY);
            }
        }
    }
}

struct Lease {
    access: Access,
    id: u64,
    failed: bool,
}
impl Drop for Lease {
    fn drop(&mut self) {
        {
            let mut log = self.access.log.lock().unwrap();
            log.schedule
                .release(self.id, self.failed, &self.access.control);
        }
        self.access.wake.notify_one();
    }
}
impl Lease {
    async fn write(&self, bytes: Vec<u8>) -> Result<(), String> {
        let (ack, done) = oneshot::channel();
        {
            let mut log = self.access.log.lock().unwrap();
            let a = log
                .schedule
                .active
                .as_mut()
                .filter(|a| a.id == self.id)
                .ok_or(INVALID)?;
            a.job = Some(Job {
                bytes,
                ack: Some(ack),
                owner: Some(a.owner.clone()),
                id: Some(a.id),
            });
            self.access.wake.notify_one();
        }
        done.await.map_err(|_| INVALID.into())
    }
}

pub struct Transaction {
    lease: Option<Lease>,
    rx: mpsc::Receiver<Arc<[u8]>>,
    tail: Vec<u8>,
    // Absolute RX byte offset, advanced only by bytes returned or explicitly discarded.
    cursor: u64,
}
impl Transaction {
    /// Change DTR/RTS during this transaction. Core restores the starting lines on release.
    pub fn set_lines(
        &mut self,
        dtr: Option<bool>,
        rts: Option<bool>,
    ) -> Result<ControlLines, String> {
        let lease = self.lease.as_ref().ok_or(INVALID)?;
        lease.access.set_transaction_lines(lease.id, dtr, rts)
    }
    /// Set the port speed until this transaction is released.
    pub fn set_baud_rate(&mut self, baud: u32) -> Result<(), String> {
        let lease = self.lease.as_ref().ok_or(INVALID)?;
        let _log = lease.access.transaction_log(lease.id)?;
        lease.access.control.lock().unwrap().set_baud(baud)
    }

    /// Discard driver input and this transaction's unread bytes, preserving capture history.
    pub fn reset_input_buffer(&mut self) -> Result<(), String> {
        let lease = self.lease.as_ref().ok_or(INVALID)?;
        let log = lease.access.transaction_log(lease.id)?;
        lease.access.control.lock().unwrap().clear_input()?;
        self.tail.clear();
        while self.rx.try_recv().is_ok() {}
        self.cursor = log.rx;
        Ok(())
    }

    /// Unread transaction bytes, including partial reads and delimiter tails.
    pub fn in_waiting(&self) -> Result<usize, String> {
        let lease = self.lease.as_ref().ok_or(INVALID)?;
        let log = lease.access.transaction_log(lease.id)?;
        Ok((log.rx - self.cursor) as usize)
    }

    /// Return through the first delimiter, keeping all later bytes for the next call.
    /// Dropping a pending future invalidates the lease even if the caller retains self.
    pub async fn exchange(
        &mut self,
        tx: Vec<u8>,
        until: Vec<u8>,
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        let lease = self.lease.take().ok_or(INVALID)?;
        if tx.len() > MAX_SEND || until.len() > MAX_SEND {
            return Err(format!("发送或结束标记超过 {MAX_SEND} 字节"));
        }
        if timeout.is_zero() {
            return Err("串口事务超时".into());
        }
        let reply = tokio::time::timeout(timeout, async {
            if !tx.is_empty() {
                lease.write(tx).await?;
            }
            if until.is_empty() {
                return Ok::<_, String>(Vec::new());
            }
            let mut bytes = std::mem::take(&mut self.tail);
            let mut start = 0;
            loop {
                if self.rx.is_closed() {
                    return Err(INVALID.into());
                }
                if let Some(index) = bytes[start..].windows(until.len()).position(|w| w == until) {
                    let end = start + index + until.len();
                    if end > MAX_REPLY {
                        return Err("事务响应过长".into());
                    }
                    self.tail = bytes.split_off(end);
                    return Ok(bytes);
                }
                if bytes.len() >= MAX_REPLY {
                    return Err("事务响应过长".into());
                }
                start = bytes.len().saturating_sub(until.len() - 1);
                let chunk = self.rx.recv().await.ok_or(INVALID)?;
                bytes.extend_from_slice(&chunk);
            }
        })
        .await
        .map_err(|_| "串口事务超时，正在隔离迟到响应")??;
        if self.rx.is_closed() {
            return Err(INVALID.into());
        }
        self.cursor += reply.len() as u64;
        self.lease = Some(lease);
        Ok(reply)
    }
    /// Read up to `max_bytes` without waiting for a delimiter. A timeout returns `None`
    /// and keeps the lease usable; disconnect, cancellation or overflow still invalidate it.
    pub async fn read(
        &mut self,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Option<Vec<u8>>, String> {
        if max_bytes == 0 || max_bytes > MAX_READ || timeout.is_zero() {
            return Err("流式读取长度或超时无效".into());
        }
        let lease = self.lease.take().ok_or(INVALID)?;
        let reply: Result<Option<Vec<u8>>, String> = if self.rx.is_closed() {
            Err(INVALID.into())
        } else if !self.tail.is_empty() {
            let rest = std::mem::take(&mut self.tail);
            let n = rest.len().min(max_bytes);
            self.tail = rest[n..].to_vec();
            Ok(Some(rest[..n].to_vec()))
        } else {
            match tokio::time::timeout(timeout, self.rx.recv()).await {
                Ok(Some(chunk)) if !self.rx.is_closed() => {
                    let n = chunk.len().min(max_bytes);
                    self.tail = chunk[n..].to_vec();
                    Ok(Some(chunk[..n].to_vec()))
                }
                Ok(Some(_)) => Err(INVALID.into()),
                Ok(None) => Err(INVALID.into()),
                Err(_) if self.rx.is_closed() => Err(INVALID.into()),
                Err(_) => Ok(None),
            }
        };
        if let Ok(Some(bytes)) = &reply {
            self.cursor += bytes.len() as u64;
        }
        self.lease = Some(lease);
        reply
    }

    /// Read a raw burst until the inter-byte quiet window expires. The overall
    /// timeout remains the fallback for a device that never finishes a frame.
    /// This is deliberately independent of CR/LF and uses the same stream as
    /// `read`, so binary protocols can request a frame-shaped burst safely.
    pub async fn read_quiet(
        &mut self,
        max_bytes: usize,
        timeout: Duration,
        quiet: Duration,
    ) -> Result<Option<Vec<u8>>, String> {
        if max_bytes == 0 || max_bytes > MAX_READ || timeout.is_zero() || quiet.is_zero() {
            return Err("流式读取长度、总超时或安静窗口无效".into());
        }
        let started = Instant::now();
        let Some(first) = self.read(max_bytes, timeout).await? else {
            return Ok(None);
        };
        let mut bytes = first;
        let mut last_data = Instant::now();
        while bytes.len() < max_bytes {
            let remaining_total = timeout.saturating_sub(started.elapsed());
            let remaining_quiet = quiet.saturating_sub(last_data.elapsed());
            let wait = remaining_total.min(remaining_quiet);
            if wait.is_zero() {
                break;
            }
            match self.read(max_bytes - bytes.len(), wait).await? {
                Some(chunk) if !chunk.is_empty() => {
                    bytes.extend_from_slice(&chunk);
                    last_data = Instant::now();
                }
                _ => break,
            }
        }
        Ok(Some(bytes))
    }
    pub fn finish(mut self) {
        if let Some(lease) = &mut self.lease {
            lease.failed = false;
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn transaction_restore_error_blocks_queued_writes_and_owners() {
    let access = Access::new(Arc::new(Mutex::new(Log::new())), true);
    access.connect();
    let mut t = access.begin("first").unwrap();
    t.set_baud_rate(9600).unwrap();
    access.enqueue(vec![1]).unwrap();
    let next = access.reserve("next").unwrap();
    access.control.lock().unwrap().backend = None;
    t.finish();
    assert!(!access.connected());
    assert!(next.acquire().await.is_err());
    let Err(error) = access.next_write_result().await else {
        panic!("expected restore error");
    };
    assert!(error.to_string().contains("恢复串口设置失败"));
}

#[cfg(test)]
#[tokio::test]
async fn transaction_line_restore_error_also_blocks_queued_work() {
    let access = Access::new(Arc::new(Mutex::new(Log::new())), true);
    access.connect();
    let mut t = access.begin("first").unwrap();
    t.set_lines(Some(true), None).unwrap();
    let next = access.reserve("next").unwrap();
    access.control.lock().unwrap().backend = None;
    t.finish();
    assert!(!access.connected());
    assert!(next.acquire().await.is_err());
    let Err(error) = access.next_write_result().await else {
        panic!("expected restore error");
    };
    assert!(error.to_string().contains("恢复串口设置失败"));
}
