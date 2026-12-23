# rustcom-plugin-sdk

Synchronous client helpers for standalone Rust plugins that speak RustCOM's
JSON Lines protocol (through API v8) over stdin/stdout. Typed helpers cover
handshake, bind, serial exchange/stream/configure, control lines, panels and
API v7 runtime UI; API v8 `serial_extensions` commands use the same generic
`invoke` / `finish` / `error` path together with the types in
`rustcom-plugin-api`.

The crate depends only on `rustcom-plugin-api` (the wire contract), `serde_json`
and `hex`. It does not depend on `rustcom-plugin-host`, `rustcom-core`, or the
UI, so a plugin package such as `plugin-api + plugin-sdk + examples/xmodem` can
be copied and built independently of the host workspace.

## Lifecycle

For a serial command the host sends:

1. `hello { api, plugin }` -> plugin sends `ready { api, plugin }`.
2. `bind { generation, demo, usb_jtag }` (optional; serial commands only).
3. `invoke { id, command, input }`.

The plugin validates the invocation, sends zero or more `view` panels (at most
8), may request serial operations, and finishes with exactly one `result` or
`error`, then exits. Non-serial commands omit step 2 and call
`Client::invoke` directly after the handshake.

Mixed plugins can call `Client::invoke_with_bind()` after the handshake to get
`(Option<Bind>, Invocation)` for either command type.

## API v6 configuration

Declare `serial.configure` with `serial.exchange`, `serial.stream` and
`serial.control`. During a bound command, `configure(baud, purge)` applies the
optional baud rate, optionally clears input, then returns the unread byte count.
`set_baud_rate`, `reset_input_buffer` and `in_waiting` cover individual operations.
Each invocation allows 256 configuration changes. Queries only consume the shared
262144-operation stream budget. The v6 handshake allows 30 seconds for startup,
within the total command deadline (45 seconds by default).

## Helpers

- `Client::connect(transport, plugin, api)` / `Client::connect_stdio(...)`
  performs the handshake with strict API and plugin ID validation.
- `Client::bind()` returns `Bind { generation, demo, usb_jtag }`.
- `Client::invoke()` returns `Invocation { id, command, input }` and activates
  the ID used for strict host-reply validation.
- `Client::write(tx, timeout_ms)` sends a write-only `exchange` with an empty
  delimiter; the host must reply with an empty `received` message.
- `Client::exchange(tx, until, timeout_ms)` sends HEX-encoded bytes and
  decodes the `received` reply. Each field is bounded to 4096 raw bytes
  (8192 HEX characters, matching the host).
- `Client::read(max_bytes, timeout_ms)` sends the v5 `read` message
  (`max_bytes <= 4096`) and returns `Ok(None)` for an empty HEX timeout reply;
  the serial lease remains usable for subsequent reads/exchanges.
- `Client::control_lines(dtr, rts)` / `Client::lines(...)` sends `lines` and
  validates the `line_state` acknowledgement. (Host still gates the
  `serial.control` capability.)
- `Client::view(panel)` validates panel bounds and notes, caps command views at
  8, and enforces the 64 KiB JSON Line bound.
- `Client::ui_init()` / `Client::ui_event()` / `Client::ui_update()` implement the
  API v7 persistent runtime UI handshake and schema update messages.
- `Client::finish(output)` / `Client::result(output)` sends `result`.
- `Client::error(code, message)` sends `error`.

## API v8 extension commands

There is no extension-specific SDK wrapper: `serial_extensions` lifecycle
commands (`describe`, `preview`, `execute`, `decode`) are ordinary manifest
commands. Connect with the negotiated API (for example `8`), use `invoke()` or
`invoke_with_bind()` (for mixed offline/serial plugins), parse
`Invocation.input` with `rustcom_plugin_api::{SerialExtensionInput,
SerialDecodeInput}`, serialize `SerialPage` / `SerialPreviewResult` /
`SerialExecuteResult` / `SerialDecodeResult` to JSON with `serde_json`, and pass
the string to `finish`. Serial `execute` jobs still use the normal `bind` +
`exchange` / `read` / `configure` methods through the shared host queue.

All outgoing responses are serialized and checked against the 64 KiB line
bound (including the newline) before writing. Incoming host lines are read with
the same bound; failures distinguish closed pipes, truncated lines, oversized
lines, invalid JSON, unexpected message types, mismatched reply IDs, and
invalid arguments.

## Tests

```powershell
cargo test --offline -p rustcom-plugin-sdk
cargo clippy --offline -p rustcom-plugin-sdk --no-deps -- -D warnings
```

See `../../docs/plugin-guide.md` for the full plugin authoring guide and
`examples/xmodem/README.md` for a complete standalone example.
