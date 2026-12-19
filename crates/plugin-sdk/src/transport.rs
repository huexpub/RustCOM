//! Session framing: bounded JSON Lines on stdin/stdout.
use rustcom_plugin_api::MAX_LINE;
use std::fmt;
use std::io::{self, BufRead, BufReader, StdinLock, StdoutLock, Write};

/// A bounded line-oriented transport failure.
#[derive(Debug)]
pub enum TransportError {
    /// The peer closed the stream before sending a line.
    Closed,
    /// End of stream arrived before the line terminator.
    Incomplete { bytes: usize },
    /// A line would exceed the configured 64 KiB limit (including `\n`).
    Oversize { limit: usize },
    /// Underlying pipe or writer failure.
    Io(io::Error),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("line transport closed"),
            Self::Incomplete { bytes } => {
                write!(
                    f,
                    "line transport ended after {bytes} bytes without a newline"
                )
            }
            Self::Oversize { limit } => {
                write!(f, "line exceeds the {limit}-byte bound (including newline)")
            }
            Self::Io(error) => write!(f, "line transport I/O error: {error}"),
        }
    }
}

impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for TransportError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Raw bounded line transport used by the protocol client.
///
/// `read_line(limit)` returns one complete line without its trailing `\n` and
/// rejects lines whose length including `\n` would exceed `limit`.
/// `write_line(line)` appends `\n`, flushes, and enforces the transport bound.
pub trait Transport {
    fn read_line(&mut self, limit: usize) -> Result<Vec<u8>, TransportError>;
    fn write_line(&mut self, line: &[u8]) -> Result<(), TransportError>;
}

/// Generic testable transport over any buffered reader and writer.
pub struct LineTransport<R, W> {
    input: R,
    output: W,
    max_line: usize,
}

impl<R: BufRead, W: Write> LineTransport<R, W> {
    /// Create a transport bounded to [`MAX_LINE`] (64 KiB including newline).
    pub fn new(input: R, output: W) -> Self {
        Self {
            input,
            output,
            max_line: MAX_LINE,
        }
    }

    /// Override the bound for focused tests or smaller framing.
    pub fn with_limit(input: R, output: W, max_line: usize) -> Self {
        Self {
            input,
            output,
            max_line,
        }
    }

    /// Recover the underlying reader and writer.
    pub fn into_inner(self) -> (R, W) {
        (self.input, self.output)
    }
}

impl<R: BufRead, W: Write> Transport for LineTransport<R, W> {
    fn read_line(&mut self, limit: usize) -> Result<Vec<u8>, TransportError> {
        let limit = limit.min(self.max_line);
        let mut line = Vec::new();
        loop {
            let available = self.input.fill_buf().map_err(TransportError::Io)?;
            if available.is_empty() {
                if line.is_empty() {
                    return Err(TransportError::Closed);
                }
                return Err(TransportError::Incomplete { bytes: line.len() });
            }
            if let Some(index) = available.iter().position(|&byte| byte == b'\n') {
                let take = index + 1;
                let total = line.len().saturating_add(take);
                if total > limit {
                    return Err(TransportError::Oversize { limit });
                }
                line.extend_from_slice(&available[..take]);
                self.input.consume(take);
                line.pop(); // strip the line terminator
                return Ok(line);
            }
            let remaining = limit.saturating_sub(line.len());
            if available.len() >= remaining {
                return Err(TransportError::Oversize { limit });
            }
            let take = available.len();
            line.extend_from_slice(available);
            self.input.consume(take);
        }
    }

    fn write_line(&mut self, line: &[u8]) -> Result<(), TransportError> {
        let size = line.len().saturating_add(1);
        if size > self.max_line {
            return Err(TransportError::Oversize {
                limit: self.max_line,
            });
        }
        if line.contains(&b'\n') {
            return Err(TransportError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "line payload must not contain a raw newline",
            )));
        }
        self.output.write_all(line).map_err(TransportError::Io)?;
        self.output.write_all(b"\n").map_err(TransportError::Io)?;
        self.output.flush().map_err(TransportError::Io)
    }
}

/// The standard stdin/stdout transport for an independent plugin executable.
pub type StdioTransport = LineTransport<BufReader<StdinLock<'static>>, StdoutLock<'static>>;

impl StdioTransport {
    /// Lock stdin and stdout for the lifetime of the plugin process.
    pub fn stdio() -> Self {
        Self::new(BufReader::new(io::stdin().lock()), io::stdout().lock())
    }
}
