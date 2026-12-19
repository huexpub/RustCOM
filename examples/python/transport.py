"""RustCOM API v2 compatibility demo. Keep protocol parsing in the tool, and port ownership in RustCOM.

This demo keeps its original manifest (API v2, ``rustcom.python-echo``) and
output while using the reusable stdlib client in ``rustcom_plugin.py``.
Assessment: RustCOM does not embed a Python runtime; optional Python plugins
ship their own standalone executable (see package.ps1 / PyInstaller), and
native plugins use rustcom-plugin-sdk.
"""
from rustcom_plugin import PluginClient

PLUGIN = 'rustcom.python-echo'
API = 2


def main():
    client = PluginClient.connect(PLUGIN, API)
    binding = client.bind()
    request = client.invoke()
    try:
        if binding['demo'] is not True or request['command'] != 'echo':
            raise ValueError('demo only')
        first = client.exchange(b'one\ntwo\n', b'\n')
        second = client.exchange(b'', b'\n')
        if (first, second) != (b'one\n', b'two\n'):
            raise ValueError('unexpected loopback data')
        client.result('[模拟] Python · one / two')
    except (KeyError, ValueError) as error:
        client.error('echo', str(error))


if __name__ == '__main__':
    main()
