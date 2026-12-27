//! Protocol v6 client state machine on top of a raw line transport.
use crate::error::Error;
use crate::transport::{LineTransport, StdioTransport, Transport, TransportError};
use rustcom_plugin_api::{
    MAX_EXCHANGE_MS, MAX_LINE, MAX_READ, Panel, Request, Response, UiDocument, UI_SCHEMA_VERSION,
};

/// Maximum raw bytes in either `tx` or `until` for an exchange.
/// The host encodes both as HEX and rejects more than 8192 characters.
pub const MAX_EXCHANGE_BYTES: usize = 4096;
/// Maximum command panels accepted by the host for one invocation.
pub const MAX_VIEWS: usize = 8;

/// Host connection metadata delivered after the handshake for bound commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bind {
    pub generation: u64,
    pub demo: bool,
    pub usb_jtag: bool,
}

/// An invocation delivered by the host after an optional bind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub id: u64,
    pub command: String,
    pub input: String,
}

/// Resulting DTR/RTS state returned in a line-state acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlLines {
    pub dtr: bool,
    pub rts: bool,
}

/// Initialization request for a persistent runtime UI worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiInit {
    pub id: u64,
    pub session: u64,
}

/// One component event delivered by the host to a runtime UI worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiEvent {
    pub id: u64,
    pub component: String,
    pub event: String,
    pub value: String,
}

struct Active {
    id: u64,
    views: usize,
    ui_updates: usize,
    finished: bool,
}

/// Synchronous JSON Lines client for one standalone plugin process.
///
/// Lifecycle for a serial command:
/// 1. [`Client::connect`] validates `hello`, sends `ready`.
/// 2. [`Client::bind`] reads the v5 bind metadata.
/// 3. [`Client::invoke`] reads the command and activates its ID.
/// 4. Use [`Client::write`], [`Client::exchange`], [`Client::read`],
///    [`Client::control_lines`] and [`Client::view`] while the command runs.
/// 5. Finish with [`Client::finish`] (`result`) or [`Client::error`], then exit.
///
/// A non-serial command omits step 2 and calls [`Client::invoke`] after the
/// handshake.
pub struct Client<T: Transport> {
    transport: T,
    plugin: String,
    api: u32,
    active: Option<Active>,
}

impl<T: Transport> Client<T> {
    /// Perform the host `hello` / plugin `ready` handshake.
    pub fn connect(transport: T, plugin: impl Into<String>, api: u32) -> Result<Self, Error> {
        let plugin = plugin.into();
        if plugin.trim().is_empty() {
            return Err(Error::Protocol("plugin ID must not be empty".into()));
        }
        let mut client = Self {
            transport,
            plugin,
            api,
            active: None,
        };
        client.handshake()?;
        Ok(client)
    }

    fn handshake(&mut self) -> Result<(), Error> {
        match self.receive_message("handshake")? {
            Request::Hello { api, plugin } => {
                if api != self.api || plugin != self.plugin {
                    return Err(Error::Protocol(format!(
                        "handshake mismatch: host offered api {api} and plugin {plugin:?}, expected api {} and plugin {:?}",
                        self.api, self.plugin
                    )));
                }
            }
            other => return Err(unexpected("handshake", "hello", &other)),
        }
        self.send_response(
            &Response::Ready {
                api: self.api,
                plugin: self.plugin.clone(),
            },
            "ready",
        )
    }

    /// Read the optional bind metadata sent before a serial command.
    pub fn bind(&mut self) -> Result<Bind, Error> {
        match self.receive_message("bind")? {
            Request::Bind {
                generation,
                demo,
                usb_jtag,
            } => Ok(Bind {
                generation,
                demo,
                usb_jtag,
            }),
            other => Err(unexpected("bind", "bind", &other)),
        }
    }

    /// For mixed plugins, consume a bind only when the host sent one.
    pub fn invoke_with_bind(&mut self) -> Result<(Option<Bind>, Invocation), Error> {
        if self.active.as_ref().is_some_and(|active| !active.finished) {
            return Err(Error::Protocol("an invocation is already active".into()));
        }
        match self.receive_message("invoke")? {
            Request::Bind {
                generation,
                demo,
                usb_jtag,
            } => {
                let bind = Bind {
                    generation,
                    demo,
                    usb_jtag,
                };
                Ok((Some(bind), self.invoke()?))
            }
            request => Ok((None, self.activate(request)?)),
        }
    }

    /// Read the host invocation and activate its request ID.
    pub fn invoke(&mut self) -> Result<Invocation, Error> {
        if self.active.as_ref().is_some_and(|active| !active.finished) {
            return Err(Error::Protocol("an invocation is already active".into()));
        }
        let request = self.receive_message("invoke")?;
        self.activate(request)
    }

    fn activate(&mut self, request: Request) -> Result<Invocation, Error> {
        match request {
            Request::Invoke { id, command, input } => {
                self.active = Some(Active {
                    id,
                    views: 0,
                    ui_updates: 0,
                    finished: false,
                });
                Ok(Invocation { id, command, input })
            }
            other => Err(unexpected("invoke", "invoke", &other)),
        }
    }

    /// v7: read the runtime UI initialization request and activate its ID.
    pub fn ui_init(&mut self) -> Result<UiInit, Error> {
        if self.active.as_ref().is_some_and(|active| !active.finished) {
            return Err(Error::Protocol("an invocation is already active".into()));
        }
        match self.receive_message("ui_init")? {
            Request::UiInit { id, session } => {
                self.active = Some(Active {
                    id,
                    views: 0,
                    ui_updates: 0,
                    finished: false,
                });
                Ok(UiInit { id, session })
            }
            other => Err(unexpected("ui_init", "ui_init", &other)),
        }
    }

    /// v7: read the next runtime UI component event and activate its request ID.
    pub fn ui_event(&mut self) -> Result<UiEvent, Error> {
        if self.active.as_ref().is_some_and(|active| !active.finished) {
            return Err(Error::Protocol("an invocation is already active".into()));
        }
        match self.receive_message("ui_event")? {
            Request::UiEvent {
                id,
                component,
                event,
                value,
            } => {
                self.active = Some(Active {
                    id,
                    views: 0,
                    ui_updates: 0,
                    finished: false,
                });
                Ok(UiEvent {
                    id,
                    component,
                    event,
                    value,
                })
            }
            other => Err(unexpected("ui_event", "ui_event", &other)),
        }
    }

    /// v7: register or replace the schema of one manifest-declared tab/sidebar id.
    pub fn ui_update(
        &mut self,
        registration: impl Into<String>,
        schema: UiDocument,
    ) -> Result<(), Error> {
        let id = self.active_id("ui_update")?;
        if self.api < 7 {
            return Err(Error::Protocol("ui_update requires API v7".into()));
        }
        if schema.version != UI_SCHEMA_VERSION {
            return Err(Error::Protocol(format!(
                "unsupported UI schema version {}",
                schema.version
            )));
        }
        let updates = self.active.as_ref().map_or(0, |active| active.ui_updates);
        if updates >= MAX_VIEWS {
            return Err(Error::Protocol(format!(
                "UI update limit ({MAX_VIEWS}) exceeded for this invocation"
            )));
        }
        let registration = registration.into();
        if registration.trim().is_empty() {
            return Err(Error::Protocol("UI registration id must not be empty".into()));
        }
        self.send_response(
            &Response::UiUpdate {
                id,
                registration,
                schema,
            },
            "ui_update",
        )?;
        if let Some(active) = self.active.as_mut() {
            active.ui_updates += 1;
        }
        Ok(())
    }

    /// Write-only exchange (`until` is empty). Returns an error if the host
    /// unexpectedly reports received bytes.
    pub fn write(&mut self, tx: &[u8], timeout_ms: u64) -> Result<(), Error> {
        let data = self.exchange_checked(tx, &[], timeout_ms, "write")?;
        if data.is_empty() {
            Ok(())
        } else {
            Err(Error::Protocol(format!(
                "write-only exchange returned {} unexpected bytes",
                data.len()
            )))
        }
    }

    /// Send `tx` and wait until `until` (or an empty timeout reply).
    ///
    /// With an empty `until` this is a write-only exchange whose reply is empty.
    pub fn exchange(&mut self, tx: &[u8], until: &[u8], timeout_ms: u64) -> Result<Vec<u8>, Error> {
        self.exchange_checked(tx, until, timeout_ms, "exchange")
    }

    fn exchange_checked(
        &mut self,
        tx: &[u8],
        until: &[u8],
        timeout_ms: u64,
        context: &'static str,
    ) -> Result<Vec<u8>, Error> {
        let id = self.active_id(context)?;
        if !(1..=MAX_EXCHANGE_MS).contains(&timeout_ms) {
            return Err(Error::Protocol(format!(
                "{context} timeout_ms {timeout_ms} is outside 1..={MAX_EXCHANGE_MS}"
            )));
        }
        if tx.len() > MAX_EXCHANGE_BYTES || until.len() > MAX_EXCHANGE_BYTES {
            return Err(Error::Protocol(format!(
                "{context} payload exceeds {MAX_EXCHANGE_BYTES} bytes per field (tx={}, until={})",
                tx.len(),
                until.len()
            )));
        }
        self.send_response(
            &Response::Exchange {
                id,
                tx: hex::encode(tx),
                until: hex::encode(until),
                timeout_ms,
            },
            context,
        )?;
        let reply_context = match context {
            "write" => "write reply",
            _ => "exchange reply",
        };
        match self.receive_message(reply_context)? {
            Request::Received {
                id: reply_id,
                hex: data,
            } => {
                if reply_id != id {
                    return Err(Error::IdMismatch {
                        context: reply_context,
                        expected: id,
                        actual: reply_id,
                    });
                }
                hex::decode(&data).map_err(|error| {
                    Error::Protocol(format!("invalid hex in {reply_context}: {error}"))
                })
            }
            other => Err(unexpected(reply_context, "received", &other)),
        }
    }

    /// v5 bounded streaming read. An empty host reply means timeout (`None`)
    /// and leaves the serial lease usable for later reads/exchanges.
    pub fn read(&mut self, max_bytes: usize, timeout_ms: u64) -> Result<Option<Vec<u8>>, Error> {
        self.read_with_quiet(max_bytes, timeout_ms, None)
    }

    /// v5 streaming read with an inter-byte quiet window. The host aggregates
    /// binary bytes until `quiet_ms` elapses after the latest byte.
    pub fn read_quiet(
        &mut self,
        max_bytes: usize,
        timeout_ms: u64,
        quiet_ms: u64,
    ) -> Result<Option<Vec<u8>>, Error> {
        if !(1..=MAX_EXCHANGE_MS).contains(&quiet_ms) {
            return Err(Error::Protocol(format!(
                "read quiet_ms {quiet_ms} is outside 1..={MAX_EXCHANGE_MS}"
            )));
        }
        self.read_with_quiet(max_bytes, timeout_ms, Some(quiet_ms))
    }

    fn read_with_quiet(
        &mut self,
        max_bytes: usize,
        timeout_ms: u64,
        quiet_ms: Option<u64>,
    ) -> Result<Option<Vec<u8>>, Error> {
        let id = self.active_id("read")?;
        if !(1..=MAX_READ).contains(&max_bytes) {
            return Err(Error::Protocol(format!(
                "read max_bytes {max_bytes} is outside 1..={MAX_READ}"
            )));
        }
        if !(1..=MAX_EXCHANGE_MS).contains(&timeout_ms) {
            return Err(Error::Protocol(format!(
                "read timeout_ms {timeout_ms} is outside 1..={MAX_EXCHANGE_MS}"
            )));
        }
        self.send_response(
            &Response::Read {
                id,
                max_bytes,
                timeout_ms,
                quiet_ms,
            },
            "read",
        )?;
        match self.receive_message("read reply")? {
            Request::Received {
                id: reply_id,
                hex: data,
            } => {
                if reply_id != id {
                    return Err(Error::IdMismatch {
                        context: "read reply",
                        expected: id,
                        actual: reply_id,
                    });
                }
                let bytes = hex::decode(&data).map_err(|error| {
                    Error::Protocol(format!("invalid hex in read reply: {error}"))
                })?;
                if bytes.len() > max_bytes {
                    return Err(Error::Protocol(format!(
                        "read reply returned {} bytes, exceeding max_bytes {max_bytes}",
                        bytes.len()
                    )));
                }
                if bytes.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(bytes))
                }
            }
            other => Err(unexpected("read reply", "received", &other)),
        }
    }

    /// v6 serial.configure. Returns unread bytes after the optional changes.
    pub fn configure(&mut self, baud: Option<u32>, purge: bool) -> Result<usize, Error> {
        let id = self.active_id("configure")?;
        if self.api < 6 {
            return Err(Error::Protocol("serial.configure requires API v6".into()));
        }
        self.send_response(&Response::Configure { id, baud, purge }, "configure")?;
        match self.receive_message("configure reply")? {
            Request::Configured {
                id: actual,
                waiting,
            } if actual == id => Ok(waiting),
            Request::Configured { id: actual, .. } => Err(Error::IdMismatch {
                context: "configure reply",
                expected: id,
                actual,
            }),
            other => Err(unexpected("configure reply", "configured", &other)),
        }
    }

    pub fn in_waiting(&mut self) -> Result<usize, Error> {
        self.configure(None, false)
    }

    pub fn set_baud_rate(&mut self, baud: u32) -> Result<(), Error> {
        self.configure(Some(baud), false).map(|_| ())
    }

    pub fn reset_input_buffer(&mut self) -> Result<(), Error> {
        self.configure(None, true).map(|_| ())
    }

    /// Request a transaction-scoped DTR and/or RTS change and return the
    /// acknowledged line state.
    pub fn control_lines(
        &mut self,
        dtr: Option<bool>,
        rts: Option<bool>,
    ) -> Result<ControlLines, Error> {
        let id = self.active_id("control_lines")?;
        self.send_response(&Response::Lines { id, dtr, rts }, "control_lines")?;
        match self.receive_message("control_lines reply")? {
            Request::LineState {
                id: reply_id,
                dtr,
                rts,
            } => {
                if reply_id != id {
                    return Err(Error::IdMismatch {
                        context: "control_lines reply",
                        expected: id,
                        actual: reply_id,
                    });
                }
                Ok(ControlLines { dtr, rts })
            }
            other => Err(unexpected("control_lines reply", "line_state", &other)),
        }
    }

    /// Alias for [`Client::control_lines`] matching the wire message name.
    pub fn lines(&mut self, dtr: Option<bool>, rts: Option<bool>) -> Result<ControlLines, Error> {
        self.control_lines(dtr, rts)
    }

    /// Send a validated progress/result panel. Command panels cannot contain
    /// observation notes and at most [`MAX_VIEWS`] panels are allowed.
    pub fn view(&mut self, panel: Panel) -> Result<(), Error> {
        let id = self.active_id("view")?;
        panel
            .validate()
            .map_err(|message| Error::Protocol(format!("invalid panel: {message}")))?;
        if !panel.notes.is_empty() {
            return Err(Error::Protocol(
                "command panels cannot contain observation notes".into(),
            ));
        }
        let views = self.active.as_ref().map_or(0, |active| active.views);
        if views >= MAX_VIEWS {
            return Err(Error::Protocol(format!(
                "view limit ({MAX_VIEWS}) exceeded for this invocation"
            )));
        }
        self.send_response(&Response::View { id, panel }, "view")?;
        if let Some(active) = self.active.as_mut() {
            active.views += 1;
        }
        Ok(())
    }

    /// Finish the active invocation with a successful result.
    pub fn finish(&mut self, output: impl Into<String>) -> Result<(), Error> {
        let id = self.active_id("finish")?;
        let output = output.into();
        self.send_response(&Response::Result { id, output }, "finish")?;
        self.mark_finished();
        Ok(())
    }

    /// Alias for [`Client::finish`] matching the wire message name.
    pub fn result(&mut self, output: impl Into<String>) -> Result<(), Error> {
        self.finish(output)
    }

    /// Finish the active invocation with a structured command error.
    pub fn error(
        &mut self,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Result<(), Error> {
        let id = self.active_id("error")?;
        let code = code.into();
        let message = message.into();
        if code.trim().is_empty() {
            return Err(Error::Protocol("error code must not be empty".into()));
        }
        if message.trim().is_empty() {
            return Err(Error::Protocol("error message must not be empty".into()));
        }
        self.send_response(&Response::Error { id, code, message }, "error")?;
        self.mark_finished();
        Ok(())
    }

    /// The currently active invocation ID, if any.
    pub fn invocation_id(&self) -> Option<u64> {
        self.active.as_ref().map(|active| active.id)
    }

    /// Number of accepted view messages for the active invocation.
    pub fn views_sent(&self) -> usize {
        self.active.as_ref().map_or(0, |active| active.views)
    }

    /// Whether a result or error response has been sent.
    pub fn is_finished(&self) -> bool {
        self.active.as_ref().is_some_and(|active| active.finished)
    }

    /// Declared plugin ID.
    pub fn plugin_id(&self) -> &str {
        &self.plugin
    }

    /// Declared protocol API.
    pub fn api(&self) -> u32 {
        self.api
    }

    /// Access the underlying transport (useful for tests and diagnostics).
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Mutably access the underlying transport.
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    fn active_id(&self, context: &'static str) -> Result<u64, Error> {
        let active = self
            .active
            .as_ref()
            .ok_or_else(|| Error::Protocol(format!("no active invocation before {context}")))?;
        if active.finished {
            return Err(Error::Protocol(format!(
                "invocation already finished before {context}"
            )));
        }
        Ok(active.id)
    }

    fn mark_finished(&mut self) {
        if let Some(active) = self.active.as_mut() {
            active.finished = true;
        }
    }

    fn receive_message(&mut self, context: &'static str) -> Result<Request, Error> {
        let line = match self.transport.read_line(MAX_LINE) {
            Ok(line) => line,
            Err(TransportError::Closed) => return Err(Error::HostClosed { context }),
            Err(error) => return Err(Error::Transport(error)),
        };
        serde_json::from_slice(&line).map_err(|source| Error::InvalidJson { context, source })
    }

    fn send_response(&mut self, response: &Response, context: &'static str) -> Result<(), Error> {
        let bytes = serde_json::to_vec(response).map_err(|source| {
            Error::Protocol(format!("failed to serialize {context} response: {source}"))
        })?;
        let size = bytes.len().saturating_add(1);
        if size > MAX_LINE {
            return Err(Error::OversizeOutgoing {
                context,
                size,
                limit: MAX_LINE,
            });
        }
        self.transport.write_line(&bytes).map_err(Error::Transport)
    }
}

impl Client<StdioTransport> {
    /// Connect using stdin/stdout JSON Lines for the declared plugin ID and API.
    pub fn connect_stdio(plugin: impl Into<String>, api: u32) -> Result<Self, Error> {
        Self::connect(LineTransport::stdio(), plugin, api)
    }
}

fn unexpected(context: &'static str, expected: &'static str, request: &Request) -> Error {
    Error::UnexpectedMessage {
        context,
        expected,
        got: request_kind(request),
    }
}

fn request_kind(request: &Request) -> &'static str {
    match request {
        Request::Hello { .. } => "hello",
        Request::Bind { .. } => "bind",
        Request::Events { .. } => "events",
        Request::LineState { .. } => "line_state",
        Request::Configured { .. } => "configured",
        Request::Received { .. } => "received",
        Request::Invoke { .. } => "invoke",
        Request::UiInit { .. } => "ui_init",
        Request::UiWindowInit { .. } => "ui_window_init",
        Request::UiRect { .. } => "ui_rect",
        Request::UiVisible { .. } => "ui_visible",
        Request::UiCommandResult { .. } => "ui_command_result",
        Request::UiHostState { .. } => "ui_host_state",
        Request::UiHostResult { .. } => "ui_host_result",
        Request::UiPanel { .. } => "ui_panel",
        Request::UiEvent { .. } => "ui_event",
        Request::UiSearch { .. } => "ui_search",
        Request::UiNavigate { .. } => "ui_navigate",
        Request::UiFocus { .. } => "ui_focus",
    }
}
