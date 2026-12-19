# XMODEM 示例插件（`rustcom.xmodem`）

`rustcom.xmodem` 是阶段 5「长事务与开发工具」的独立示例：通过 [`rustcom-plugin-sdk`](../../crates/plugin-sdk/README.md) 和 API v5 JSON Lines 协议验证长事务、二进制流、流式读取、进度、重试、取消与异常回收。它不链接宿主、UI 或串口核心，也不依赖 Python 或其他外部进程。

## 清单与命令

[`plugin.json`](plugin.json)：

- `id = "rustcom.xmodem"`，`tab = "XMODEM"`，`version = "0.1.0"`，`api_min = api_max = 5`，`entry = "rustcom-xmodem.exe"`。
- `capabilities = ["command", "serial.exchange", "serial.stream"]`。
- 分组「XMODEM 传输」下两个命令，均为 `serial = true`，带二次确认 `confirm`，并显式声明 `timeout_secs = 900`（≤ 900 上限）：

| 命令 | 标题 | JSON 字段 | 说明 |
|---|---|---|---|
| `send` | 发送文件（XMODEM-CRC） | `file`（`kind = "file"`） | 读取本地文件并发送到当前串口对端。路径 ≤ 2048 字节，必须是普通文件，大小 1 字节–4 MiB。 |
| `receive` | 接收文件（XMODEM-CRC） | `folder`（`kind = "folder"`）、`filename`（`kind = "text"`，默认 `received.bin`） | 接收对端文件并保存为所选目录中的**新** `.bin` 文件。 |

字段输入为 JSON 对象字符串，例如：

```json
{"file":"C:\\firmware\\app.bin"}
```

```json
{"folder":"C:\\firmware\\out","filename":"received.bin"}
```

## 接收文件的安全约束

- `folder` 必须为非空、存在的目录（≤ 2048 字节）；解析为规范路径后只拼接单个文件名称。
- `filename` 必须是单一 `.bin` 文件名（≤ 128 字节，大小写不敏感扩展名），拒绝 `/`、`\`、`:`、`* ? " < > |`、控制字符、`.`/`..`、以点或空格结尾、Windows 保留设备名（`CON`/`PRN`/`AUX`/`NUL`/`COM1..9`/`LPT1..9`）等；并再次校验路径组件，拒绝路径穿越。
- **拒绝覆盖已有文件**：业务开始前检查目标不存在；保存时使用 `create_new(true)` 原子拒绝并发出现同名文件，不会替换已有内容。因此本示例选择“拒绝覆盖”而不是“确认后替换”。
- 接收数据先保存在内存（上限 4 MiB），只有完整收到 EOT 并应答 ACK 后才创建目标文件；取消、断线或协议失败不会留下半截文件。写入过程中失败会删除刚创建的目标文件；若目标已存在，原文件保持不变。
- 若对端发送的数据超过 4 MiB（32768 个 128 字节块）或在任何数据块前收到 EOT，会发送 `CAN CAN` 并返回错误，不会保存文件。

## XMODEM-CRC 协议细节

- 标准 128 字节 SOH 块：`SOH(0x01) | block | ~block | 128 字节数据 | CRC 高字节 | CRC 低字节`，共 133 字节。
- CRC-16/XMODEM：多项式 `0x1021`、初值 `0`、不反射、无最终异或，按大端写入；计算范围为 128 字节数据域（不含 SOH/序号/补码）。已知向量 `b"123456789" -> 0x31C3`。
- 短末块用 `0x1A`（SUB）填充；块序号从 1 开始，到 255 后按 8 位回绕到 0、再回到 1，补码为 `!block`。
- 接收方以 `C`（`0x43`）启动 CRC 模式，并在启动前超时重发 `C`；收到数据块后校验补码、序号与 CRC，正确则 `ACK(0x06)`，错误或超时则 `NAK(0x15)`；重复的上一个序号块（例如 ACK 丢失）只重发 `ACK`，不重复追加数据。
- 发送方等待 `C` 后按块发送，每块等待 `ACK`，收到 `NAK` 或读超时则重发同一帧；全部确认后发送 `EOT(0x04)` 并等待 `ACK`。
- 重试上限为 10 次（`MAX_RETRIES`）；耗尽、收到不支持或持续无效的帧（包括 STX 1K 块）、等待超时等协议失败时，先发送 `CAN CAN`（两次 `0x18`）再返回失败，不会报告成功。对端发送 `CAN` 时直接按取消处理。
- 读超时 3 秒（`READ_TIMEOUT_MS`），SDK 每次 `read` 请求 `max_bytes = 4096`（宿主上限）；写帧/控制字节使用 SDK 的只写 `exchange`（`until` 为空、超时 5 秒）。
- 进度面板：先发 1 个初始面板，再发最多 6 个进度面板，成功后发 1 个最终面板，合计 ≤ 8（SDK 与宿主均限制每条命令最多 8 个 `view`）。发送/接收最终以 `result` 结束；参数、文件或协议失败以 `Response::Error`（`code = "xmodem_error"`）结束；宿主断线/取消时 SDK 返回错误，进程非零退出。
- 当前串口为宿主模拟回环（`bind.demo == true`）时，插件不模拟对端，直接以结构化错误拒绝，避免误报传输成功。

### 末尾 `0x1A` 填充歧义

标准 XMODEM 没有长度字段；接收方按标准去除每个数据块末尾的 `0x1A` 填充。因此**如果发送文件的真实内容也以 `0x1A` 结尾，接收方无法区分数据与填充，会把这些尾部字节当作填充截掉**（极端情况下全为 `0x1A` 的单块会得到空文件）。本示例在 README 与代码中明确记录该协议局限；往返测试使用的负载均不以 `0x1A` 结尾，并在中间嵌入 `0x00`、`0xFF`、`0x1A` 等二进制字节。

## 源码与测试

- [`src/main.rs`](src/main.rs)：SDK 握手、`bind`、`invoke`、命令分发、进度面板限流、结果/错误响应与断线处理。
- [`src/protocol.rs`](src/protocol.rs)：无宿主依赖的 CRC、帧编解码、发送/接收状态机、重试/CAN/超时与 `Link` 抽象。
- [`src/files.rs`](src/files.rs)：本地发送文件读取上限、文件名/路径穿越校验、拒绝覆盖与 `create_new` 保存。
- [`src/args.rs`](src/args.rs)：严格 JSON 字段解析。
- [`tests/protocol.rs`](tests/protocol.rs)：确定性模拟对端双向纯协议测试（多块二进制往返、CRC 向量、损坏帧/CRC 与丢失 ACK 重试、重试耗尽发送 CAN、超时、取消/断线传播、序号回绕、4 MiB 边界、路径/参数校验、末尾 `0x1A` 裁剪）。
- [`tests/host.rs`](tests/host.rs)：启动编译出的 `rustcom-xmodem.exe`，由伪宿主按 API v5 JSON Lines 握手并充当 XMODEM 对端，验证握手、面板数、最终结果、逐字节文件重建、拒绝覆盖/穿越、模拟回环拒绝、重试耗尽错误，以及宿主断开时非零退出且无成功结果/无残留文件。测试不链接 `rustcom-plugin-host` / `rustcom-core`。

运行：

```powershell
cargo test --offline --locked -p rustcom-xmodem
.\examples\xmodem\package.ps1
```

打包脚本输出 `target/release/plugins/xmodem`（含 `plugin.json` 与 `rustcom-xmodem.exe`）。根目录 `./package.ps1` 一并生成 `target/release/packages/xmodem.rcom-plugin` 签名离线包，可在「插件 → 安装签名包」预览确认后安装。

## 脱离宿主工作区独立构建

`rustcom-plugin-api + rustcom-plugin-sdk + examples/xmodem` 的依赖闭包不包含 `rustcom-plugin-host`、`rustcom-core` 或 UI。由于 `crates/plugin-api` 使用工作区继承，独立副本需附带一个最小根 `Cargo.toml`：

1. 将 `crates/plugin-api`、`crates/plugin-sdk`、`examples/xmodem` 原样复制到一个空目录。
2. 在目录根写入：

```toml
[workspace]
members = ["crates/plugin-api", "crates/plugin-sdk", "examples/xmodem"]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"

[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

3. 在该目录离线构建与测试：

```powershell
cargo build --offline --locked -p rustcom-xmodem
cargo test --offline --locked -p rustcom-xmodem
```

（首次无锁文件时可省略 `--locked` 让 Cargo 仅用本机缓存生成锁文件。）

## 限制

- 仅实现 128 字节 SOH 块 XMODEM-CRC；不支持 STX 1K 块、校验和（checksum）模式回退、YMODEM、断点续传或批处理文件信息。
- 末尾 `0x1A` 数据会被当作填充裁剪（协议固有限制，见上）。
- 未在真实硬件/真实串口上验证；验证范围为模拟对端与伪宿主进程测试，符合阶段 5 离线验收范围。
- 接收路径在完整收到 EOT 后才写文件；若本地写入失败发生在 EOT ACK 之后，插件返回错误且对端可能已结束发送，但插件不会报告成功。
- 不控制串口参数/波特率；需宿主提供 API v5 且清单声明 `serial.stream`。
- 模拟回环不模拟 XMODEM 设备，调用会返回错误。
