use rustcom_plugin_api::{MAX_EXCHANGE_MS, MAX_LINE, Panel, Request};
use rustcom_plugin_sdk::{
    Bind, Client, ControlLines, Error, LineTransport, MAX_EXCHANGE_BYTES, MAX_VIEWS, Transport,
    TransportError,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, BufReader, Cursor, Write};
use std::sync::{Arc, Mutex};

enum Frame {
    Line(Vec<u8>),
    Closed,
    Io(String),
}

impl Frame {
    fn request(request: &Request) -> Self {
        Self::Line(serde_json::to_vec(request).unwrap())
    }
}

type SharedOutput = Arc<Mutex<Vec<Vec<u8>>>>;

struct MockTransport {
    frames: VecDeque<Frame>,
    output: SharedOutput,
}

impl MockTransport {
    fn new(frames: Vec<Frame>) -> (Self, SharedOutput) {
        let output = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                frames: frames.into(),
                output: output.clone(),
            },
            output,
        )
    }
}

impl Transport for MockTransport {
    fn read_line(&mut self, limit: usize) -> Result<Vec<u8>, TransportError> {
        let frame = self
            .frames
            .pop_front()
            .expect("test script did not provide another host message");
        match frame {
            Frame::Line(line) => {
                if line.len().saturating_add(1) > limit {
                    Err(TransportError::Oversize { limit })
                } else {
                    Ok(line)
                }
            }
            Frame::Closed => Err(TransportError::Closed),
            Frame::Io(message) => Err(TransportError::Io(io::Error::other(message))),
        }
    }

    fn write_line(&mut self, line: &[u8]) -> Result<(), TransportError> {
        self.output.lock().unwrap().push(line.to_vec());
        Ok(())
    }
}

fn serial_frames(extra: Vec<Frame>, id: u64) -> Vec<Frame> {
    let mut frames = vec![
        Frame::request(&Request::Hello {
            api: 5,
            plugin: "test.plugin".into(),
        }),
        Frame::request(&Request::Bind {
            generation: 1,
            demo: false,
            usb_jtag: false,
        }),
        Frame::request(&Request::Invoke {
            id,
            command: "demo".into(),
            input: String::new(),
        }),
    ];
    frames.extend(extra);
    frames
}

fn connect_serial(extra: Vec<Frame>, id: u64) -> (Client<MockTransport>, SharedOutput) {
    let (transport, output) = MockTransport::new(serial_frames(extra, id));
    let mut client = Client::connect(transport, "test.plugin", 5).expect("handshake");
    assert_eq!(
        client.bind().expect("bind"),
        Bind {
            generation: 1,
            demo: false,
            usb_jtag: false
        }
    );
    let invocation = client.invoke().expect("invoke");
    assert_eq!(invocation.id, id);
    assert_eq!(invocation.command, "demo");
    (client, output)
}

fn output_lines(output: &SharedOutput) -> Vec<Vec<u8>> {
    output.lock().unwrap().clone()
}

fn output_json(output: &SharedOutput, index: usize) -> Value {
    let lines = output_lines(output);
    serde_json::from_slice(&lines[index]).expect("plugin output is valid JSON")
}

fn assert_output(output: &SharedOutput, index: usize, expected: Value) {
    assert_eq!(output_json(output, index), expected);
}

#[derive(Clone)]
struct SharedWriter(Arc<Mutex<Vec<u8>>>);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn line_transport_enforces_bounded_framing_both_directions() {
    let exact_payload = vec![b'a'; MAX_LINE - 1];
    let mut input = exact_payload.clone();
    input.push(b'\n');
    input.extend_from_slice(b"second\n");
    let shared = Arc::new(Mutex::new(Vec::new()));
    let mut transport = LineTransport::new(
        BufReader::new(Cursor::new(input)),
        SharedWriter(shared.clone()),
    );
    assert_eq!(transport.read_line(MAX_LINE).unwrap(), exact_payload);
    assert_eq!(transport.read_line(MAX_LINE).unwrap(), b"second");
    assert!(matches!(
        transport.read_line(MAX_LINE),
        Err(TransportError::Closed)
    ));

    // One byte beyond the 64 KiB bound is rejected while including the newline.
    let mut oversized = vec![b'a'; MAX_LINE];
    oversized.push(b'\n');
    let mut transport = LineTransport::new(
        BufReader::new(Cursor::new(oversized)),
        SharedWriter(shared.clone()),
    );
    assert!(matches!(
        transport.read_line(MAX_LINE),
        Err(TransportError::Oversize { limit }) if limit == MAX_LINE
    ));

    // Partial lines report incomplete framing rather than silently accepting EOF.
    let mut transport = LineTransport::new(
        BufReader::new(Cursor::new(b"partial".to_vec())),
        SharedWriter(shared.clone()),
    );
    assert!(matches!(
        transport.read_line(MAX_LINE),
        Err(TransportError::Incomplete { bytes: 7 })
    ));

    // Outgoing lines include the newline in the same bound.
    let shared = Arc::new(Mutex::new(Vec::new()));
    let mut transport = LineTransport::with_limit(
        BufReader::new(Cursor::new(Vec::new())),
        SharedWriter(shared.clone()),
        8,
    );
    transport.write_line(b"1234567").unwrap();
    assert_eq!(&*shared.lock().unwrap(), b"1234567\n");
    assert!(matches!(
        transport.write_line(b"12345678"),
        Err(TransportError::Oversize { limit: 8 })
    ));
    assert_eq!(&*shared.lock().unwrap(), b"1234567\n");
    assert!(matches!(
        transport.write_line(b"bad\n"),
        Err(TransportError::Io(_))
    ));
}

#[test]
fn handshake_validates_declared_api_plugin_and_message_types() {
    let (transport, output) = MockTransport::new(serial_frames(Vec::new(), 42));
    let mut client = Client::connect(transport, "test.plugin", 5).expect("handshake");
    assert_eq!(client.api(), 5);
    assert_eq!(client.plugin_id(), "test.plugin");
    assert_output(
        &output,
        0,
        json!({"type":"ready","api":5,"plugin":"test.plugin"}),
    );
    assert_eq!(output_lines(&output).len(), 1);

    assert_eq!(
        client.bind().unwrap(),
        Bind {
            generation: 1,
            demo: false,
            usb_jtag: false
        }
    );
    let invocation = client.invoke().unwrap();
    assert_eq!(invocation.id, 42);
    assert_eq!(client.invocation_id(), Some(42));
    assert!(!client.is_finished());
    assert!(matches!(
        client.invoke(),
        Err(Error::Protocol(message)) if message.contains("already active")
    ));

    for hello in [
        Request::Hello {
            api: 4,
            plugin: "test.plugin".into(),
        },
        Request::Hello {
            api: 5,
            plugin: "other.plugin".into(),
        },
    ] {
        let (transport, output) = MockTransport::new(vec![Frame::request(&hello)]);
        let error = Client::connect(transport, "test.plugin", 5)
            .err()
            .expect("handshake rejection");
        assert!(
            matches!(error, Error::Protocol(ref message) if message.contains("handshake mismatch")),
            "{error}"
        );
        assert!(output_lines(&output).is_empty());
    }

    let wrong_type = Request::Bind {
        generation: 1,
        demo: false,
        usb_jtag: false,
    };
    let (transport, output) = MockTransport::new(vec![Frame::request(&wrong_type)]);
    let error = Client::connect(transport, "test.plugin", 5)
        .err()
        .expect("wrong handshake type");
    assert!(matches!(
        error,
        Error::UnexpectedMessage {
            context: "handshake",
            expected: "hello",
            got: "bind"
        }
    ));
    assert!(output_lines(&output).is_empty());

    let (transport, _) = MockTransport::new(Vec::new());
    assert!(matches!(
        Client::connect(transport, "  ", 5),
        Err(Error::Protocol(message)) if message.contains("must not be empty")
    ));
}

#[test]
fn bind_and_invoke_reject_wrong_types() {
    let hello = Request::Hello {
        api: 5,
        plugin: "test.plugin".into(),
    };
    let received = Request::Received {
        id: 1,
        hex: String::new(),
    };
    let (transport, _) =
        MockTransport::new(vec![Frame::request(&hello), Frame::request(&received)]);
    let mut client = Client::connect(transport, "test.plugin", 5).unwrap();
    assert!(matches!(
        client.bind(),
        Err(Error::UnexpectedMessage {
            context: "bind",
            expected: "bind",
            got: "received"
        })
    ));

    let (transport, _) =
        MockTransport::new(vec![Frame::request(&hello), Frame::request(&received)]);
    let mut client = Client::connect(transport, "test.plugin", 5).unwrap();
    assert!(matches!(
        client.invoke(),
        Err(Error::UnexpectedMessage {
            context: "invoke",
            expected: "invoke",
            got: "received"
        })
    ));
}

#[test]
fn exchange_write_and_reply_validation() {
    let (mut client, output) = connect_serial(
        vec![
            Frame::request(&Request::Received {
                id: 7,
                hex: "0102ff".into(),
            }),
            Frame::request(&Request::Received {
                id: 7,
                hex: String::new(),
            }),
            Frame::request(&Request::Received {
                id: 8,
                hex: "00".into(),
            }),
            Frame::request(&Request::Received {
                id: 7,
                hex: "00".into(),
            }),
            Frame::request(&Request::LineState {
                id: 7,
                dtr: true,
                rts: false,
            }),
            Frame::request(&Request::Received {
                id: 7,
                hex: "zz".into(),
            }),
            Frame::Closed,
        ],
        7,
    );
    assert_eq!(output_lines(&output).len(), 1);

    assert_eq!(
        client.exchange(b"hi", b"\n", 1234).unwrap(),
        vec![1, 2, 0xff]
    );
    assert_output(
        &output,
        1,
        json!({"type":"exchange","id":7,"tx":"6869","until":"0a","timeout_ms":1234}),
    );

    client.write(b"!", 500).unwrap();
    assert_output(
        &output,
        2,
        json!({"type":"exchange","id":7,"tx":"21","until":"","timeout_ms":500}),
    );

    let error = client.exchange(b"a", b"", 100).unwrap_err();
    assert!(matches!(
        error,
        Error::IdMismatch {
            context: "exchange reply",
            expected: 7,
            actual: 8
        }
    ));

    let error = client.write(b"b", 100).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("unexpected bytes")),
        "{error}"
    );

    let error = client.exchange(b"c", b"", 100).unwrap_err();
    assert!(matches!(
        error,
        Error::UnexpectedMessage {
            context: "exchange reply",
            expected: "received",
            got: "line_state"
        }
    ));

    let error = client.exchange(b"d", b"", 100).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("invalid hex")),
        "{error}"
    );

    let error = client.exchange(b"e", b"", 100).unwrap_err();
    assert!(matches!(
        error,
        Error::HostClosed {
            context: "exchange reply"
        }
    ));

    let before = output_lines(&output).len();
    let too_large = vec![0u8; MAX_EXCHANGE_BYTES + 1];
    let error = client.exchange(&too_large, b"", 100).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("payload exceeds")),
        "{error}"
    );
    let error = client.exchange(b"", &too_large, 100).unwrap_err();
    assert!(matches!(error, Error::Protocol(_)));
    let error = client.exchange(b"", b"", 0).unwrap_err();
    assert!(matches!(error, Error::Protocol(_)));
    let error = client.exchange(b"", b"", MAX_EXCHANGE_MS + 1).unwrap_err();
    assert!(matches!(error, Error::Protocol(_)));
    assert_eq!(output_lines(&output).len(), before);
}

#[test]
fn read_timeout_empty_reply_keeps_lease_usable_and_validates_bounds() {
    let (mut client, output) = connect_serial(
        vec![
            Frame::request(&Request::Received {
                id: 11,
                hex: String::new(),
            }),
            Frame::request(&Request::Received {
                id: 11,
                hex: "6f6b".into(),
            }),
            Frame::request(&Request::Received {
                id: 11,
                hex: "00ff1a".into(),
            }),
            Frame::request(&Request::Received {
                id: 11,
                hex: "0102030405".into(),
            }),
            Frame::request(&Request::LineState {
                id: 11,
                dtr: false,
                rts: true,
            }),
            Frame::request(&Request::Received {
                id: 12,
                hex: "00".into(),
            }),
        ],
        11,
    );

    // Empty received HEX is the v5 read timeout signal.
    assert_eq!(client.read(16, 250).unwrap(), None);
    assert_output(
        &output,
        1,
        json!({"type":"read","id":11,"max_bytes":16,"timeout_ms":250}),
    );

    // The invocation/lease remains usable after a timed-out read.
    assert_eq!(client.exchange(b"x", b"\n", 1000).unwrap(), b"ok");
    assert_output(
        &output,
        2,
        json!({"type":"exchange","id":11,"tx":"78","until":"0a","timeout_ms":1000}),
    );

    assert_eq!(client.read(16, 100).unwrap(), Some(vec![0, 0xff, 0x1a]));
    let error = client.read(2, 100).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("exceeding max_bytes 2")),
        "{error}"
    );

    let before = output_lines(&output).len();
    for (max_bytes, timeout_ms) in [(0, 100), (4097, 100), (16, 0), (16, MAX_EXCHANGE_MS + 1)] {
        let error = client.read(max_bytes, timeout_ms).unwrap_err();
        assert!(matches!(error, Error::Protocol(_)), "{error}");
    }
    assert_eq!(output_lines(&output).len(), before);

    let error = client.read(16, 100).unwrap_err();
    assert!(matches!(
        error,
        Error::UnexpectedMessage {
            context: "read reply",
            expected: "received",
            got: "line_state"
        }
    ));
    let error = client.read(16, 100).unwrap_err();
    assert!(matches!(
        error,
        Error::IdMismatch {
            context: "read reply",
            expected: 11,
            actual: 12
        }
    ));
}

#[test]
fn control_lines_roundtrip_and_validation() {
    let (mut client, output) = connect_serial(
        vec![
            Frame::request(&Request::LineState {
                id: 3,
                dtr: true,
                rts: false,
            }),
            Frame::request(&Request::LineState {
                id: 3,
                dtr: false,
                rts: true,
            }),
            Frame::request(&Request::Received {
                id: 3,
                hex: String::new(),
            }),
            Frame::request(&Request::LineState {
                id: 4,
                dtr: false,
                rts: false,
            }),
        ],
        3,
    );

    assert_eq!(
        client.control_lines(Some(true), None).unwrap(),
        ControlLines {
            dtr: true,
            rts: false
        }
    );
    assert_output(&output, 1, json!({"type":"lines","id":3,"dtr":true}));

    assert!(client.lines(None, Some(true)).unwrap().rts);
    assert_output(&output, 2, json!({"type":"lines","id":3,"rts":true}));

    let error = client.lines(Some(false), Some(false)).unwrap_err();
    assert!(matches!(
        error,
        Error::UnexpectedMessage {
            context: "control_lines reply",
            expected: "line_state",
            got: "received"
        }
    ));

    let error = client.control_lines(Some(false), None).unwrap_err();
    assert!(matches!(
        error,
        Error::IdMismatch {
            context: "control_lines reply",
            expected: 3,
            actual: 4
        }
    ));
}

fn test_panel(step: usize) -> Panel {
    Panel {
        title: "Progress".into(),
        rows: vec![["Step".into(), step.to_string()]],
        logs: vec![],
        notes: vec![],
    }
}

#[test]
fn views_are_validated_capped_and_finish_sends_result() {
    let (mut client, output) = connect_serial(Vec::new(), 5);

    let mut invalid = test_panel(0);
    invalid.title = "x".repeat(257);
    let error = client.view(invalid).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("invalid panel")),
        "{error}"
    );
    assert_eq!(output_lines(&output).len(), 1);

    let mut annotated = test_panel(0);
    annotated.notes.push(rustcom_plugin_api::Note {
        first: 1,
        last: 2,
        start: 0,
        end: 1,
        text: "note".into(),
    });
    let error = client.view(annotated).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("observation notes")),
        "{error}"
    );
    assert_eq!(output_lines(&output).len(), 1);

    // A valid panel can still exceed the 64 KiB line bound after JSON escaping.
    let escaped = "\"".repeat(512);
    let oversized_panel = Panel {
        title: "Too large".into(),
        rows: vec![[escaped.clone(), escaped.clone()]; 32],
        logs: vec![],
        notes: vec![],
    };
    let error = client.view(oversized_panel).unwrap_err();
    assert!(
        matches!(
            error,
            Error::OversizeOutgoing {
                context: "view",
                limit: MAX_LINE,
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(output_lines(&output).len(), 1);
    assert_eq!(client.views_sent(), 0);

    for step in 0..MAX_VIEWS {
        client.view(test_panel(step)).unwrap();
    }
    assert_eq!(client.views_sent(), MAX_VIEWS);
    assert_eq!(output_lines(&output).len(), 1 + MAX_VIEWS);
    assert_output(
        &output,
        1,
        json!({"type":"view","id":5,"panel":{"title":"Progress","rows":[["Step","0"]],"logs":[],"notes":[]}}),
    );
    let error = client.view(test_panel(99)).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("view limit (8) exceeded")),
        "{error}"
    );
    assert_eq!(output_lines(&output).len(), 1 + MAX_VIEWS);

    client.finish("done").unwrap();
    assert!(client.is_finished());
    assert_output(
        &output,
        1 + MAX_VIEWS,
        json!({"type":"result","id":5,"output":"done"}),
    );
    let error = client.view(test_panel(100)).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("already finished")),
        "{error}"
    );
    assert!(matches!(
        client.exchange(b"", b"", 1),
        Err(Error::Protocol(message)) if message.contains("already finished")
    ));
    assert!(matches!(
        client.finish("again"),
        Err(Error::Protocol(message)) if message.contains("already finished")
    ));
    assert!(matches!(
        client.error("code", "message"),
        Err(Error::Protocol(message)) if message.contains("already finished")
    ));
}

#[test]
fn oversized_result_and_error_helpers_do_not_claim_completion() {
    let (mut client, output) = connect_serial(Vec::new(), 5);
    let error = client.finish("x".repeat(MAX_LINE)).unwrap_err();
    assert!(matches!(
        error,
        Error::OversizeOutgoing {
            context: "finish",
            limit: MAX_LINE,
            ..
        }
    ));
    assert!(!client.is_finished());
    assert_eq!(output_lines(&output).len(), 1);

    client.result("alias ok").unwrap();
    assert!(client.is_finished());
    assert_output(
        &output,
        1,
        json!({"type":"result","id":5,"output":"alias ok"}),
    );

    let (mut client, output) = connect_serial(Vec::new(), 9);
    assert!(matches!(
        client.error("", "message"),
        Err(Error::Protocol(_))
    ));
    assert!(matches!(
        client.error("code", "  "),
        Err(Error::Protocol(_))
    ));
    assert_eq!(output_lines(&output).len(), 1);
    assert!(!client.is_finished());
    client.error("demo_error", "invalid arguments").unwrap();
    assert!(client.is_finished());
    assert_output(
        &output,
        1,
        json!({"type":"error","id":9,"code":"demo_error","message":"invalid arguments"}),
    );
}

#[test]
fn host_closed_invalid_json_oversize_and_io_errors_are_reported() {
    let (transport, _) = MockTransport::new(vec![Frame::Closed]);
    let error = Client::connect(transport, "test.plugin", 5).err().unwrap();
    assert!(matches!(
        error,
        Error::HostClosed {
            context: "handshake"
        }
    ));

    let (transport, _) = MockTransport::new(vec![Frame::Line(b"{\"type\":".to_vec())]);
    let error = Client::connect(transport, "test.plugin", 5).err().unwrap();
    assert!(matches!(
        error,
        Error::InvalidJson {
            context: "handshake",
            ..
        }
    ));

    let (transport, _) = MockTransport::new(vec![Frame::Line(vec![b'a'; MAX_LINE])]);
    let error = Client::connect(transport, "test.plugin", 5).err().unwrap();
    assert!(matches!(
        error,
        Error::Transport(TransportError::Oversize { limit }) if limit == MAX_LINE
    ));

    let (transport, _) = MockTransport::new(vec![Frame::Io("broken pipe".into())]);
    let error = Client::connect(transport, "test.plugin", 5).err().unwrap();
    assert!(matches!(error, Error::Transport(TransportError::Io(_))));
    assert!(error.to_string().contains("broken pipe"));
}

#[test]
fn configure_checks_version_and_reply_id() {
    let (mut old, output) = connect_serial(vec![], 9);
    assert!(matches!(old.in_waiting(), Err(Error::Protocol(_))));
    assert_eq!(output_lines(&output).len(), 1);
    let mut frames = serial_frames(
        vec![
            Frame::request(&Request::Configured { id: 9, waiting: 77 }),
            Frame::request(&Request::Configured { id: 9, waiting: 0 }),
            Frame::request(&Request::Configured { id: 8, waiting: 1 }),
        ],
        9,
    );
    frames[0] = Frame::request(&Request::Hello {
        api: 6,
        plugin: "test.plugin".into(),
    });
    let (transport, output) = MockTransport::new(frames);
    let mut client = Client::connect(transport, "test.plugin", 6).unwrap();
    let (bind, invocation) = client.invoke_with_bind().unwrap();
    assert!(bind.is_some());
    assert_eq!(invocation.id, 9);
    assert_eq!(client.in_waiting().unwrap(), 77);
    assert_eq!(client.configure(Some(921600), true).unwrap(), 0);
    assert_output(&output, 1, json!({"type":"configure","id":9,"purge":false}));
    assert_output(
        &output,
        2,
        json!({"type":"configure","id":9,"baud":921600,"purge":true}),
    );
    assert!(matches!(
        client.reset_input_buffer(),
        Err(Error::IdMismatch {
            expected: 9,
            actual: 8,
            ..
        })
    ));
}

#[test]
fn mixed_plugin_accepts_offline_invocation_without_bind() {
    let mut frames = serial_frames(vec![], 41);
    frames.remove(1);
    let (transport, _) = MockTransport::new(frames);
    let mut client = Client::connect(transport, "test.plugin", 5).unwrap();
    let (bind, invocation) = client.invoke_with_bind().unwrap();
    assert!(bind.is_none());
    assert_eq!(invocation.id, 41);
    client.finish("ok").unwrap();
}
