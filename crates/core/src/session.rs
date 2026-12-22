use super::*;
use std::{
    pin::Pin,
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::oneshot,
};
use tokio_serial::{SerialPort, SerialPortBuilderExt, SerialStream};
#[cfg(windows)]
use windows_sys::Win32::{
    Devices::Communication::{
        CLRDTR, CLRRTS, DCB, EscapeCommFunction, GetCommState, PURGE_RXCLEAR, PurgeComm, SETDTR,
        SETRTS, SetCommState,
    },
    Foundation::HANDLE,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlLine {
    Dtr,
    Rts,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlLines {
    pub dtr: bool,
    pub rts: bool,
}

pub(super) struct PortControl {
    stream: SerialStream,
}

impl PortControl {
    #[cfg(windows)]
    fn handle(&self) -> HANDLE {
        use std::os::windows::io::AsRawHandle;
        self.stream.as_raw_handle() as HANDLE
    }

    #[cfg(not(windows))]
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        self.stream.set_baud_rate(baud).map_err(Into::into)
    }

    #[cfg(not(windows))]
    fn clear_input(&self) -> io::Result<()> {
        self.stream
            .clear(tokio_serial::ClearBuffer::Input)
            .map_err(Into::into)
    }

    #[cfg(windows)]
    fn state(&self) -> io::Result<DCB> {
        let mut dcb: DCB = unsafe { std::mem::zeroed() };
        dcb.DCBlength = std::mem::size_of::<DCB>() as u32;
        if unsafe { GetCommState(self.handle(), &mut dcb) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(dcb)
    }

    #[cfg(windows)]
    fn set_baud(&self, baud: u32) -> io::Result<()> {
        let mut state = self.state()?;
        state.BaudRate = baud;
        if unsafe { SetCommState(self.handle(), &state) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(windows)]
    fn clear_input(&self) -> io::Result<()> {
        // Keep the owner's outstanding overlapped read and all TX intact.
        if unsafe { PurgeComm(self.handle(), PURGE_RXCLEAR) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(windows)]
    fn levels(&self) -> io::Result<ControlLines> {
        let dcb = self.state()?;
        // DCB bitfield: fDtrControl is bits 4-5, fRtsControl is bits 12-13; 1 means enabled.
        Ok(ControlLines {
            dtr: (dcb._bitfield >> 4) & 0b11 == 1,
            rts: (dcb._bitfield >> 12) & 0b11 == 1,
        })
    }
    #[cfg(not(windows))]
    fn levels(&self) -> io::Result<ControlLines> {
        Ok(ControlLines::default())
    }

    #[cfg(windows)]
    fn set(&self, line: ControlLine, high: bool, dtr: bool) -> io::Result<()> {
        let function = match (line, high) {
            (ControlLine::Dtr, true) => SETDTR,
            (ControlLine::Dtr, false) => CLRDTR,
            (ControlLine::Rts, true) => SETRTS,
            (ControlLine::Rts, false) => CLRRTS,
        };
        if unsafe { EscapeCommFunction(self.handle(), function) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if line == ControlLine::Rts {
            // Windows usbser.sys needs a DTR transition to send the updated line state.
            let refresh = if dtr { SETDTR } else { CLRDTR };
            if unsafe { EscapeCommFunction(self.handle(), refresh) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    fn set(&self, _: ControlLine, _: bool, _: bool) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "DTR/RTS 控制仅支持 Windows",
        ))
    }
}

// The session owns one stream. Borrow it only for a single nonblocking poll,
// so synchronous controls never wait for an outstanding read to complete.
struct PortIo(SharedControl);
impl PortIo {
    fn poll<T>(
        &self,
        op: impl FnOnce(Pin<&mut SerialStream>) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let mut ctl = self.0.lock().unwrap();
        let Some(ControlBackend::Port(port)) = &mut ctl.backend else {
            return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
        };
        op(Pin::new(&mut port.stream))
    }
}
impl AsyncRead for PortIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.poll(|stream| stream.poll_read(cx, buf))
    }
}
impl AsyncWrite for PortIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll(|stream| stream.poll_write(cx, buf))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll(|stream| stream.poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll(|stream| stream.poll_shutdown(cx))
    }
}

pub(super) enum ControlBackend {
    Demo,
    Port(PortControl),
}

pub(super) struct ControlRuntime {
    pub(super) backend: Option<ControlBackend>,
    pub(super) lines: ControlLines,
    pub(super) flow: FlowControl,
    pub(super) baud: u32,
}

impl ControlRuntime {
    pub(super) fn set_baud(&mut self, baud: u32) -> Result<(), String> {
        if baud == 0 {
            return Err("波特率必须大于 0".into());
        }
        match self.backend.as_mut() {
            Some(ControlBackend::Demo) => {}
            Some(ControlBackend::Port(port)) => port.set_baud(baud).map_err(|e| e.to_string())?,
            None => return Err("串口已断开".into()),
        }
        self.baud = baud;
        Ok(())
    }

    pub(super) fn clear_input(&self) -> Result<(), String> {
        match self.backend.as_ref() {
            Some(ControlBackend::Demo) => Ok(()),
            Some(ControlBackend::Port(port)) => port.clear_input().map_err(|e| e.to_string()),
            None => Err("串口已断开".into()),
        }
    }

    pub(super) fn apply(&mut self, line: ControlLine, high: bool) -> Result<ControlLines, String> {
        if line == ControlLine::Rts && self.flow == FlowControl::Hardware {
            return Err(
                "硬件流控下 RTS 由驱动自动管理，请切换到无流控或软件流控后再手动控制".into(),
            );
        }
        let dtr = if line == ControlLine::Dtr {
            high
        } else {
            self.lines.dtr
        };
        let rts = if line == ControlLine::Rts {
            high
        } else {
            self.lines.rts
        };
        match self.backend.as_ref() {
            Some(ControlBackend::Demo) => {}
            Some(ControlBackend::Port(port)) => port
                .set(line, high, dtr)
                .map_err(|e| format!("控制线切换失败：{e}"))?,
            None => return Err("串口已断开".into()),
        }
        self.lines = ControlLines { dtr, rts };
        Ok(self.lines)
    }

    /// Restore transaction-scoped lines after success, cancellation, or crash.
    pub(super) fn restore(&mut self, target: ControlLines) -> Result<(), String> {
        let mut error = None;
        if self.lines.dtr != target.dtr
            && let Err(e) = self.apply(ControlLine::Dtr, target.dtr)
        {
            error = Some(e);
        }
        if self.lines.rts != target.rts
            && let Err(e) = self.apply(ControlLine::Rts, target.rts)
        {
            error.get_or_insert(e);
        }
        match error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

pub(super) type SharedControl = Arc<Mutex<ControlRuntime>>;

pub struct Session {
    config: Config,
    device: Option<PortInfo>,
    log: Shared,
    access: Access,
    stop: Option<oneshot::Sender<()>>,
}
impl Session {
    pub fn open(config: Config) -> io::Result<Self> {
        let device = (config.port != DEMO)
            .then(|| super::ports::lookup(&config.port))
            .flatten();
        Self::start(config, device, Log::new())
    }

    pub fn connected_once(&self) -> bool {
        self.log.lock().unwrap().connected_once
    }

    /// Keep the capture (including unread paused events), never the old access or TX state.
    pub fn reopen(&self) -> io::Result<Self> {
        let old = self.log.lock().unwrap();
        if !matches!(old.status, Status::Failed(_)) {
            return Err(io::Error::other("串口尚未异常断开"));
        }
        let log = Log {
            start: old.start,
            events: old.events.clone(),
            next: old.next,
            rx: old.rx,
            tx: old.tx,
            boundary: true,
            ..Log::new()
        };
        drop(old);
        Self::start(self.config.clone(), self.device.clone(), log)
    }

    fn start(config: Config, device: Option<PortInfo>, mut capture: Log) -> io::Result<Self> {
        capture.line_bits = config.char_bits();
        let retry = capture.boundary;
        let log = Arc::new(Mutex::new(capture));
        let control = Arc::new(Mutex::new(ControlRuntime {
            backend: None,
            lines: ControlLines::default(),
            flow: config.flow,
            baud: config.baud,
        }));
        let usb_jtag = device.as_ref().is_some_and(PortInfo::is_usb_serial_jtag);
        let saved_config = config.clone();
        let saved_device = device.clone();
        let access = Access::new_live(log.clone(), config.port == DEMO, usb_jtag, control.clone());
        let state = access.clone();
        let control_state = control.clone();

        let (stop, shutdown) = oneshot::channel();
        std::thread::Builder::new()
            .name("uart".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .and_then(|rt| {
                        rt.block_on(async {
                            tokio::select! {
                                biased;
                                _ = shutdown => Ok(()),
                                result = async {
                                    if retry && config.port != DEMO {
                                        let current = super::ports::lookup(&config.port)
                                            .ok_or_else(|| io::Error::other("等待原串口出现"))?;
                                        if let Some(expected) = device.as_ref() && !same_device(expected, &current) {
                                            return Err(io::Error::other("端口设备已变化，等待原设备"));
                                        }
                                        if !state.is_available_for_open() { return Ok(()); }
                                    }
                                    connect(config, state.clone(), control_state.clone()).await
                                } => result,
                            }
                        })
                    });
                state.revoke();
                {
                    let mut ctl = control_state.lock().unwrap();
                    ctl.backend = None;
                    ctl.lines = ControlLines::default();
                }
                state.disconnect(match result {
                    Ok(()) => Status::Closed,
                    Err(e) => Status::Failed(e.to_string()),
                });
            })?;
        Ok(Self {
            config: saved_config,
            device: saved_device,
            log,
            access,
            stop: Some(stop),
        })
    }
    pub fn access(&self) -> Access {
        self.access.clone()
    }
    pub fn pending(&self) -> usize {
        self.log.lock().unwrap().schedule.manual.len()
    }
    pub fn stats(&self) -> SessionStats {
        self.log.lock().unwrap().schedule.stats()
    }
    pub fn owner(&self) -> Option<String> {
        self.log.lock().unwrap().schedule.owner()
    }
    pub fn cancel_pending(&self) -> usize {
        let mut log = self.log.lock().unwrap();
        let count = log.schedule.manual.len();
        log.schedule.cancel_manual();
        count
    }
    pub fn read(&self, cursor: u64) -> Batch {
        self.log.lock().unwrap().since(cursor)
    }
    pub fn write(&self, data: Vec<u8>) -> Result<(), String> {
        if data.is_empty() || data.len() > MAX_SEND {
            return Err(format!("发送长度应为 1–{MAX_SEND} 字节"));
        }
        self.access.enqueue(data)
    }
    pub fn control(&self) -> ControlLines {
        self.access.control()
    }
    pub fn set_control(&self, line: ControlLine, high: bool) -> Result<ControlLines, String> {
        self.access.set_control(line, high)
    }
    pub fn close(&mut self) {
        if let Some(tx) = self.stop.take() {
            self.access.revoke();
            let _ = tx.send(());
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.close()
    }
}
fn same_device(expected: &PortInfo, current: &PortInfo) -> bool {
    expected.name.eq_ignore_ascii_case(&current.name)
        && expected.kind == current.kind
        && (expected.instance_id.is_empty()
            || expected
                .instance_id
                .eq_ignore_ascii_case(&current.instance_id))
}

async fn connect(c: Config, access: Access, control: SharedControl) -> io::Result<()> {
    if c.port == DEMO {
        control.lock().unwrap().backend = Some(ControlBackend::Demo);
        let (host, mut device) = tokio::io::duplex(8192);
        tokio::spawn(async move {
            let mut buf = [0; 4096];
            while let Ok(n) = device.read(&mut buf).await {
                if n == 0 || device.write_all(&buf[..n]).await.is_err() {
                    break;
                }
            }
        });
        transfer(host, access).await
    } else {
        let port = tokio_serial::new(c.port, c.baud)
            .data_bits(c.bits)
            .parity(c.parity)
            .stop_bits(c.stop)
            .flow_control(c.flow)
            .open_native_async()?;
        let baud = port.baud_rate().unwrap_or(c.baud);
        let port_control = PortControl { stream: port };
        let lines = port_control.levels().unwrap_or_default();
        {
            let mut ctl = control.lock().unwrap();
            ctl.baud = baud;
            ctl.lines = lines;
            ctl.backend = Some(ControlBackend::Port(port_control));
        }
        transfer(PortIo(control), access).await
    }
}
async fn transfer<T: AsyncRead + AsyncWrite + Unpin>(stream: T, access: Access) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(stream);
    access.connect();
    let receive = async {
        let mut buf = [0; 4096];
        let mut empty_completions = 0;
        loop {
            let n = access.receive_from(&mut reader, &mut buf).await?;
            if n == 0 {
                // Windows serial reads may complete with zero bytes when line
                // state changes. Only repeated zero-length completions are EOF.
                empty_completions += 1;
                if empty_completions >= 3 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "设备已断开"));
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
                continue;
            }
            empty_completions = 0;
        }
    };
    let transmit = async {
        loop {
            let job = access.next_write_result().await?;
            tokio::time::timeout(Duration::from_secs(5), writer.write_all(&job.bytes))
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, "写入超时，部分字节可能已发出")
                })??;
            access.written(job);
        }
    };
    tokio::select! {r=receive=>r,t=transmit=>t}
}

#[cfg(test)]
mod reconnect_tests {
    use super::*;

    #[test]
    fn same_port_with_different_instance_is_rejected() {
        let expected = PortInfo::demo();
        let mut current = expected.clone();
        assert!(same_device(&expected, &current));
        current.instance_id.clear();
        assert!(!same_device(&expected, &current));
        current.instance_id = "another".into();
        assert!(!same_device(&expected, &current));
    }
}
