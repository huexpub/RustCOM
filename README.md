<div align="center">
  <img src="crates/ui/assets/rustcom.png" width="112" alt="RustCOM logo" />
  <h1>RustCOM</h1>
  <p><strong>Windows 串口调试与可扩展插件工作台</strong></p>
  <p>Rust + Tokio + GPUI · 多端口共享会话 · 原生日志工作台 · 独立进程插件体系</p>
  <p>
    <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/License-MIT-22c55e?style=flat-square"></a>
    <img alt="Rust 1.100.0" src="https://img.shields.io/badge/Rust-1.100.0-orange?style=flat-square&logo=rust&logoColor=white">
    <img alt="Windows x64" src="https://img.shields.io/badge/Platform-Windows%20x64-0078D4?style=flat-square&logo=windows&logoColor=white">
  </p>
  <p>
    <a href="docs/architecture.md">架构</a> ·
    <a href="docs/plugin-guide.md">插件开发</a> ·
    <a href="docs/protocol.md">协议参考</a> ·
    <a href="docs/features.md">功能与使用</a> ·
    <a href="docs/updates.md">更新</a> ·
    <a href="docs/README.md">文档目录</a>
  </p>
</div>

![RustCOM 主界面：串口日志、高亮、自动记录与缩略图](docs/screenshots/main.png)

## 亮点

RustCOM 把串口终端、日志分析工具和可扩展插件放进同一个原生 Windows 桌面程序。只安装主程序时即可完成日常串口调试；需要专用工具时，通过公开协议安装独立的签名插件，无需修改或重新编译主体。

### 串口调试

- 自动枚举串口，读取设备名称、厂商、USB VID/PID，支持按名称/厂商/端口做包含和排除正则过滤，默认隐藏蓝牙虚拟端口。
- 左侧串口参数面板采用设备端口卡片、3×4 等宽波特率网格与对齐分段参数行（数据位/校验位/停止位/流控），连接成功后自动收起，断开或异常时恢复展开。
- 顶部标题栏右侧提供 4 个紧凑图标按钮：**隐藏/显示左侧导航（`Ctrl+B`）**、**隐藏/显示右侧工具栏（`Ctrl+Shift+B`）**、**窗口置顶**（不被其它应用遮挡）与**深浅色主题切换**。
- 接收区顶部将 **`文本 | HEX | 记录`** 合并为统一图标胶囊，右侧提供空闲分块阈值徽标、跟随、暂停显示、**`− | +` 字体缩放（10–24px，即时持久化）**、导出弹窗与清屏；不同时间消息之间采用紧密统一行距。
- 发送区为一体化 shell 风格：可上下拖动并记住高度的多行输入区（`Enter` 发送、`Shift+Enter` 换行），顶部左对齐紧凑悬浮图标工具条（编码、行尾、DTR/RTS 控制线平铺切换与悬停说明）；HEX 输入自动规范为大写且字节间单空格分隔（如 `00 00`）。
- 真实串口异常断开后自动退避重连，保留窗口内日志和计数；不会自动重放中断的写入或插件操作。
- 串口会话按端口共享：串口页与多个插件可以同时观察同一端口，同参数复用同一会话和事务调度，不同端口并行运行。

### 高亮

- 内置 ANSI 转义颜色、常见日志级别和日志头识别，例如 `W (1300) mqtt: timeout` 中的级别、序号和模块会分别着色。
- 支持自定义文本/正则规则，可限定 RX/TX、大小写、命中部分或整行，并分别设置前景、背景和粗体，最多 32 条规则。
- 支持保存最多 16 套命名高亮方案，配置自动保存到个人目录，切换后立即重新分析现有日志。

### 搜索

- 在右侧「搜索」面板按普通文本或正则搜索，可选择区分大小写、全部/RX/TX 方向。
- 结果支持上一个/下一个循环定位，可开启「只看命中行」过滤文本视图，HEX、书签和导出仍保留完整原始记录。
- 搜索使用增量解析后的跨读取文本，半帧、粘包和跨数据块字符都能参与匹配。

### 日志缩略图

- 当前视图超过 32 行后，日志区右侧自动显示整段日志的时间轴缩略图，比滚动条更直观。
- 绿色/蓝色短线分别表示 RX/TX，橙色标记搜索命中，半透明区域显示当前视窗。
- 点击或拖动缩略图可快速跳转并退出跟随；点击「跟随」回到最新日志。高亮、筛选和搜索变化时自动更新，单纯滚动只重绘可视区域。

### 自保存、回放与导入导出

- 工具栏 `[文本 | HEX | 记录]` 胶囊中的「记录」一键开关自保存，连接期间自动把 RX 和 TX 合并保存为 `%LOCALAPPDATA%\RustCOM\history\yy-mm-dd-hhmmss.log`（JSON Lines 原始字节）。
- 「历史」列表按最近写入时间展示会话，支持只读回放、共享串口同步、搜索、高亮和书签，也支持「导入日志」打开外部 `.rcomlog` / `.log`。
- 点击「导出」弹出居中模态对话框，分为两组：
  - **程序格式（`.rcomlog`，v2）**：保存原始收发事件及当前显示模式、时间格式、分块阈值、高亮着色规则和已识别插件信息快照；导入回放时临时应用快照配色与识别徽标，返回实时后恢复原配置，不覆盖个人 `highlight.json`。
  - **窗口纯内容**：导出剥离 ANSI 的纯文本（`.txt`）、自适应反引号围栏的 Markdown（`.md`）与 Excel 友好 UTF-8 BOM CSV（`.csv`）；HEX 模式下输出大写空格分隔字节。
- 暂停显示和清屏不会中断记录。

### 原生日志工作台

- 日志支持相对计时或本机墙钟时间（精确到毫秒）、空闲时间自动分段（按波特率扣除线路传输耗时，文本与 HEX 显示共用同一阈值，原始事件与 CSV 保留每次读取）、紧密统一行距、字体 `− | +` 缩放（10–24px 并持久化到 `preferences.json`）、逐行展开原始 HEX、复制文本/HEX。
- 右侧工作区集中提供通知（轻量化单行气泡）、搜索、高亮、书签、扩展和运行状态，工具面板可展开、收起及调整宽度；全局设置采用两级导航（主分类下划线 Tab + 二级分段控件）。
- 书签可备注、复制原始 HEX、删除或定位到原始事件；运行面板只读显示人工待发队列、插件等待票据、当前事务和全部共享端口。
- 个人设置、高亮方案、日志和插件登记保存在 `%LOCALAPPDATA%\RustCOM`，与程序安装位置无关。

## 常用快捷键

| 快捷键 | 功能 |
|---|---|
| `Ctrl+B` | 隐藏 / 显示左侧功能导航栏 |
| `Ctrl+Shift+B` | 隐藏 / 显示右侧工具栏 |
| `Enter` / `Shift+Enter` | 发送区发送消息 / 换行 |

## 软件截图

> 截图使用模拟回环和合成日志数据（2026-12-20 拍摄，早于标题栏四图标组、一体化 `[文本 | HEX | 记录]` 胶囊、`− | +` 字体缩放、导出对话框与两级设置页签等界面迭代）。如需更新截图，请在纯模拟回环环境下重拍，避免带入真实串口或私有插件信息。

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/main.png" alt="RustCOM 串口终端主界面">
      <br><sub><b>主界面</b>：模拟回环收发、日志高亮、自保存进行中与右侧缩略图</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/search.png" alt="RustCOM 搜索面板与命中定位">
      <br><sub><b>搜索与命中定位</b>：跨读取文本搜索，命中计数、跳转列表与日志橙色高亮</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" width="100%" valign="top">
      <img src="docs/screenshots/highlight.png" alt="RustCOM 高亮配置面板">
      <br><sub><b>高亮配置</b>：ANSI、日志级别与日志头内置高亮、自定义规则和高亮方案</sub>
    </td>
  </tr>
</table>

## 下载与运行

从 [GitHub Releases](https://github.com/huexpub/RustCOM/releases) 下载最新的 `rustcom.exe`，或从源码运行：

环境要求：Windows x64、Rust 工具链（版本见 [`rust-toolchain.toml`](rust-toolchain.toml)）、Visual Studio C++ 构建工具和 Windows SDK。

```powershell
cargo run --locked
```

启动后默认选中模拟回环。点击「连接串口」，在文本或 HEX 模式发送数据，例如 HEX `41 54 00 FF`，日志应出现 4 字节 TX 与 RX。模拟回环只回显字节，不解析设备协议。连接真实设备前先断开模拟回环，在左侧选择 COM 口并确认参数；使用 USB 转 TTL 时请确认电平兼容并共地。

发布构建：

```powershell
cargo build --release --locked -p rustcom
```

主程序启动时可检查 GitHub 最新 Release，只下载并校验单个 `rustcom.exe`，由用户确认后替换重启并保留旧版本备份。插件通过清单中的 `update_url` 检查签名更新清单，只提示新版，不会自动安装。见[更新说明](docs/updates.md)。

## 插件开发

插件由一个独立可执行文件与 `plugin.json` 清单组成，宿主按需启动进程，通过标准输入输出的 JSON Lines 协议通信。插件界面分为两条独立线：

| 形态 | 清单声明 | 提供的能力 |
|---|---|---|
| 仅 Tab 插件 | 只声明顶层 `tab` | 左侧独立页；按清单 `groups` / `commands` / `fields`（文本、HEX、文件、目录）、确认与期限运行，或采用 API v7 声明式 UI / 嵌入自有原生窗口 |
| 仅扩展页插件 | 只声明 `serial_extensions` v4（API v8），省略 `tab` | 不生成左侧独立页；只在串口页右侧「扩展」栏出现，始终跟随串口页端口，适合观察配置、日志解码和轻量工具 |
| Tab + 扩展页插件 | 同时声明 `tab` 与 `serial_extensions` v4 | 左侧工作台和串口页扩展页并存；自有页可选择跟随或固定端口，扩展页可提供快捷指令、请求帧生成、解码与设备识别 |

扩展页由宿主统一渲染，插件通过离线 `describe` 返回快捷指令和请求模板，通过离线 `preview` 校验输入并生成完整线路帧（含 CRC/校验）与动态确认文案，通过 `execute` 经共享 FIFO 串口事务执行（`observe: true` 时为离线配置命令）；还支持被动的 RX/USB 设备识别（`detection`）和按需日志解码（`decode`）。Tab 页与扩展页共用同一进程协议、串口共享会话和签名打包流程。

```json
{
  "schema": 1,
  "id": "com.example.hello",
  "name": "Hello 工具",
  "tab": "Hello",
  "version": "0.1.0",
  "api_min": 1,
  "api_max": 1,
  "entry": "hello.exe",
  "capabilities": ["command"],
  "commands": [{ "id": "hello", "title": "打招呼" }]
}
```

- **Rust 插件**：[`rustcom-plugin-sdk`](crates/plugin-sdk/README.md) 封装握手、绑定、串口读写、流式读取、事务配置、面板和 API v7 运行时 UI 辅助，不依赖宿主或界面；API v8 扩展命令通过通用 `invoke` / `finish` / `error` 和 `rustcom_plugin_api` 类型处理。
- **Python 插件**：[`examples/python`](examples/python/README.md) 提供标准库协议客户端、面向 API v2–v6 的串口/pySerial 兼容适配器 `RustComSerial` 和 PyInstaller 打包脚本；扩展命令可直接使用通用 `invoke` / `result` 并用标准库 `json` 编解码。宿主不内嵌 Python 运行时。
- **插件自带图标（`icon_svg`）**：插件可在 `plugin.json` 中直接内联 `icon_svg`（`<= 8 KiB`，标准 `<svg>...</svg>`，禁止脚本/外链/事件处理器），随 `RCOM-PKG` v1 一起签名分发并优先于内置 `icon` 渲染，无需修改或重新编译主框架。
- **签名与安装**：`.rcom-plugin` 是未压缩单文件签名包，宿主验证 Ed25519 签名、平台、清单、长度和 SHA-256；安装时展示发布者公钥指纹、权限和命令变更，新插件默认禁用，升级保留回滚点。
- **安全提示**：插件进程拥有当前用户权限，宿主能力检查不等同于系统沙箱，只安装你信任的插件。私钥保存在仓库外，不能提交到源码或公开仓库。

完整的三类插件形态、清单字段、Tab 页输入与执行、API v7 UI、扩展页 `describe`/`preview`/`execute`/`observe`/`decode`、Rust/Python 示例、打包签名和升级流程见[插件开发指南](docs/plugin-guide.md)，主体分层见[主体框架与插件架构](docs/architecture.md)，扩展输入输出速查见[插件与扩展契约速查](docs/plugin-extension-contract.md)，线协议见[协议参考](docs/protocol.md)。

### 公共示例

| 示例 | 说明 |
|---|---|
| [`crc16`](examples/crc16/plugin.json) | 最小 Rust 离线命令插件，API v1 |
| [`xmodem`](examples/xmodem/README.md) | Rust SDK 长事务示例，API v5，XMODEM-CRC 文件收发、流式读取和进度面板 |
| [`python-echo`](examples/python/README.md) | Python 标准库客户端示例、pySerial 兼容适配器和 PyInstaller 单文件打包 |

### 打包签名

生成自己的发布密钥、用对应公钥构建宿主并打包公共示例：

```powershell
cargo build --release --locked -p rustcom-plugin-host --bin plugin-pack
$tool = '.\target\release\plugin-pack.exe'
$public = & $tool keygen D:\keys\plugins.pk8
$env:RUSTCOM_PUBLISHER_KEY = $public
.\package.ps1 -SigningKey D:\keys\plugins.pk8
```

产物位于 `target/release`：主程序 `rustcom.exe`、打包工具 `plugin-pack.exe`、示例目录 `plugins/{crc16,xmodem,python-echo}` 和签名包 `packages/*.rcom-plugin`。在应用「插件 → 安装签名包」中预览确认并启用。宿主只信任编译时内嵌的发布公钥（默认开发公钥，或 `RUSTCOM_PUBLISHER_KEY` 指定的公钥）；详细命令见[插件开发指南](docs/plugin-guide.md#9-打包签名与安装)。

## 项目结构

```text
apps/desktop/           Windows 桌面入口、图标和版本资源
crates/core/            串口会话、共享端口 Hub、FIFO 调度与日志缓冲
crates/ui/              GPUI 界面、日志/高亮/搜索/历史、插件 Tab 页与扩展栏
crates/analysis/        ANSI/UTF-8 解码、高亮、检索和被动设备匹配
crates/plugin-api/      插件清单、线协议类型、UI Schema 与串口扩展描述
crates/plugin-host/     插件进程宿主、扩展作业、串口绑定、签名包与更新检查
crates/plugin-ui/       有界原生面板和行内标注
crates/plugin-sdk/      Rust 插件同步客户端
examples/               公共示例插件（crc16、xmodem、python）
docs/                   用户文档、插件开发指南、架构说明与界面截图
```

## 文档

| 文档 | 内容 |
|---|---|
| [文档目录](docs/README.md) | 全部公开文档与示例入口 |
| [主体框架与插件架构](docs/architecture.md) | 主体分层、共享串口会话、插件进程边界、三类插件形态与输入/帧生成链路 |
| [编写插件](docs/plugin-guide.md) | 清单、三类插件形态、Tab 页输入与执行、API v7 UI、扩展页预览/执行、SDK、打包签名与安装 |
| [插件与扩展契约速查](docs/plugin-extension-contract.md) | API v8 扩展声明 v4、输入输出 JSON、扩展栏交互与常见易错点 |
| [协议参考](docs/protocol.md) | JSON Lines 消息、API v1–v8、串口事务、面板与扩展约束 |
| [功能与使用](docs/features.md) | 串口终端、日志、缩略图、搜索、高亮、历史、扩展页与设置 |
| [更新说明](docs/updates.md) | 主程序 GitHub Release 更新与插件签名清单 |
| [贡献指南](CONTRIBUTING.md) | 问题反馈、插件贡献和本地检查命令 |

## 参与贡献

欢迎提交问题反馈、文档改进、框架优化和公共示例插件。提交前请阅读[贡献指南](CONTRIBUTING.md)，并确保不提交私有插件、签名私钥或包含敏感设备信息的日志。

## 许可证

本项目采用 [MIT License](LICENSE) 开源。
