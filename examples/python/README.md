# Python 插件示例（`rustcom.python-echo`）

本目录同时提供 RustCOM 的 **Python 协议示例** 和可复用的标准库客户端：

- [`rustcom_plugin.py`](rustcom_plugin.py)：仅使用 Python 标准库的 JSON Lines 客户端，支持 API v2–v6 的 `hello`/`ready` 握手、可选 `bind`、`invoke`、`exchange`、只写 `write`、v5 `read(max_bytes, timeout_ms)`（空 HEX 回复表示超时并返回 `None`，串口事务租约仍可用）、`lines` 控制线、`view` 面板（每条调用最多 8 次）以及 `result`/`error` 收尾。所有收发强制 64 KiB 行上限，并严格校验回复类型、请求 ID、HEX 与参数范围。
- [`transport.py`](transport.py)：原有 API v2 示例 `rustcom.python-echo`，继续使用原清单 [`plugin.json`](plugin.json)（`api_min/api_max = 2`，命令 `echo`，`demo_only`）和原输出 `[模拟] Python · one / two`；实现改为复用 `rustcom_plugin.PluginClient`。
- [`test_rustcom_plugin.py`](test_rustcom_plugin.py)：标准库 `unittest`，覆盖帧上限、握手/回复校验、v2 兼容输出与 v5 `read`/`lines`/`view`/`result`/`error`，并启动 `transport.py` 子进程核对 v2 报文。
- [`package.ps1`](package.ps1)：用 PyInstaller 将 `transport.py`（连同同目录的 `rustcom_plugin.py`，已通过 `--paths` 显式加入搜索路径）打包为独立可执行文件 `target/release/plugins/python-echo/python-echo.exe`，并复制 `plugin.json`。

## API v6 与串口工具适配（Windows）

同一插件可同时声明离线和串口命令。握手后先调用 `bind_optional()`，再调用 `invoke()`。串口命令返回与 `bind()` 相同的字典，离线命令返回 `None` 并缓存 `invoke` 消息。仅 `invoke()` 会激活请求 ID。

```python
from rustcom_plugin import PluginClient
from rustcom_serial import RustComSerial

client = PluginClient.connect('my.plugin', 6)
binding = client.bind_optional()
request = client.invoke()
if binding is None:
    client.result('offline')
else:
    port = RustComSerial(client, baudrate=115200, timeout=1)
    client.result(str(port.in_waiting))
```

- `client.configure(baud=None, purge=False)` 发送 `{"type":"configure","id":1,"purge":false}`，其中 `id` 为当前请求 ID。指定波特率时附加正整数 `baud`（u32），`purge=True` 清空输入缓冲区。返回 `{"type":"configured","id":1,"waiting":7}` 中的非负整数字节数 `7`。
- 独立观察者可用 `client.event()` 读取一条 `type=events` 的原始字典。该方法不激活命令，也不在等待串口回复时自动消费事件。
- [`rustcom_serial.py`](rustcom_serial.py) 提供 Windows 下的 pySerial 兼容子集，面向通过宿主共享串口的独立工具插件。请将对象直接传给需要 `read`/`write`/`timeout`/`dtr`/`rts`/`baudrate` 的工具，勿传 `port.name` 或 `port.port`。两个属性均为逻辑名称 `rustcom://shared`。物理串口始终由宿主持有，`close()` 和 `open()` 只切换适配器状态，重新启用时恢复波特率。插件的标准输出专用于协议，工具日志应重定向到标准错误。
- 读写按 4096 字节分块。`timeout` 以秒计，`None` 持续等待，`0` 先查询可读字节数，单次读取最短 1 毫秒。`write_timeout` 对每块生效，`None` 使用协议上限 240 秒。写入同步完成，输出刷新不清空输入。DTR/RTS 通过 `lines()` 传递，包括 Windows 重复设置 DTR 的操作。
- [`test_rustcom_serial.py`](test_rustcom_serial.py) 使用模拟客户端覆盖配置、重开、分块读写、超时与控制线，无需硬件或第三方库。

## 关于 Python 运行时的评估

**基础应用不需要捆绑或内嵌 Python 运行时。** RustCOM 宿主只启动插件包内的独立 `.exe`，不直接解释脚本，也不管理 Python 环境。因此：

- 可选的 Python 插件自行打包为单文件可执行程序（本目录使用 PyInstaller 的 `--onefile`）；基础发行包不包含 Python，省去体积、版本与 ABI 维护成本。
- 原生 Rust 插件使用 [`rustcom-plugin-sdk`](../../crates/plugin-sdk/README.md)，只依赖协议 crate 即可独立构建，参考 [`examples/xmodem`](../xmodem/README.md)。
- `rustcom_plugin.py` 不引入任何第三方 Python 包，既能被 PyInstaller 打包，也便于用户在本机 Python 环境中直接运行或调试。

## 测试与打包

在仓库根目录运行：

```powershell
python -B -m unittest discover -s examples/python -p "test_*.py"
.\examples\python\package.ps1

# 可选：让宿主生命周期测试加载打包好的 python-echo（模拟回环）
$env:RUSTCOM_TEST_PYTHON_DIR = (Resolve-Path target/release/plugins/python-echo).Path
cargo test --offline --locked -p rustcom-plugin-host optional_python_transport
```

打包脚本输出目录含 `plugin.json` 与 `python-echo.exe`，在 RustCOM 的“插件”页导入并启用后，左侧出现 **Python** 页签；该示例仍为 `demo_only`，只在模拟回环下执行。根目录 `./package.ps1` 同时生成 `target/release/packages/python-echo.rcom-plugin` 签名离线包，可通过「插件 → 导入离线包」安装，无需在宿主中嵌入 Python。
