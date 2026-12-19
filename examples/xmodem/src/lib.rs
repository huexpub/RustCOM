//! XMODEM-CRC protocol core and local-file helpers for the `rustcom.xmodem`
//! development-tool example plugin.
//!
//! The protocol module is independent of the host/SDK (it talks to a small
//! [`protocol::Link`] trait so tests can use a deterministic mock peer), while
//! the binary wires it to `rustcom-plugin-sdk` for API v5 serial exchange and
//! streaming reads.
pub mod args;
pub mod files;
pub mod protocol;
