import unittest
from unittest.mock import Mock, call, patch

from rustcom_plugin import LineState, PluginClient
from rustcom_serial import RustComSerial


class SerialTests(unittest.TestCase):
    def setUp(self):
        self.client = Mock(spec=PluginClient)
        self.port = RustComSerial(self.client)

    def test_configuration_and_reopen(self):
        self.client.configure.assert_called_once_with(baud=115200)
        self.port.baudrate = 460800
        self.assertEqual(self.port.baudrate, 460800)
        self.client.configure.assert_called_with(baud=460800)
        self.port.flushInput()
        self.client.configure.assert_called_with(purge=True)
        self.client.configure.return_value = 17
        self.assertEqual(self.port.inWaiting(), 17)
        self.port.flushOutput()
        self.client.configure.assert_called_with()
        self.port.close()
        self.assertFalse(self.port.isOpen())
        with self.assertRaises(OSError):
            self.port.read()
        self.port.open()
        self.assertTrue(self.port.is_open)
        self.client.configure.assert_called_with(baud=460800)

    def test_chunked_io(self):
        data = bytes(range(256)) * 17
        self.port.write_timeout = 2
        self.assertEqual(self.port.write(memoryview(data)), len(data))
        self.assertEqual(self.client.write.call_args_list,
                         [call(data[:4096], 2000), call(data[4096:], 2000)])
        self.client.read.side_effect = [data[:4096], data[4096:]]
        with patch('rustcom_serial.time.monotonic', side_effect=[0, 0, 0.25]):
            self.assertEqual(self.port.read(len(data)), data)
        self.assertEqual(self.client.read.call_args_list,
                         [call(4096, 1000), call(256, 750)])

    def test_timeout_and_poll(self):
        self.client.read.side_effect = [b'a', None, None, b'b', None, b'c']
        self.assertEqual(self.port.read(3), b'a')
        self.assertEqual(self.port.read(), b'')
        self.port.timeout = 0
        self.client.configure.return_value = 1
        self.assertEqual(self.port.read(4), b'b')
        self.client.read.assert_called_with(1, 1)
        self.port.timeout = None
        self.assertEqual(self.port.read(), b'c')

    def test_logical_port_name_and_control_lines(self):
        state = {'dtr': False, 'rts': False}

        def lines(dtr=None, rts=None):
            if dtr is not None:
                state['dtr'] = dtr
            if rts is not None:
                state['rts'] = rts
            return LineState(state['dtr'], state['rts'])

        self.client.lines.side_effect = lines
        port = RustComSerial(self.client)
        self.assertEqual((port.name, port.port), ('rustcom://shared', 'rustcom://shared'))
        port.dtr = True
        port.rts = True
        self.assertEqual((port.dtr, port.rts), (True, True))
        self.assertEqual(self.client.lines.call_args_list,
                         [call(dtr=True), call(rts=True)])
        port.setDTR(False)
        port.setRTS(False)
        self.assertEqual(self.client.lines.call_args_list,
                         [call(dtr=True), call(rts=True), call(dtr=False), call(rts=False)])


if __name__ == '__main__':
    unittest.main()
