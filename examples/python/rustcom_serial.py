"""A pySerial-compatible subset over RustCOM API 6 for independent serial tool plugins."""
import math
import time

from rustcom_plugin import MAX_EXCHANGE_HEX, MAX_EXCHANGE_MS, MAX_READ


def _milliseconds(seconds):
    if seconds is None:
        return MAX_EXCHANGE_MS
    return max(1, min(MAX_EXCHANGE_MS, math.ceil(seconds * 1000)))


class RustComSerial:
    """Pass this object to a host-owned serial tool. Only the host owns the port."""

    # Keep a URL-like logical name so tools that probe port metadata do not open the device.
    port = name = 'rustcom://shared'

    def __init__(self, client, baudrate=115200, timeout=1):
        self._client = client
        self.timeout = timeout
        self.write_timeout = None
        self._dtr = self._rts = False
        self.is_open = True
        self.baudrate = baudrate

    def isOpen(self):
        return self.is_open

    def close(self):
        self.is_open = False

    def open(self):
        if not self.is_open:
            self._client.configure(baud=self._baudrate)
            self.is_open = True

    def _check_open(self):
        if not self.is_open:
            raise OSError('RustCOM serial adapter is closed')

    @property
    def baudrate(self):
        return self._baudrate

    @baudrate.setter
    def baudrate(self, value):
        if self.is_open:
            self._client.configure(baud=value)
        self._baudrate = value

    @property
    def in_waiting(self):
        self._check_open()
        return self._client.configure()

    def inWaiting(self):
        return self.in_waiting

    def reset_input_buffer(self):
        self._check_open()
        self._client.configure(purge=True)

    flushInput = reset_input_buffer

    def flush(self):
        # Writes are synchronous. There is no local output queue to discard.
        self._check_open()

    reset_output_buffer = flushOutput = flush

    def _lines(self, **changes):
        self._check_open()
        state = self._client.lines(**changes)
        self._dtr, self._rts = state.dtr, state.rts

    @property
    def dtr(self):
        return self._dtr

    @dtr.setter
    def dtr(self, value):
        self._lines(dtr=bool(value))

    def setDTR(self, value=True):
        self.dtr = value

    @property
    def rts(self):
        return self._rts

    @rts.setter
    def rts(self, value):
        self._lines(rts=bool(value))

    def setRTS(self, value=True):
        self.rts = value

    def read(self, size=1):
        self._check_open()
        if size <= 0:
            return b''
        timeout = self.timeout
        deadline = None if timeout is None else time.monotonic() + timeout
        if timeout == 0:
            size = min(size, self.in_waiting)
        data = bytearray()
        while len(data) < size:
            remaining = None if deadline is None else deadline - time.monotonic()
            if timeout and remaining <= 0:
                break
            block = self._client.read(min(size - len(data), MAX_READ),
                                      _milliseconds(remaining))
            if block:
                data.extend(block)
            elif remaining is not None and remaining <= MAX_EXCHANGE_MS / 1000:
                break
        return bytes(data)

    def write(self, data):
        self._check_open()
        data = memoryview(data).cast('B')
        limit = MAX_EXCHANGE_HEX // 2
        for offset in range(0, len(data), limit):
            self._client.write(bytes(data[offset:offset + limit]),
                               _milliseconds(self.write_timeout))
        return len(data)
