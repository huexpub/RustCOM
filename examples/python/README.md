# Python 插件示例与客户端

本目录提供 RustCOM 的 Python 协议客户端、pySerial 兼容适配层和一个可打包示例插件。客户端只依赖 Python 标准库，可直接用于你自己的 Python 插件。

| 文件 | 说明 |
|---|---|
| [`rustcom_plugin.py`](rustcom_plugin.py) | 标准库 JSON Lines 客户端，提供 API v2–v6 串口/观察/面板辅助；通用 `invoke` / `result` 也可处理 API v8 扩展命令 JSON |
| [`rustcom_serial.py`](rustcom_serial.py) | 基于 `PluginClient` 的通用 pySerial 兼容子集，供已有串口工具复用 |
| [`transport.py`](transport.py) | API v2 示例插件 `rustcom.python-echo`，在模拟回环上回显两行数据 |
| [`plugin.json`](plugin.json) | 示例插件清单：`id = rustcom.python-echo`，`api_min = api_max = 2`，命令 `echo`，`demo_only: true` |
| [`test_rustcom_plugin.py`](test_rustcom_plugin.py)、[`test_rustcom_serial.py`](test_rustcom_serial.py) | 标准库 `unittest` 测试 |
| [`package.ps1`](package.ps1) | 使用 PyInstaller 将示例打包为独立 `python-echo.exe` |

## 使用协议客户端

将 [`rustcom_plugin.py`](rustcom_plugin.py) 复制到插件目录并导入 `PluginClient`：

```python
from rustcom_plugin import PluginClient

client = PluginClient.connect("com.example.tool", 2)
binding = client.bind()
call = client.invoke()
data = client.exchange(b"AT\r\n", b"\n", timeout_ms=1000)
client.result(data.decode("utf-8", "replace"))
```

客户端在 `connect` 时校验 `hello` 的 API 版本与插件 ID，并发送 `ready`。`invoke.id` 由客户端自动跟踪，之后所有请求都自动带上当前 ID，收尾必须调用一次 `result` 或 `error`。标准输出专用于 JSON Lines 协议，调试日志写到 `sys.stderr`。

混合离线和串口命令的插件可先用 `bind_optional()` 判断调用类型：

```python
client = PluginClient.connect("com.example.mixed", 5)
binding = client.bind_optional()  # 串口命令返回 bind 字典，离线命令返回 None
call = client.invoke()            # 两种命令都通过 invoke 激活
if binding is None:
    client.result("离线结果")
else:
    client.result("串口结果" if binding["demo"] is False else "回环结果")
```

常用方法：

| 方法 | 说明 |
|---|---|
| `bind()`、`bind_optional()`、`invoke()` | 绑定信息、混合绑定和命令调用 |
| `exchange(tx, until, timeout_ms=...)` | 写入并等待结束符，返回字节串；`until` 为空时只写 |
| `write(tx, timeout_ms=...)` | 只写事务，要求宿主返回空数据 |
| `read(max_bytes, timeout_ms)` | API v5+ 流式读取；空回复表示超时并返回 `None`，租约仍有效 |
| `configure(baud=None, purge=False)` | API v6：可选切换波特率、清空输入，返回未读字节数 |
| `lines(dtr=None, rts=None)` | API v3+ 事务内 DTR/RTS，返回 `LineState` |
| `view(panel)`、`result(output)`、`error(code, message)` | 进度/结果面板和收尾 |
| `event()` | 纯观察者读取一批 `events` 原始字典 |

方法参数边界和消息格式见[协议参考](../../docs/protocol.md)。完整的 Python 插件编写流程见[编写插件](../../docs/plugin-guide.md)。

## 使用 pySerial 兼容适配器

已有工具如果依赖 pySerial 子集，可在插件中用 `RustComSerial` 包装 `PluginClient`，无需把物理 COM 句柄交给插件：

```python
from rustcom_plugin import PluginClient
from rustcom_serial import RustComSerial

client = PluginClient.connect("com.example.serial", 6)
binding = client.bind_optional()
call = client.invoke()
if binding is None:
    client.result("offline")
else:
    port = RustComSerial(client, baudrate=115200, timeout=1)
    client.result(str(port.in_waiting))
```

`RustComSerial` 提供 `read`、`write`、`in_waiting`/`inWaiting`、`timeout`、`write_timeout`、`baudrate`、`dtr`/`rts`、`setDTR`/`setRTS`、`reset_input_buffer`/`flushInput`、`close`/`open` 等常用接口。它面向 API v6，清单需声明 `serial.exchange`、`serial.control`、`serial.stream`、`serial.configure` 并设置 `api_min = api_max = 6`。请把适配器对象直接传给需要串口读写的工具，不要使用 `port.name` 或 `port.port` 重新打开设备；这两个属性只是逻辑名 `rustcom://shared`。`close()` 和 `open()` 只切换适配器状态，重新启用时通过宿主恢复波特率。

## Python 运行时说明

基础应用不捆绑或内嵌 Python 运行时，宿主只启动插件包内的可执行文件。可选 Python 插件请使用 PyInstaller 等工具自行打包为单文件 `.exe`，把 `rustcom_plugin.py` 与本目录的 `plugin.json` 一起放入插件目录：

```powershell
.\examples\python\package.ps1
```

该脚本输出 `target/release/plugins/python-echo/python-echo.exe` 与 `plugin.json`。只依赖标准库使打包体积较小，也可在本机 Python 环境中直接调试协议。原生 Rust 插件使用 [`rustcom-plugin-sdk`](../../crates/plugin-sdk/README.md)，参考 [`examples/xmodem`](../xmodem/README.md)。

## 测试与安装

```powershell
python -B -m unittest discover -s examples/python -p "test_*.py"
```

示例 `transport.py` 声明 `demo_only: true`，只在 RustCOM 的模拟回环上执行。使用根目录签名打包流程生成 `target/release/packages/python-echo.rcom-plugin` 后，在应用「插件 → 安装签名包」中安装并启用，左侧会出现 **Python** 页签。打包需要与宿主内嵌发布者公钥匹配的签名私钥，具体步骤见[编写插件](../../docs/plugin-guide.md#9-打包签名与安装)。
