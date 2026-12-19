//! Errors reported by the plugin SDK.
use crate::transport::TransportError;
use std::fmt;

/// A host-channel, framing, protocol, or argument validation error.
#[derive(Debug)]
pub enum Error {
    /// The host closed stdin while a message was expected.
    HostClosed { context: &'static str },
    /// The underlying line transport failed.
    Transport(TransportError),
    /// The host line was not valid JSON for the expected request type.
    InvalidJson {
        context: &'static str,
        source: serde_json::Error,
    },
    /// A serialized plugin response would exceed the 64 KiB line bound.
    OversizeOutgoing {
        context: &'static str,
        size: usize,
        limit: usize,
    },
    /// A different host message type arrived than the protocol step expects.
    UnexpectedMessage {
        context: &'static str,
        expected: &'static str,
        got: &'static str,
    },
    /// The host reply carried an invocation ID different from the active one.
    IdMismatch {
        context: &'static str,
        expected: u64,
        actual: u64,
    },
    /// Invalid SDK arguments, payloads, or lifecycle state.
    Protocol(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HostClosed { context } => {
                write!(f, "host closed the connection while waiting for {context}")
            }
            Self::Transport(error) => write!(f, "{error}"),
            Self::InvalidJson { context, source } => {
                write!(f, "invalid host message during {context}: {source}")
            }
            Self::OversizeOutgoing {
                context,
                size,
                limit,
            } => write!(
                f,
                "outgoing {context} response is {size} bytes including newline, exceeding the {limit}-byte line bound"
            ),
            Self::UnexpectedMessage {
                context,
                expected,
                got,
            } => write!(
                f,
                "unexpected host message during {context}: expected {expected}, got {got}"
            ),
            Self::IdMismatch {
                context,
                expected,
                actual,
            } => write!(
                f,
                "host reply ID mismatch during {context}: expected {expected}, got {actual}"
            ),
            Self::Protocol(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::InvalidJson { source, .. } => Some(source),
            _ => None,
        }
    }
}
