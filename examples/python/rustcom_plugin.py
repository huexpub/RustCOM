"""Reusable stdlib-only RustCOM plugin client over stdin/stdout JSON Lines.

This module implements the plugin side of RustCOM's process protocol for API
v2 through v6: hello/ready handshake, optional bind metadata, invoke, serial
exchange/write/read, control lines, view panels, and result/error completion.
The transport (bounded 64 KiB JSON Lines on stdio or injected streams) is kept
separate from protocol state in ``JsonLines`` and ``PluginClient``.

Assessment: RustCOM does not bundle or embed a Python runtime. Optional Python
plugins package themselves as a standalone executable (for example with
PyInstaller via ``package.ps1``), while native plugins use
``rustcom-plugin-sdk``. Keeping this helper stdlib-only means a packaged
plugin needs no external Python packages.
"""
import json
import sys
from typing import NamedTuple

MAX_LINE = 65536
MAX_READ = 4096
MAX_EXCHANGE_MS = 240000
MAX_EXCHANGE_HEX = 8192
MAX_VIEWS = 8
DEFAULT_TIMEOUT_MS = 1000


class ProtocolError(ValueError):
    """Framing, host reply validation, argument, or lifecycle error."""


class LineState(NamedTuple):
    """Resulting DTR/RTS state acknowledged by the host."""

    dtr: bool
    rts: bool


def _is_int(value):
    return isinstance(value, int) and not isinstance(value, bool)


def _check_timeout(timeout_ms, context):
    if not _is_int(timeout_ms) or not 1 <= timeout_ms <= MAX_EXCHANGE_MS:
        raise ProtocolError(f'{context} timeout_ms must be 1..{MAX_EXCHANGE_MS}')


def _decode_hex(value, context):
    if not isinstance(value, str):
        raise ProtocolError(f'{context} reply hex must be a string')
    if len(value) % 2 != 0 or any(
        char not in '0123456789abcdefABCDEF' for char in value
    ):
        raise ProtocolError(f'invalid hex in {context} reply')
    try:
        return bytes.fromhex(value)
    except ValueError as error:
        raise ProtocolError(f'invalid hex in {context} reply: {error}') from error


class JsonLines:
    """Bounded JSON Lines framing over byte streams (default stdin/stdout)."""

    def __init__(self, reader=None, writer=None):
        self.reader = sys.stdin.buffer if reader is None else reader
        self.writer = sys.stdout.buffer if writer is None else writer

    def receive(self):
        line = self.reader.readline(MAX_LINE + 1)
        if not line:
            raise ProtocolError(
                'missing or oversized host message: host closed the pipe'
            )
        if len(line) > MAX_LINE or not line.endswith(b'\n'):
            raise ProtocolError(
                'missing or oversized host message '
                f'(limit {MAX_LINE} bytes including newline, got {len(line)})'
            )
        try:
            message = json.loads(line)
        except ValueError as error:
            raise ProtocolError(f'invalid JSON from host: {error}') from error
        if not isinstance(message, dict) or not isinstance(
            message.get('type'), str
        ):
            raise ProtocolError(
                'host message must be a JSON object with a string type'
            )
        return message

    def send(self, kind, **fields):
        try:
            payload = json.dumps(
                dict(type=kind, **fields), separators=(',', ':')
            ).encode()
        except (TypeError, ValueError) as error:
            raise ProtocolError(
                f'cannot serialize {kind} message: {error}'
            ) from error
        if len(payload) + 1 > MAX_LINE:
            raise ProtocolError('message too large')
        self.writer.write(payload + b'\n')
        self.writer.flush()


class PluginClient:
    """Synchronous RustCOM JSON Lines client for one plugin invocation.

    For a serial command call ``connect``, ``bind`` and ``invoke`` in order;
    non-serial commands skip ``bind``. Use ``exchange``/``write``/``read``/
    ``configure``/``lines``/``view`` while the command runs, then finish with exactly one
    ``result`` or ``error`` and exit.
    """

    def __init__(self, plugin, api, reader=None, writer=None):
        if not isinstance(plugin, str) or not plugin.strip():
            raise ProtocolError('plugin id must be a non-empty string')
        if not _is_int(api) or api < 1:
            raise ProtocolError('api must be a positive integer')
        self.plugin = plugin
        self.api = api
        self.link = JsonLines(reader, writer)
        self.id = None
        self._pending_invoke = None
        self._views = 0
        self._finished = False

    @classmethod
    def connect(cls, plugin, api, reader=None, writer=None):
        """Construct a client and perform the hello/ready handshake."""
        client = cls(plugin, api, reader, writer)
        client.handshake()
        return client

    def handshake(self):
        message = self.link.receive()
        got_type = message.get('type')
        if got_type != 'hello':
            raise ProtocolError(f'expected hello, got {got_type!r}')
        if message.get('api') != self.api or message.get('plugin') != self.plugin:
            raise ProtocolError(
                'wrong protocol or plugin: '
                f'expected api {self.api} plugin {self.plugin!r}, '
                f'got api {message.get("api")!r} '
                f'plugin {message.get("plugin")!r}'
            )
        self.link.send('ready', api=self.api, plugin=self.plugin)
        return self

    def _receive_expected(self, kind, expected_id=None):
        message = self.link.receive()
        got = message.get('type')
        if got != kind:
            raise ProtocolError(f'expected {kind}, got {got!r}')
        if expected_id is not None:
            reply_id = message.get('id')
            if not _is_int(reply_id) or reply_id != expected_id:
                raise ProtocolError(
                    f'reply id mismatch: expected {expected_id}, got {reply_id!r}'
                )
        return message

    def bind(self):
        """Read the optional bind metadata sent for serial commands."""
        return self._receive_expected('bind')

    def bind_optional(self):
        """Return the bind dictionary or retain an offline invoke for invoke()."""
        if self.id is not None and not self._finished:
            raise ProtocolError('an invocation is already active')
        if self._pending_invoke is not None:
            return None
        message = self.link.receive()
        if message['type'] == 'bind':
            return message
        if message['type'] != 'invoke':
            raise ProtocolError(f"expected bind or invoke, got {message['type']!r}")
        self._pending_invoke = message
        return None

    def event(self):
        """Read an observer batch, or retain the first command for invoke()."""
        if self._pending_invoke is not None:
            return None
        message = self.link.receive()
        if message['type'] == 'invoke':
            self._pending_invoke = message
            return None
        if message['type'] != 'events':
            raise ProtocolError('expected events or invoke')
        return message

    def invoke(self):
        """Read the invocation and activate its request ID."""
        if self.id is not None and not self._finished:
            raise ProtocolError('an invocation is already active')
        message = self._pending_invoke
        self._pending_invoke = None
        if message is None:
            message = self._receive_expected('invoke')
        request_id = message.get('id')
        if not _is_int(request_id):
            raise ProtocolError(f'invoke id must be an integer, got {request_id!r}')
        self.id = request_id
        self._views = 0
        self._finished = False
        return message

    def _active_id(self, context):
        if self.id is None:
            raise ProtocolError(f'no active invocation for {context}')
        if self._finished:
            raise ProtocolError(f'invocation already finished before {context}')
        return self.id

    def _exchange(self, tx, until, timeout_ms, context):
        request_id = self._active_id(context)
        if not isinstance(tx, (bytes, bytearray)) or not isinstance(
            until, (bytes, bytearray)
        ):
            raise ProtocolError('exchange tx/until must be bytes')
        _check_timeout(timeout_ms, context)
        tx_hex = bytes(tx).hex()
        until_hex = bytes(until).hex()
        if len(tx_hex) > MAX_EXCHANGE_HEX or len(until_hex) > MAX_EXCHANGE_HEX:
            raise ProtocolError(
                f'{context} payload exceeds 4096 bytes per field'
            )
        self.link.send(
            'exchange',
            id=request_id,
            tx=tx_hex,
            until=until_hex,
            timeout_ms=timeout_ms,
        )
        reply = self._receive_expected('received', request_id)
        return _decode_hex(reply.get('hex'), 'received')

    def exchange(self, tx: bytes, until: bytes, timeout_ms=DEFAULT_TIMEOUT_MS) -> bytes:
        """Send hex-encoded bytes and return the received hex-decoded bytes."""
        return self._exchange(tx, until, timeout_ms, 'exchange')

    def write(self, tx: bytes, timeout_ms=DEFAULT_TIMEOUT_MS):
        """Write-only exchange (empty delimiter); requires an empty reply."""
        extra = self._exchange(tx, b'', timeout_ms, 'write')
        if extra:
            raise ProtocolError(
                f'write-only exchange returned {len(extra)} unexpected bytes'
            )

    def read(self, max_bytes, timeout_ms):
        """v5 bounded streaming read; empty host reply means timeout -> None."""
        request_id = self._active_id('read')
        if not _is_int(max_bytes) or not 1 <= max_bytes <= MAX_READ:
            raise ProtocolError(f'read max_bytes must be 1..{MAX_READ}')
        _check_timeout(timeout_ms, 'read')
        self.link.send(
            'read',
            id=request_id,
            max_bytes=max_bytes,
            timeout_ms=timeout_ms,
        )
        reply = self._receive_expected('received', request_id)
        data = _decode_hex(reply.get('hex'), 'read')
        if len(data) > max_bytes:
            raise ProtocolError(
                f'read reply exceeded max_bytes ({len(data)} > {max_bytes})'
            )
        return data or None

    def configure(self, baud=None, purge=False) -> int:
        """v6: optionally change baud or purge input and return bytes waiting."""
        request_id = self._active_id('configure')
        if self.api < 6:
            raise ProtocolError('configure requires API 6')
        if type(purge) is not bool:
            raise ProtocolError('purge must be a bool')
        fields = {'id': request_id, 'purge': purge}
        if baud is not None:
            if not _is_int(baud) or not 1 <= baud <= 0xffffffff:
                raise ProtocolError('baud must be a positive u32')
            fields['baud'] = baud
        self.link.send('configure', **fields)
        waiting = self._receive_expected('configured', request_id).get('waiting')
        if not _is_int(waiting) or waiting < 0:
            raise ProtocolError('configured waiting must be a nonnegative integer')
        return waiting

    def lines(self, dtr=None, rts=None) -> LineState:
        """Request a transaction-scoped DTR/RTS change and return host state."""
        request_id = self._active_id('lines')
        if dtr is not None and type(dtr) is not bool:
            raise ProtocolError('dtr must be a bool or None')
        if rts is not None and type(rts) is not bool:
            raise ProtocolError('rts must be a bool or None')
        fields = {'id': request_id}
        if dtr is not None:
            fields['dtr'] = dtr
        if rts is not None:
            fields['rts'] = rts
        self.link.send('lines', **fields)
        reply = self._receive_expected('line_state', request_id)
        state_dtr = reply.get('dtr')
        state_rts = reply.get('rts')
        if type(state_dtr) is not bool or type(state_rts) is not bool:
            raise ProtocolError(
                'line_state reply must contain boolean dtr and rts'
            )
        return LineState(state_dtr, state_rts)

    def view(self, panel):
        """Send one validated command panel (the host enforces full limits)."""
        request_id = self._active_id('view')
        if not isinstance(panel, dict):
            raise ProtocolError('panel must be a JSON object')
        if self._views >= MAX_VIEWS:
            raise ProtocolError(
                f'view limit ({MAX_VIEWS}) exceeded for this invocation'
            )
        self.link.send('view', id=request_id, panel=panel)
        self._views += 1

    def result(self, output: str):
        """Finish the invocation with a successful result."""
        request_id = self._active_id('result')
        if not isinstance(output, str):
            raise ProtocolError('result output must be a string')
        self.link.send('result', id=request_id, output=output)
        self._finished = True

    def error(self, code: str, message: str):
        """Finish the invocation with a structured error."""
        request_id = self._active_id('error')
        if not isinstance(code, str) or not code.strip():
            raise ProtocolError('error code must be a non-empty string')
        if not isinstance(message, str) or not message.strip():
            raise ProtocolError('error message must be a non-empty string')
        self.link.send('error', id=request_id, code=code, message=message)
        self._finished = True

    @property
    def invocation_id(self):
        return self.id

    @property
    def views_sent(self):
        return self._views

    @property
    def is_finished(self):
        return self._finished
