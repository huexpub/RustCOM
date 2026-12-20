# XMODEM 示例插件（`rustcom.xmodem`）

`rustcom.xmodem` 是使用 [`rustcom-plugin-sdk`](../../crates/plugin-sdk/README.md) 和 API v5 的独立长事务示例，演示流式读取、二进制收发、进度面板、重试、取消和异常回收。它不链接宿主、UI 或串口核心，也不依赖 Python 或其他外部解释器。插件编写和协议约定见[编写插件](../../docs/plugin-guide.md)和[协议参考](../../docs/protocol.md)。

## 清单与命令

[`plugin.json`](plugin.json)：

- `id = "rustcom.xmodem"`，`tab = "XMODEM"`，`version = "0.1.0"`，`api_min = api_max = 5`，`entry = "rustcom-xmodem.exe"`。
- `capabilities = ["command", "serial.exchange", "serial.stream"]`。
- 分组「XMODEM 传输」下有两个 `serial: true` 命令，都带二次确认和 `timeout_secs = 900`：

| 命令 | 标题 | 声明字段 | 说明 |
|---|---|---|---|
| `send` | 发送文件（XMODEM-CRC） | `file`（`file`） | 读取本地普通文件并发送到当前串口对端，文件大小 1 字节–4 MiB |
| `receive` | 接收文件（XMODEM-CRC） | `folder`（`folder`）、`filename`（`text`，默认 `received.bin`） | 接收对端数据并保存为所选目录中的新 `.bin` 文件 |

字段以 JSON 对象字符串传入，例如：

```json
{"file":"C:\\firmware\\app.bin"}
```

```json
{"folder":"C:\\firmware\\out","filename":"received.bin"}
```

## 接收文件的安全约束

- `folder` 必须是非空、已存在的目录；解析后只拼接一个文件名称。
- `filename` 必须是单一 `.bin` 文件名，拒绝路径分隔符、控制字符、`..`、Windows 保留设备名以及路径穿越。
- 不覆盖已有文件：接收前检查目标不存在，保存时用独占创建再次拒绝同名文件。
- 接收数据先保存在内存（上限 4 MiB），完整收到 EOT 并应答 ACK 后才创建目标文件。取消、断线或协议失败不会留下半截文件；写入失败会删除刚创建的文件，已有目标保持不变。
- 超过 4 MiB 或在任何数据块之前收到 EOT 时发送 `CAN CAN` 并返回错误。

## XMODEM-CRC 协议细节

- 标准 128 字节 SOH 块：`SOH(0x01) | block | ~block | 128 字节数据 | CRC 高字节 | CRC 低字节`，共 133 字节。
- CRC-16/XMODEM：多项式 `0x1021`、初值 `0`、不反射、无最终异或，按大端写入，计算范围为 128 字节数据域；已知向量 `123456789 -> 0x31C3`。
- 短末块以 `0x1A` 填充；块序号从 1 开始，到 255 后按 8 位回绕到 0 再回到 1，补码为 `!block`。
- 接收方用 `C` 启动 CRC 模式，周期重发直至超时；收到数据块后校验补码、序号与 CRC，正确应答 `ACK`，错误或超时应答 `NAK`；重复的上一序号只重发 `ACK`。
- 发送方等待 `C` 后逐块发送并等待 `ACK`，收到 `NAK` 或超时重发同一帧；全部确认后发送 `EOT` 并等待 `ACK`。
- 最多重试 10 次；耗尽、收到不支持的帧（含 1K STX）或持续无效时发送 `CAN CAN` 并返回失败。对端发送 `CAN` 直接按取消处理。
- 单次读取超时 3 秒，写入超时 5 秒；进度面板先发送一个初始面板，最多 6 个进度更新，最后发送一个最终面板，合计不超过 8 个 `view`。
- 当前端口是宿主模拟回环（`bind.demo == true`）时，插件不模拟 XMODEM 对端，直接返回结构化错误，避免误报成功。

### 末尾 `0x1A` 填充歧义

标准 XMODEM 没有长度字段，接收方按标准去除每个数据块末尾的 `0x1A` 填充。因此如果发送文件的真实内容也以 `0x1A` 结尾，接收方无法区分数据与填充，会把尾部字节截掉。这是 XMODEM 协议本身的限制；往返测试负载会在中间放置二进制字节且避免以 `0x1A` 结尾。

## 源码结构

- [`src/main.rs`](src/main.rs)：SDK 握手、`bind`、`invoke`、命令分发、进度面板、结果/错误响应与断线处理。
- [`src/protocol.rs`](src/protocol.rs)：无宿主依赖的 CRC、帧编解码、发送/接收状态机、重试/CAN/超时与 `Link` 抽象。
- [`src/files.rs`](src/files.rs)：文件大小限制、文件名/路径穿越校验、拒绝覆盖与独占创建保存。
- [`src/args.rs`](src/args.rs)：严格 JSON 字段解析。
- [`tests/protocol.rs`](tests/protocol.rs)：确定性模拟对端协议测试，覆盖多块往返、损坏帧/CRC、重试耗尽、超时、取消、序号回绕、4 MiB 边界、路径校验与 `0x1A` 裁剪。
- [`tests/host.rs`](tests/host.rs)：启动编译出的 `rustcom-xmodem.exe`，由模拟宿主按 API v5 JSON Lines 握手并充当对端，验证面板数、最终结果、文件重建、拒绝覆盖/穿越、回环拒绝、重试失败以及断线时无残留文件。

运行测试和打包示例目录：

```powershell
cargo test --offline --locked -p rustcom-xmodem
.\examples\xmodem\package.ps1
```

`package.ps1` 输出 `target/release/plugins/xmodem`（含 `plugin.json` 与 `rustcom-xmodem.exe`）。根目录签名打包流程会生成 `target/release/packages/xmodem.rcom-plugin`，可在「插件 → 安装签名包」预览确认后安装。

## 脱离宿主工作区独立构建

`rustcom-plugin-api + rustcom-plugin-sdk + examples/xmodem` 的依赖闭包不包含 `rustcom-plugin-host`、`rustcom-core` 或界面。复制这三个目录后，可在独立根目录写入最小 `Cargo.toml`：

```toml
[workspace]
members = ["crates/plugin-api", "crates/plugin-sdk", "examples/xmodem"]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"
license = "MIT"

[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

然后在该目录离线构建：

```powershell
cargo build --offline -p rustcom-xmodem
cargo test --offline -p rustcom-xmodem
```

首次在无锁文件目录构建时可省略 `--locked`，让 Cargo 根据本机缓存生成锁文件。实际编写自己的插件时建议保持相同的独立依赖边界，只依赖 `rustcom-plugin-api`、`rustcom-plugin-sdk`、`serde_json` 等协议与序列化库。

## 适用范围

- 仅实现 128 字节 SOH 块 XMODEM-CRC，不支持 STX 1K、校验和模式、YMODEM、断点续传或批处理文件信息。
- 协议测试使用模拟对端与模拟宿主，不依赖真实串口。连接真实目标前请确认对端支持标准 XMODEM-CRC，并先备份设备数据。
- 插件不修改起始串口参数；它使用 API v5 和 `serial.stream` 完成收发。需要临时切换波特率时应在清单声明 API v6 与 `serial.configure`，并按[协议参考](../../docs/protocol.md#串口绑定与调用)使用 `configure`。
- 模拟回环不模拟 XMODEM 设备，调用会返回错误。
