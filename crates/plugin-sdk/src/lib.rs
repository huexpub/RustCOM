//! Synchronous JSON Lines client helpers for independent RustCOM plugin
//! executables (protocol API through v8; typed helpers through serial/configure
//! helpers and API v7 runtime UI; API v8 extension commands use generic
//! `invoke` / `finish` / `error`).
//!
//! The SDK depends only on [`rustcom_plugin_api`] (wire contract) and framing
//! primitives. It never links the host, UI, or serial core. Transport framing
//! lives in [`transport`] and the protocol state machine lives in [`client`].
//!
//! ```no_run
//! use rustcom_plugin_sdk::{Client, MAX_VIEWS};
//! use rustcom_plugin_api::Panel;
//!
//! fn main() -> Result<(), String> {
//!     let mut client = Client::connect_stdio("example.plugin", 5)
//!         .map_err(|error| format!("handshake failed: {error}"))?;
//!     let bind = client.bind().map_err(|error| format!("bind failed: {error}"))?;
//!     let invocation = client.invoke().map_err(|error| format!("invoke failed: {error}"))?;
//!     if bind.demo {
//!         client.error("example.demo", "simulated loopback is unsupported")
//!             .map_err(|error| format!("error response failed: {error}"))?;
//!         return Ok(());
//!     }
//!     client.view(Panel {
//!         title: "Example".into(),
//!         rows: vec![["状态".into(), "运行中".into()]],
//!         ..Panel::default()
//!     }).map_err(|error| format!("view failed: {error}"))?;
//!     let _ = MAX_VIEWS;
//!     let reply = client.write(b"\x01", 1_000)
//!         .map_err(|error| format!("write failed: {error}"))?;
//!     let read = client.read(64, 250)
//!         .map_err(|error| format!("read failed: {error}"))?;
//!     let _ = (invocation.id, reply, read);
//!     client.finish("done").map_err(|error| format!("result failed: {error}"))
//! }
//! ```
//!
//! See `README.md` and `examples/xmodem` for a complete sender/receiver that
//! uses write-only exchanges and v5 streaming reads.
pub mod client;
pub mod error;
pub mod transport;

pub use client::{
    Bind, Client, ControlLines, Invocation, MAX_EXCHANGE_BYTES, MAX_VIEWS, UiEvent, UiInit,
};
pub use error::Error;
pub use transport::{LineTransport, StdioTransport, Transport, TransportError};
