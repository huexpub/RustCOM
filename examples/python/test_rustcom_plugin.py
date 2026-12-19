import io
import json
import os
import subprocess
import sys
import unittest

sys.path.insert(0, os.path.dirname(__file__))
from rustcom_plugin import (  # noqa: E402
    JsonLines,
    LineState,
    MAX_EXCHANGE_MS,
    MAX_LINE,
    MAX_READ,
    PluginClient,
    ProtocolError,
)


def encode(message):
    return (json.dumps(message, separators=(',', ':')) + '\n').encode()


def make_link(input_bytes):
    writer = io.BytesIO()
    return JsonLines(io.BytesIO(input_bytes), writer), writer


def make_client(host_messages, api=5, plugin='test.plugin'):
    reader = io.BytesIO(b''.join(encode(message) for message in host_messages))
    writer = io.BytesIO()
    return PluginClient(plugin, api, reader=reader, writer=writer), writer


def connect_client(host_messages, api=5, plugin='test.plugin'):
    client, writer = make_client(host_messages, api, plugin)
    client.handshake()
    return client, writer


def output_messages(writer):
    return [json.loads(line) for line in writer.getvalue().splitlines()]


class RustcomPluginTests(unittest.TestCase):
    def test_optional_binding_and_configure(self):
        hello = dict(type='hello', api=6, plugin='test.plugin')
        invoke = dict(type='invoke', id=42, command='test')
        bind = dict(type='bind', generation=3, demo=False)
        client, writer = connect_client([hello, invoke, bind, invoke,
            dict(type='configured', id=42, waiting=7),
            dict(type='configured', id=42, waiting=0)], api=6)
        self.assertIsNone(client.bind_optional())
        self.assertIsNone(client.invocation_id)
        self.assertEqual(client.invoke(), invoke)
        client.result('offline')
        self.assertEqual(client.bind_optional(), bind)
        self.assertEqual(client.invoke(), invoke)
        self.assertEqual(client.configure(), 7)
        self.assertEqual(client.configure(921600, True), 0)
        self.assertEqual(output_messages(writer)[-2:], [
            dict(type='configure', id=42, purge=False),
            dict(type='configure', id=42, baud=921600, purge=True)])

    def test_configure_rejects_invalid_requests_and_replies(self):
        invoke = dict(type='invoke', id=2)
        client, writer = make_client([invoke], api=6)
        with self.assertRaises(ProtocolError):
            client.configure()
        client.invoke()
        for baud in (True, 0, -1, 2**32, 1.5, '9600'):
            with self.assertRaises(ProtocolError):
                client.configure(baud)
        with self.assertRaises(ProtocolError):
            client.configure(purge=1)
        self.assertEqual(output_messages(writer), [])
        valid = dict(type='configured', id=2, waiting=1)
        for change in [dict(id=3), dict(type='received'), dict(waiting=True),
                       dict(waiting=-1), dict(waiting=None), dict(waiting=1.5)]:
            client, _ = make_client([invoke, dict(valid, **change)], api=6)
            client.invoke()
            with self.assertRaises(ProtocolError):
                client.configure()
        client, _ = make_client([invoke, valid], api=5)
        client.invoke()
        with self.assertRaisesRegex(ProtocolError, 'API 6'):
            client.configure()

    def test_observer_and_optional_dispatch_validation(self):
        event = dict(type='events', id=1, skipped=0, events=[])
        client, _ = make_client([event, event, dict(type='invoke', id=True)])
        self.assertEqual(client.event(), event)
        with self.assertRaisesRegex(ProtocolError, 'bind or invoke'):
            client.bind_optional()
        self.assertIsNone(client.bind_optional())
        with self.assertRaisesRegex(ProtocolError, 'invoke id'):
            client.invoke()

    def test_framing_bounds_and_errors(self):
        prefix = b'{"type":"note","data":"'
        suffix = b'"}'
        fill = MAX_LINE - len(prefix) - len(suffix) - 1
        exact = prefix + b'a' * fill + suffix + b'\n'
        self.assertEqual(len(exact), MAX_LINE)
        link, _ = make_link(exact)
        message = link.receive()
        self.assertEqual(message['type'], 'note')
        self.assertEqual(len(message['data']), fill)

        oversized = prefix + b'a' * (fill + 1) + suffix + b'\n'
        self.assertEqual(len(oversized), MAX_LINE + 1)
        link, _ = make_link(oversized)
        with self.assertRaisesRegex(ProtocolError, 'oversized'):
            link.receive()

        for raw, pattern in [
            (b'', 'closed'),
            (b'{"type":"hello"}', 'missing or oversized'),
            (b'not json\n', 'invalid JSON'),
            (b'[]\n', 'object'),
            (b'{"type":1}\n', 'string type'),
        ]:
            link, _ = make_link(raw)
            with self.assertRaisesRegex(ProtocolError, pattern):
                link.receive()

        link, writer = make_link(b'')
        with self.assertRaisesRegex(ProtocolError, 'too large'):
            link.send('result', output='x' * MAX_LINE)
        self.assertEqual(writer.getvalue(), b'')
        link.send('result', id=3, output='ok')
        self.assertEqual(
            writer.getvalue(),
            b'{"type":"result","id":3,"output":"ok"}\n',
        )

    def test_handshake_bind_and_invoke_validation(self):
        client, writer = connect_client(
            [{"type": 'hello', 'api': 5, 'plugin': 'test.plugin'}]
        )
        self.assertEqual(
            output_messages(writer),
            [{"type": 'ready', 'api': 5, 'plugin': 'test.plugin'}],
        )

        for messages, pattern in [
            (
                [{"type": 'bind', 'generation': 1, 'demo': False}],
                'expected hello',
            ),
            (
                [{"type": 'hello', 'api': 4, 'plugin': 'test.plugin'}],
                'wrong protocol or plugin',
            ),
            (
                [{"type": 'hello', 'api': 5, 'plugin': 'other.plugin'}],
                'wrong protocol or plugin',
            ),
        ]:
            reader = io.BytesIO(b''.join(encode(message) for message in messages))
            output = io.BytesIO()
            with self.assertRaisesRegex(ProtocolError, pattern):
                PluginClient.connect(
                    'test.plugin', 5, reader=reader, writer=output
                )
            self.assertEqual(output.getvalue(), b'')

        with self.assertRaises(ProtocolError):
            PluginClient('', 5, reader=io.BytesIO(), writer=io.BytesIO())

        hello = {"type": 'hello', 'api': 5, 'plugin': 'test.plugin'}
        client, _ = connect_client(
            [
                hello,
                {
                    'type': 'bind',
                    'generation': 7,
                    'demo': True,
                    'usb_jtag': False,
                },
                {
                    'type': 'invoke',
                    'id': 42,
                    'command': 'demo',
                    'input': '{}',
                },
            ]
        )
        self.assertEqual(
            client.bind(),
            {
                'type': 'bind',
                'generation': 7,
                'demo': True,
                'usb_jtag': False,
            },
        )
        request = client.invoke()
        self.assertEqual(request['id'], 42)
        self.assertEqual(request['command'], 'demo')
        self.assertEqual(client.invocation_id, 42)
        self.assertFalse(client.is_finished)
        with self.assertRaisesRegex(ProtocolError, 'already active'):
            client.invoke()

        for messages, method, pattern in [
            (
                [hello, {'type': 'received', 'id': 1, 'hex': ''}],
                'bind',
                'expected bind',
            ),
            (
                [hello, {'type': 'received', 'id': 1, 'hex': ''}],
                'invoke',
                'expected invoke',
            ),
            (
                [
                    hello,
                    {
                        'type': 'invoke',
                        'id': True,
                        'command': 'x',
                        'input': '',
                    },
                ],
                'invoke',
                'invoke id',
            ),
        ]:
            client, _ = connect_client(messages)
            with self.assertRaisesRegex(ProtocolError, pattern):
                getattr(client, method)()

    def test_v2_echo_flow_wire_shape(self):
        messages = [
            {
                'type': 'hello',
                'api': 2,
                'plugin': 'rustcom.python-echo',
            },
            {'type': 'bind', 'generation': 1, 'demo': True},
            {'type': 'invoke', 'id': 9, 'command': 'echo', 'input': ''},
            {'type': 'received', 'id': 9, 'hex': b'one\n'.hex()},
            {'type': 'received', 'id': 9, 'hex': b'two\n'.hex()},
        ]
        client, writer = connect_client(
            messages, api=2, plugin='rustcom.python-echo'
        )
        binding = client.bind()
        self.assertIs(binding['demo'], True)
        request = client.invoke()
        self.assertEqual(request['command'], 'echo')
        first = client.exchange(b'one\ntwo\n', b'\n')
        second = client.exchange(b'', b'\n')
        self.assertEqual((first, second), (b'one\n', b'two\n'))
        client.result('[模拟] Python · one / two')
        output = output_messages(writer)
        self.assertEqual(
            output[0],
            {'type': 'ready', 'api': 2, 'plugin': 'rustcom.python-echo'},
        )
        self.assertEqual(
            output[1],
            {
                'type': 'exchange',
                'id': 9,
                'tx': b'one\ntwo\n'.hex(),
                'until': '0a',
                'timeout_ms': 1000,
            },
        )
        self.assertEqual(
            output[2],
            {
                'type': 'exchange',
                'id': 9,
                'tx': '',
                'until': '0a',
                'timeout_ms': 1000,
            },
        )
        self.assertEqual(
            output[3],
            {
                'type': 'result',
                'id': 9,
                'output': '[模拟] Python · one / two',
            },
        )

    def test_v2_echo_flow_captures_errors_as_protocol_errors(self):
        messages = [
            {
                'type': 'hello',
                'api': 2,
                'plugin': 'rustcom.python-echo',
            },
            {'type': 'bind', 'generation': 1, 'demo': True},
            {'type': 'invoke', 'id': 4, 'command': 'echo', 'input': ''},
            {'type': 'received', 'id': 5, 'hex': '00'},
        ]
        client, writer = connect_client(
            messages, api=2, plugin='rustcom.python-echo'
        )
        client.bind()
        client.invoke()
        with self.assertRaisesRegex(ProtocolError, 'reply id mismatch'):
            client.exchange(b'x', b'\n')
        client.error('echo', 'reply id mismatch')
        output = output_messages(writer)
        self.assertEqual(
            output[-1],
            {
                'type': 'error',
                'id': 4,
                'code': 'echo',
                'message': 'reply id mismatch',
            },
        )

    def test_v5_write_read_lines_view_result(self):
        panel = {
            'title': 'Progress',
            'rows': [['Step', '1']],
            'logs': [],
            'notes': [],
        }
        messages = [
            {'type': 'hello', 'api': 5, 'plugin': 'test.plugin'},
            {'type': 'bind', 'generation': 3, 'demo': False},
            {'type': 'invoke', 'id': 11, 'command': 'demo', 'input': ''},
            {'type': 'received', 'id': 11, 'hex': ''},
            {'type': 'received', 'id': 11, 'hex': ''},
            {'type': 'received', 'id': 11, 'hex': '00ff1a'},
            {'type': 'line_state', 'id': 11, 'dtr': True, 'rts': False},
        ]
        client, writer = connect_client(messages)
        client.bind()
        client.invoke()
        self.assertIsNone(client.write(b'abc', timeout_ms=500))
        self.assertIsNone(client.read(16, 50))
        self.assertEqual(client.read(16, 100), b'\x00\xff\x1a')
        state = client.lines(dtr=True)
        self.assertEqual((state.dtr, state.rts), (True, False))
        self.assertEqual(state, LineState(True, False))
        client.view(panel)
        self.assertEqual(client.views_sent, 1)
        client.result('done')
        self.assertTrue(client.is_finished)
        with self.assertRaisesRegex(ProtocolError, 'already finished'):
            client.exchange(b'x', b'', 100)
        output = output_messages(writer)
        self.assertEqual(
            output[0],
            {'type': 'ready', 'api': 5, 'plugin': 'test.plugin'},
        )
        self.assertEqual(
            output[1],
            {
                'type': 'exchange',
                'id': 11,
                'tx': '616263',
                'until': '',
                'timeout_ms': 500,
            },
        )
        self.assertEqual(
            output[2],
            {'type': 'read', 'id': 11, 'max_bytes': 16, 'timeout_ms': 50},
        )
        self.assertEqual(
            output[3],
            {'type': 'read', 'id': 11, 'max_bytes': 16, 'timeout_ms': 100},
        )
        self.assertEqual(output[4], {'type': 'lines', 'id': 11, 'dtr': True})
        self.assertEqual(
            output[5], {'type': 'view', 'id': 11, 'panel': panel}
        )
        self.assertEqual(
            output[6], {'type': 'result', 'id': 11, 'output': 'done'}
        )

        # Read bounds are validated before sending any host message.
        messages = [
            {'type': 'hello', 'api': 5, 'plugin': 'test.plugin'},
            {'type': 'bind', 'generation': 3, 'demo': False},
            {'type': 'invoke', 'id': 12, 'command': 'demo', 'input': ''},
        ]
        client, writer = connect_client(messages)
        client.bind()
        client.invoke()
        before = len(output_messages(writer))
        for args, pattern in [
            ((0, 100), 'max_bytes'),
            ((MAX_READ + 1, 100), 'max_bytes'),
            ((True, 100), 'max_bytes'),
            ((16, 0), 'timeout_ms'),
            ((16, MAX_EXCHANGE_MS + 1), 'timeout_ms'),
        ]:
            with self.assertRaisesRegex(ProtocolError, pattern):
                client.read(*args)
        with self.assertRaisesRegex(ProtocolError, 'timeout_ms'):
            client.exchange(b'', b'', 0)
        with self.assertRaisesRegex(ProtocolError, '4096'):
            client.exchange(b'x' * 4097, b'', 100)
        with self.assertRaisesRegex(ProtocolError, '4096'):
            client.write(b'x' * 4097)
        self.assertEqual(len(output_messages(writer)), before)

    def test_reply_validation_views_errors_and_write_reply(self):
        messages = [
            {'type': 'hello', 'api': 5, 'plugin': 'test.plugin'},
            {'type': 'bind', 'generation': 3, 'demo': False},
            {'type': 'invoke', 'id': 5, 'command': 'demo', 'input': ''},
            {'type': 'received', 'id': 6, 'hex': '00'},
            {'type': 'line_state', 'id': 5, 'dtr': True, 'rts': False},
            {'type': 'received', 'id': 5, 'hex': 'zz'},
            {'type': 'received', 'id': 5, 'hex': '0001'},
            {'type': 'received', 'id': 5, 'hex': '00'},
        ]
        client, _ = connect_client(messages)
        client.bind()
        client.invoke()
        with self.assertRaisesRegex(ProtocolError, 'reply id mismatch'):
            client.exchange(b'a', b'', 100)
        with self.assertRaisesRegex(ProtocolError, 'expected received'):
            client.exchange(b'a', b'', 100)
        with self.assertRaisesRegex(ProtocolError, 'invalid hex'):
            client.exchange(b'a', b'', 100)
        with self.assertRaisesRegex(ProtocolError, 'exceeded max_bytes'):
            client.read(1, 100)
        with self.assertRaisesRegex(ProtocolError, 'unexpected bytes'):
            client.write(b'a', timeout_ms=100)

        messages = [
            {'type': 'hello', 'api': 5, 'plugin': 'test.plugin'},
            {'type': 'bind', 'generation': 3, 'demo': False},
            {'type': 'invoke', 'id': 13, 'command': 'demo', 'input': ''},
        ]
        client, writer = connect_client(messages)
        client.bind()
        client.invoke()
        panel = {'title': 'P', 'rows': [], 'logs': [], 'notes': []}
        for _ in range(8):
            client.view(panel)
        before = len(output_messages(writer))
        with self.assertRaisesRegex(ProtocolError, 'view limit'):
            client.view(panel)
        with self.assertRaisesRegex(ProtocolError, 'non-empty'):
            client.error('', 'message')
        with self.assertRaisesRegex(ProtocolError, 'non-empty'):
            client.error('code', '  ')
        self.assertEqual(len(output_messages(writer)), before)
        client.error('demo_error', 'bad arguments')
        self.assertTrue(client.is_finished)
        self.assertEqual(
            output_messages(writer)[-1],
            {
                'type': 'error',
                'id': 13,
                'code': 'demo_error',
                'message': 'bad arguments',
            },
        )

    def test_transport_process_preserves_v2_demo(self):
        script = os.path.join(os.path.dirname(__file__), 'transport.py')
        proc = subprocess.Popen(
            [sys.executable, script],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        try:

            def send_host(message):
                proc.stdin.write(encode(message))
                proc.stdin.flush()

            def recv_plugin():
                line = proc.stdout.readline()
                self.assertTrue(line, 'plugin exited early')
                self.assertLessEqual(len(line), MAX_LINE)
                self.assertTrue(line.endswith(b'\n'))
                return json.loads(line)

            send_host(
                {
                    'type': 'hello',
                    'api': 2,
                    'plugin': 'rustcom.python-echo',
                }
            )
            self.assertEqual(
                recv_plugin(),
                {'type': 'ready', 'api': 2, 'plugin': 'rustcom.python-echo'},
            )
            send_host({'type': 'bind', 'generation': 1, 'demo': True})
            send_host({'type': 'invoke', 'id': 7, 'command': 'echo', 'input': ''})
            self.assertEqual(
                recv_plugin(),
                {
                    'type': 'exchange',
                    'id': 7,
                    'tx': b'one\ntwo\n'.hex(),
                    'until': '0a',
                    'timeout_ms': 1000,
                },
            )
            send_host({'type': 'received', 'id': 7, 'hex': b'one\n'.hex()})
            self.assertEqual(
                recv_plugin(),
                {
                    'type': 'exchange',
                    'id': 7,
                    'tx': '',
                    'until': '0a',
                    'timeout_ms': 1000,
                },
            )
            send_host({'type': 'received', 'id': 7, 'hex': b'two\n'.hex()})
            self.assertEqual(
                recv_plugin(),
                {
                    'type': 'result',
                    'id': 7,
                    'output': '[模拟] Python · one / two',
                },
            )
            proc.stdin.close()
            self.assertEqual(proc.stdout.read(), b'')
            code = proc.wait(timeout=5)
            stderr = proc.stderr.read()
            self.assertEqual(code, 0, stderr)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            for stream in (proc.stdin, proc.stdout, proc.stderr):
                try:
                    if stream is not None:
                        stream.close()
                except OSError:
                    pass


if __name__ == '__main__':
    unittest.main()
