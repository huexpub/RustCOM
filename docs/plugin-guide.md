# 编写 RustCOM 插件

[文档目录](README.md) · [协议参考](protocol.md) · [更新与分发](updates.md)

RustCOM 插件是一个独立的可执行文件加上一份 `plugin.json` 清单。宿主按需启动插件进程，通过标准输入输出交换 JSON Lines 消息，管理权限、串口事务、界面和离线签名包。插件进程拥有当前用户的系统权限，宿主不提供沙箱，只安装你信任的插件。

插件可以只做离线计算，也可以读取串口、执行共享串口事务、显示进度表格、在串口页右侧扩展区提供操作，或通过 RX/USB 特征被动态识别并自动激活到当前串口。插件业务代码独立于主体仓库，不需要重新编译主程序。

## 1. 插件目录与清单

一个可以打包的插件目录只能包含两个普通文件，不能有子目录或符号链接：

```text
my-plugin/
  plugin.json
  my-plugin.exe
```

`plugin.json` 使用 UTF-8 编码，最大 256 KiB。入口 `entry` 必须与清单在同一目录，是不含路径的小写 `.exe` 文件名。宿主拒绝额外字段、未知版本和不符合约束的清单。

### 最小离线插件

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
  "commands": [
    { "id": "hello", "title": "打招呼" }
  ]
}
```

启用后左侧会出现 `Hello` 页签，页面上提供「打招呼」按钮。此插件只使用离线命令协议，不接触串口。

### 串口工具插件

```json
{
  "schema": 1,
  "id": "com.example.device",
  "name": "设备工具",
  "tab": "设备",
  "version": "0.1.0",
  "api_min": 6,
  "api_max": 6,
  "entry": "device-tool.exe",
  "capabilities": [
    "command",
    "serial.exchange",
    "serial.control",
    "serial.stream",
    "serial.configure",
    "serial.flash"
  ],
  "groups": [
    {
      "title": "常用操作",
      "hint": "读取设备状态或修改运行参数。",
      "planned": ["批量升级"]
    }
  ],
  "commands": [
    {
      "id": "read_status",
      "title": "读取状态",
      "serial": true,
      "group": "常用操作",
      "fields": [
        { "id": "address", "label": "设备地址", "kind": "hex", "default": "0x01" }
      ],
      "confirm": "将向当前串口设备发送查询命令。",
      "timeout_secs": 15
    },
    {
      "id": "reconfigure",
      "title": "切换波特率并清空输入",
      "serial": true,
      "group": "常用操作",
      "timeout_secs": 10
    }
  ],
  "update_url": "https://downloads.example.org/device/latest.json"
}
```

### 清单字段

插件自有窗口通过 `ui_host_state.theme` 接收 RustCOM 已解析的外观模式。核心设置支持 `dark` 和 `light`，在插件初始化后及模式变化时推送。主题协议仅定义模式，具体颜色、布局和控件样式由插件自行设计。推荐插件分别提供完整的暗色和亮色主题，以语义角色选择当前主题的颜色。缺少该字段时按 `dark` 处理，以兼容旧宿主消息。

| 字段 | 约束与含义 |
|---|---|
| `schema` | 固定为 `1` |
| `id` | 全局唯一，1–64 个小写 ASCII 字母、数字、点、下划线或连字符，首字符为字母或数字 |
| `name` | 非空，最多 64 字符，不含控制字符 |
| `version` | SemVer 版本号，例如 `0.1.0`、`1.2.0-beta.1` |
| `api_min`、`api_max` | 插件支持的协议闭区间；宿主协商 `min(api_max, 7)`，并要求 `api_min <= 协商值` |
| `entry` | 插件目录内的可执行文件名，使用与 `id` 相同的字符规则并以 `.exe` 结尾 |
| `tab` | 可选，自有页签的短名称，非空且最多 12 字符；省略时由 `name` 推导 |
| `capabilities` | 插件需要的能力，见下表；只能声明已实现的能力 |
| `commands` | 最多 16 条命令，`id` 在插件内唯一，`title` 非空且最多 64 字符 |
| `groups` | 可选，最多 8 组，按顺序展示在自有页；`title` 非空唯一且最多 32 字符，`hint` 最多 256 字符，`planned` 最多 12 项且每项最多 64 字符 |
| `update_url` | 可选，HTTPS URL，不接受登录信息或片段；用于检查签名插件更新，见[更新](updates.md) |
| `serial_extensions` | 可选，串口页扩展描述 v1/v2，仅 API v4–v7 使用，见后文。串口页扩展区由 RustCOM 核心拥有，插件提供检测、面板和动作声明 |
| `contributes` | API v7 可选，声明自有 Tab、侧栏、工具栏和浮动操作，需要 `ui` 能力 |
| `ui` | API v7 可选，单页声明式 UI Schema；不能与顶层 `contributes` 同时使用 |
| `ui_presentation` | API v7 可选，`schema`（默认，宿主渲染）或 `embedded_window`（插件自有窗口，需 `ui` + `ui.embedded`，不能再声明 `ui`/`contributes`） |

命令字段：

| 字段 | 约束与含义 |
|---|---|
| `id`、`title` | 必填，规则同插件标识和标签 |
| `serial` | 布尔值，默认 `false`；为 `true` 时命令需要通过串口会话执行 |
| `demo_only` | 仅允许用于 `serial` 命令；为 `true` 时只在模拟回环端口执行，真实串口拒绝 |
| `group` | 可选，必须引用 `groups` 中声明的 `title`，否则命令放在末尾备用区 |
| `fields` | 最多 6 个声明式输入字段；`kind` 可为 `text`、`hex`、`file`、`folder`，`default`/`placeholder` 最多 512 字符，`id` 在命令内唯一 |
| `confirm` | 可选二次确认文案，非空且最多 256 字符；非空时点击命令先确认再启动进程 |
| `timeout_secs` | 可选命令总期限，`1–900` 秒；省略时离线命令默认 5 秒，串口 v2–v5 默认 12 秒，API v6 默认 45 秒 |

界面把有 `fields` 的命令值序列化为 JSON 对象字符串，作为 `invoke.input` 传给插件。例如上面的 `read_status` 会收到 `{"address":"0x01"}`。没有声明字段时，离线命令使用插件页的 HEX 输入框，串口命令收到空字符串。必填字段为空或没有选择文件/目录时，界面在启动进程前拒绝执行。

### 能力与版本

| 能力 | 最低 API | 约束与效果 |
|---|---|---|
| `command` | 1 | 声明命令；`commands` 非空时必须声明。纯观察插件可以没有命令 |
| `serial.observe` | 2 | 开启只读观察，接收 RX/TX 事件批次并更新面板；不占用写权 |
| `serial.exchange` | 2 | 声明至少一条 `serial: true` 命令，允许串口读写事务 |
| `serial.control` | 3 | 同时需要 `serial.exchange`，允许事务内申请 DTR/RTS，每条命令最多 32 次 |
| `serial.flash` | 4 | 同时需要 `serial.exchange`，向用户展示长时写入权限标记，适合配合 `timeout_secs` 使用 |
| `serial.stream` | 5 | 同时需要 `serial.exchange`，允许无结束符分块读取和最多 262144 次流式操作 |
| `serial.configure` | 6 | 同时需要 `serial.exchange`、`serial.stream` 和 `serial.control`，允许事务内改波特率、清输入、查询未读字节数 |
| `ui` | 7 | 声明自有页面的声明式 UI Schema / 贡献点或插件自有窗口的基础 UI 权限 |
| `ui.runtime` | 7 | 需要 `ui`；允许持久 UI 工作进程接收事件并运行时 `ui_update` 替换已声明 Tab/侧栏内容 |
| `ui.embedded` | 7 | 需要 `ui`；允许插件在自身进程中创建原生窗口，由宿主嵌入左侧 Tab 区域并转发宿主能力 |

`serial` 命令至少要求 `serial.exchange`，`demo_only` 只能标记在 `serial: true` 命令上。协议版本协商为 `min(api_max, 7)`，插件在握手时应使用同一版本。

## 2. 声明式插件 UI（API v7）

API v7 插件可以完全声明自有页面的布局和内容，宿主不按插件 ID 硬编码页面。页面由版本化的 UI Schema 描述，宿主校验后用原生 GPUI 控件绘制；插件不能注入 GPUI 对象、HTML、CSS、闭包或任意宿主操作。

最完整的形式是清单中的 `contributes`：

```json
{
  "api_min": 7,
  "api_max": 7,
  "capabilities": ["command", "serial.exchange", "ui"],
  "contributes": {
    "tabs": [
      {
        "id": "main",
        "title": "设备控制",
        "icon": "info",
        "ui": {
          "version": 1,
          "root": {
            "type": "stack",
            "children": [
              { "type": "host_slot", "slot": "connection" },
              {
                "type": "card",
                "title": "读取状态",
                "children": [
                  { "type": "form", "id": "read", "command": "read_status" },
                  { "type": "button", "id": "ping", "label": "广播探测", "action": { "type": "command", "command": "quick_ping" } }
                ]
              }
            ]
          }
        }
      }
    ],
    "sidebar_panels": [
      { "id": "status_log", "title": "实时日志", "ui": { "version": 1, "root": { "type": "stack", "children": [{ "type": "host_slot", "slot": "panels" }] } } }
    ],
    "toolbar": [
      { "id": "quick_info", "title": "读取信息", "icon": "info", "command": "quick_info" }
    ],
    "floating_actions": [
      { "id": "reset", "title": "解除静默", "icon": "refresh", "command": "discover_reset" }
    ]
  }
}
```

约束：

- `contributes.tabs` 按顺序显示为插件页内部页签；`sidebar_panels` 显示在右侧；`toolbar` 和 `floating_actions` 只能引用无输入字段的已声明命令。
- `serial_extensions` 由 RustCOM 核心统一渲染在串口页右侧「扩展」栏。插件提供检测规则、结构化字段和动作声明，不能向串口页注入任意 GPUI 控件或窗口，也不改动串口日志主体或添加浮动覆盖层。
- 命中 `detection` 后核心自动激活命中的扩展并展开右侧「扩展」栏。若尚未识别，用户点击右侧「扩展」时会先提示选择要激活的插件，激活后再显示该插件的操作与面板。识别结果不启动探测进程，连接代次变化、断开、插件禁用/移除/更新时清除。
- 扩展动作点击后直接进入当前串口的共享事务队列，不叠加额外确认弹窗；宿主仍校验清单声明、插件启用状态、端口匹配、连接代次、动作白名单和串口队列。
- 也可使用顶层单页 `ui: { "version": 1, "root": ... }`，但不能与 `contributes` 同时声明。
- Schema v1 最多 8 层嵌套、256 个节点、每个容器 64 个子项；文本和标题有长度上限。
- 布局容器：`stack`、`row`、`columns`、`card`、`toolbar`、`tabs`、`divider`。
- 展示控件：`heading`、`text`、`badge`、`key_value`、`alert`、`progress`、`code`、`list`、`table`、`empty`。
- 交互控件：`button`（`command` 或 `event` 动作）、`form`（渲染某条命令的全部字段并通过宿主命令管线提交，保留 `confirm` 和串口限制）。
- 宿主插槽 `host_slot`：`connection`（串口、连接状态、端口选择和只读观察）、`panels`（插件返回的面板/日志）、`result`（运行状态、输出和错误）。插件决定插槽位置，宿主决定内容。
- 所有命令动作都经过现有权限检查：命令必须已在清单声明，串口命令需要 `serial.exchange` 和已连接会话，危险命令仍弹出二次确认。

需要动态更新页面时，插件声明 `ui.runtime` 能力并由宿主启动持久 UI 工作进程。握手后宿主发送 `ui_init`，插件用 `ui_update` 注册清单声明的 Tab/侧栏 ID；之后宿主用 `ui_event` 传递按钮事件（动作 `type: "event"`），插件可再次发送 `ui_update` 并用 `result`/`error` 结束该次事件。每个请求最多 8 次更新，单次响应最多 5 秒，初始化最多 10 秒。

### 插件自有窗口（`embedded_window`）

若插件需要完全自由的界面（自定义布局、控件树、动画或第三方 GPUI 组件），可在 `plugin.json` 声明：

```json
{
  "api_min": 7,
  "api_max": 7,
  "ui_presentation": "embedded_window",
  "capabilities": ["command", "serial.observe", "serial.exchange", "ui", "ui.embedded"]
}
```

约束与流程：

- 嵌入模式不能同时声明 `ui` 或 `contributes`；由插件可执行进程自己创建并渲染原生窗口（Windows 下为 HWND）。
- 宿主启动持久 UI 进程（环境变量 `RUSTCOM_PLUGIN_UI_MODE=embedded_window`），握手后发送 `ui_window_init`；插件用 `ui_window` 返回 HWND 并以 `result` 结束初始化（限时 15 秒）。
- 宿主把该 HWND 设为主窗口的子窗口，按左侧 Tab 内容区（排除标题栏、导航、状态栏、右栏和已打开侧面板）同步位置、大小与显隐；切走 Tab 只隐藏、不杀进程。
- 插件通过 `ui_command` 请求宿主执行清单中声明的命令，宿主通过 `ui_command_result` 回传结果，并用 `ui_panel` 推送命令/观察进程的面板。插件仍不直接打开串口，串口读写完全由宿主执行。
- 宿主通过 `ui_host_state` 推送连接状态和可选端口；插件通过 `ui_host_action`（`select_port`、`configure_port`、`open_port`、`close_port`、`reconnect_port`、`toggle_observer`、`cancel_command`）请求宿主能力动作，宿主用 `ui_host_result` 回复结果。`configure_port` 可携带独立于 RustCOM 串口页的 `port`、`baud`、`data_bits`、`parity`、`stop_bits`、`flow_control` 和 `open` 标志，适用于插件自定义串口配置窗口；实际打开、关闭、参数校验与共享会话冲突检查仍由宿主执行。
- **插件弹窗完全由插件自由设计。** 插件可以在自己的 GPUI 窗口中创建配置弹窗、确认弹窗、表单、向导、进度层、错误提示和自定义遮罩，决定弹窗的布局、尺寸、颜色、图标、按钮文字、输入字段、键盘交互和状态管理。RustCOM 不会把这些弹窗改写成宿主页面，也不限制插件使用 GPUI 或其他随插件分发的原生 UI 组件。
- 嵌入式插件的自由范围是插件自己的窗口客户区。弹窗应绘制在该窗口内部，背景区域应由插件自己处理输入阻断和焦点恢复。插件也可以创建额外的原生窗口，但必须自行处理窗口生命周期、焦点、DPI、位置、关闭和宿主退出；RustCOM 只管理通过 `ui_window` 注册的主嵌入窗口。一般配置和确认弹窗优先使用插件窗口内的模态层，避免额外顶层窗口脱离宿主。
- **自由 UI 不等于绕过宿主权限。** 串口打开、串口参数实际应用、命令执行、事务排队、取消、会话代次和危险操作仍必须通过宿主协议或声明的命令完成。插件可以自定义“修改地址”“重启”“进入 IAP”“OTA”等确认内容，但点击确认后仍由宿主校验权限、连接状态和命令清单，再执行串口事务。
- 如果插件需要与 RustCOM 主窗口共享状态，应通过 `ui_host_action` / `ui_host_result` 或声明式命令通道传递结构化请求，不要依赖修改宿主布局、注入宿主 GPUI 控件或模拟鼠标键盘。
- 协议细节与示例见 [`docs/protocol.md`](protocol.md)。

## 3. 插件进程生命周期

每次调用启动一个新进程，工作目录为插件目录。标准输出只承载协议 JSON Lines，每行含换行最多 65,536 字节，UTF-8 编码，写完立即刷新；诊断日志写到标准错误，宿主会读取并在界面上显示，保留的诊断内容有上限。

一次离线调用：

```jsonl
{"type":"hello","api":1,"plugin":"com.example.hello"}
{"type":"ready","api":1,"plugin":"com.example.hello"}
{"type":"invoke","id":1,"command":"hello","input":"RustCOM"}
{"type":"result","id":1,"output":"Hello, RustCOM"}
```

一次串口调用（API v6）：

```jsonl
{"type":"hello","api":6,"plugin":"com.example.device"}
{"type":"ready","api":6,"plugin":"com.example.device"}
{"type":"bind","generation":3,"demo":false,"usb_jtag":false}
{"type":"invoke","id":1,"command":"read_status","input":"{\"address\":\"0x01\"}"}
{"type":"view","id":1,"panel":{"title":"设备状态","rows":[["温度","25 °C"]],"logs":[],"notes":[]}}
{"type":"result","id":1,"output":"读取完成"}
```

规则：

- 握手必须核对 `api` 和插件 `id`，`ready` 原样返回。
- 串口命令在 `invoke` 前收到 `bind`，字段见[协议参考](protocol.md#串口绑定与调用)。离线命令没有 `bind`。
- `invoke.id` 由宿主分配；后续 `exchange`、`read`、`configure`、`lines`、`view` 和最终 `result`/`error` 都使用同一个请求 ID。
- 每条命令以恰好一条 `result` 或 `error` 结束，然后以状态 0 退出。协议错误、异常退出或多余输出会被宿主视为失败。
- 失败时返回结构化错误，例如 `{"type":"error","id":1,"code":"invalid_arg","message":"参数无效"}`，不要把错误写到标准输出。

纯观察插件不接收 `invoke`，而是保持进程并接收 `events` 批次，用带事件请求 ID 的 `view` 回复；宿主最多同时运行 8 个观察进程。每个插件 ID 同时只允许一条命令或一个观察进程，不同插件 ID、不同端口可以并发。

## 4. 使用 Rust SDK

Rust SDK 位于 `crates/plugin-sdk`，只依赖 `rustcom-plugin-api`、`serde_json` 和 `hex`，不链接宿主、核心或界面。将 SDK 与示例一起复制到独立仓库或直接用路径依赖即可构建。

最小实现：

```rust
use rustcom_plugin_sdk::Client;

const ID: &str = "com.example.hello";

fn run() -> Result<(), String> {
    let mut client = Client::connect_stdio(ID, 1).map_err(|e| e.to_string())?;
    let call = client.invoke().map_err(|e| e.to_string())?;
    if call.command == "hello" {
        client.finish(format!("Hello, {}", call.input)).map_err(|e| e.to_string())?;
    } else {
        client.error("unknown_command", "未知命令").map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{ID}: {error}");
        std::process::exit(1);
    }
}
```

串口命令使用 `bind` 和串口方法：

```rust
use rustcom_plugin_api::Panel;
use rustcom_plugin_sdk::Client;

let mut client = Client::connect_stdio("com.example.device", 6).map_err(|e| e.to_string())?;
let bind = client.bind().map_err(|e| e.to_string())?;
let call = client.invoke().map_err(|e| e.to_string())?;

// bind.demo 表示当前为模拟回环，bind.usb_jtag 表示 USB-Serial/JTAG 设备。
let _ = (bind.demo, bind.usb_jtag);

// API v6：可选临时波特率、清空输入，并返回未读字节数。
let waiting = client.configure(Some(460800), true).map_err(|e| e.to_string())?;

// 写后等待结束符；tx 和 until 各最多 4096 原始字节。
let reply = client.exchange(&[0x01, 0x03, 0x00, 0x00, 0x00, 0x01], &[], 1000)
    .map_err(|e| e.to_string())?;

// API v5+ 流式读取；返回 Ok(None) 表示本次读取超时，租约仍然有效。
let chunk = client.read(4096, 500).map_err(|e| e.to_string())?.unwrap_or_default();

// 需要二进制帧聚合时使用 read_quiet，例如 3–5 个字符时间。
let frame = client.read_quiet(4096, 500, 5).map_err(|e| e.to_string())?.unwrap_or_default();
// 宿主按静默窗口聚合，不依赖 CR/LF。

// 事务内控制线，需要 serial.control；返回宿主确认的实际 DTR/RTS 状态。
let lines = client.control_lines(Some(true), Some(false)).map_err(|e| e.to_string())?;
let _ = (waiting, reply, chunk, lines.dtr, lines.rts);

client.view(Panel {
    title: "结果".into(),
    rows: vec![["状态".into(), "完成".into()]],
    ..Panel::default()
}).map_err(|e| e.to_string())?;
client.finish("完成").map_err(|e| e.to_string())?;
```

常用方法：

| 方法 | 用途 |
|---|---|
| `connect_stdio(plugin, api)` / `connect` | 握手并校验宿主 `hello` |
| `bind` / `invoke_with_bind` / `invoke` | 读取串口绑定或调用；混合插件可用 `invoke_with_bind()` 同时兼容离线和串口 |
| `write(tx, timeout_ms)` | 只写事务，等价于空 `until`，要求宿主返回空数据 |
| `exchange(tx, until, timeout_ms)` | 写入并等待结束符，返回截至结束符的数据，保留尾部 |
| `read(max_bytes, timeout_ms)` | API v5+ 流式读取，1–4096 字节；超时返回 `None` |
| `configure` / `set_baud_rate` / `reset_input_buffer` / `in_waiting` | API v6 事务参数操作 |
| `control_lines` / `lines` | API v3+ DTR/RTS，需要 `serial.control` |
| `view` | 发送面板，每条命令最多 8 次 |
| `finish` / `result` / `error` | 以结果或业务错误结束调用 |

完整类型定义和错误语义见 [`crates/plugin-api/src/lib.rs`](../crates/plugin-api/src/lib.rs) 与 [`crates/plugin-sdk/README.md`](../crates/plugin-sdk/README.md)。`examples/xmodem` 是使用 SDK 的完整流式长事务示例。

## 5. 使用 Python 客户端

`examples/python/rustcom_plugin.py` 是只依赖 Python 标准库的客户端，支持 API v2–v6 握手、离线/串口混合调用、观察者事件、面板和串口操作。将 `rustcom_plugin.py` 与插件脚本放在同一目录，或通过 PyInstaller 一起打包为单个 `.exe`。宿主不内嵌 Python 运行时。

```python
from rustcom_plugin import PluginClient
from rustcom_serial import RustComSerial

client = PluginClient.connect("com.example.device", 6)
binding = client.bind_optional()  # 串口命令返回 bind 字典，离线命令返回 None
call = client.invoke()            # 两种命令都通过 invoke 激活请求 ID
if binding is None:
    client.result("离线命令结果")
else:
    port = RustComSerial(client, baudrate=115200, timeout=1)
    client.result(str(port.in_waiting))
```

常用方法：

| 方法 | 用途 |
|---|---|
| `PluginClient.connect(plugin, api)` | 握手并校验宿主消息 |
| `bind()` / `bind_optional()` / `invoke()` | 串口绑定、混合绑定和调用 |
| `exchange(tx, until, timeout_ms=...)` | 写并等待结束符，返回 `bytes` |
| `write(tx, timeout_ms=...)` | 只写事务，要求回复为空 |
| `read(max_bytes, timeout_ms)` | API v5+ 读取；超时返回 `None`，租约仍有效 |
| `configure(baud=None, purge=False)` | API v6：返回清输入后的未读字节数 |
| `lines(dtr=None, rts=None)` | API v3+ 控制线，返回 `LineState(dtr, rts)` |
| `view(panel)` / `result(output)` / `error(code, message)` | 面板和收尾 |
| `event()` | 纯观察者读取一批 `events` 原始字典 |

`examples/python/rustcom_serial.py` 在 `PluginClient` 上提供 `RustComSerial`，实现了面向已有工具的 pySerial 兼容子集：`read`、`write`、`in_waiting`、`inWaiting`、`timeout`、`write_timeout`、`baudrate`、`dtr`/`rts`、`setDTR`/`setRTS`、`reset_input_buffer`、`close`/`open` 等。物理串口始终由宿主持有，`RustComSerial` 只通过 API v6 代理读写；使用它时清单应声明 `serial.configure`、`serial.stream`、`serial.control` 和 `serial.exchange`，并设置 `api_min = api_max = 6`。标准输出专用于协议，已有工具的日志请重定向到标准错误。

Python 示例使用 PyInstaller 打包：

```powershell
.\examples\python\package.ps1
```

## 6. 串口事务、观察与共享

- **串口由宿主持有**。插件不打开系统 COM 句柄，而是在自有页签选择「跟随串口页」或固定另一个端口。同端口同参数由核心共享同一个会话和事务调度；参数不一致会拒绝，不同端口可以并行。
- **API v6 使用 FIFO 票据**。调用先在连接上排队，等待期间不启动插件进程、不碰串口；到达队首才取得事务。每条连接最多 32 个等待票据，每条最多 32 条人工待发队列分开计数，已经接受的人工发送保持在票据之前。API v1–v5 遇到忙或人工待发时返回「串口忙」。
- **事务内资源自动恢复**。事务开始时记录 DTR/RTS 与波特率；正常结束、取消、断线或失败后宿主尝试还原。修改参数使用 `configure`，不要依赖进程自己恢复。
- **写入与响应分离**。`write` 只写不等待结束符；`exchange` 写后等待一个结束符或超时；`read` 按块读取不等待结束符，读取超时保留事务租约。命令结束时以 `result`/`error` 收尾，宿主取消或断线会使 SDK 返回错误，进程应非零退出而不要报告成功。
- **模拟回环与真实设备**。`bind.demo == true` 表示当前是内置模拟回环，只回传字节，不模拟业务协议。清单 `demo_only` 命令只允许在回环执行；涉及真实设备写入、复位或擦写的命令应提供 `confirm` 和合适的 `timeout_secs`。
- **只读观察**。声明 `serial.observe` 后，插件页提供观察开关；观察进程收到 `events` 并回复面板，不占用写权，可以在终端和工具同时收发时读取完整流。收到的每个事件包含序号、相对时间、方向和 HEX 原始字节；详细结构见[协议参考](protocol.md#观察事件与面板)。

## 7. 面板与串口页扩展

命令执行过程中可以随时调用 `view` 返回原生面板，最多 8 次；同名面板会更新行并追加日志。一个 `panel` 包含标题、最多 32 行键值对、最多 32 条日志，以及（观察模式下的）最多 64 条行内标注；单个字符串最多 512 字节。观察标注的 `notes` 使用事件序号和字节范围关联日志行。

### `serial_extensions` v1/v2

插件可在清单中声明 `serial_extensions`，由串口页右侧「扩展」栏统一呈现面板和操作。宿主只验证声明，不按插件 ID 硬编码。v2 示例：

```json
{
  "serial_extensions": {
    "version": 2,
    "detection": {
      "title": "示例设备",
      "rx_patterns": ["^BOOT:ready$"],
      "rx_hex_patterns": ["FE A5"],
      "usb": [{ "vid": "1234", "pid": "5678" }, { "vid": "abcd" }]
    },
    "actions": [
      { "id": "reset", "command": "reset", "effect": "control" }
    ],
    "floating": ["reset"]
  }
}
```

- `panels` 中每个面板的 `view` 必须为 `key_value`，`fields` 为 1–16 个唯一字段名，`actions` 只能引用 `query` 动作。`toolbar` 和 `floating` 只能引用 `control` 动作。每个动作都要被面板、`toolbar` 或 `floating` 之一引用；传递这些字段的插件仍兼容，控制动作统一显示在右侧「扩展」工具的快捷操作区。
- 动作引用的 `command` 必须是本插件中同 ID、无输入字段的串口命令，并且插件声明 `serial.exchange` 与 `serial.control`（API v4–v7）。
- 面板查询动作由串口页调用时，`invoke.input` 为固定字符串 `{"serial_extensions":1}`；命令返回的 `result.output` 是结构化 JSON 字符串 `{"version":1,"fields":[["status","正常"]]}`，字段名必须属于面板且最多 16 项，值最多 256 字节。控制动作输入为空，返回普通文本结果。
- `version: 2` 支持可选的 `detection` 和 `floating`。检测仅观察当前已连接串口页会话已有的 RX 和端口枚举的 USB VID/PID，不额外打开串口、不启动插件进程、不发送探测命令；RX 正则忽略大小写并支持跨行锚点，在 16 KiB 滚动尾窗中匹配；`rx_hex_patterns` 支持对原始 RX 字节做十六进制字节串匹配（例如二进制协议的 `FE A5` 帧头），在 4 KiB 滚动字节尾窗中匹配。任一正则、字节串或 USB 条件命中后，核心自动激活对应扩展并展开右侧「扩展」工具；连接代次或端口变化、断开、插件禁用/移除/更新时清除识别状态。
- 若尚未识别，点击右侧「扩展」会显示可激活的插件列表，选择插件后立即显示其操作和面板；同一连接上可以切换其他可用扩展。串口主日志、顶部操作区和日志主体不显示插件徽标、快捷条或浮动卡片。
- 点击右侧「扩展」中的动作会直接通过宿主发起已声明的串口命令，不增加额外确认界面；宿主仍检查插件启用状态、端口匹配、连接代次、动作白名单和共享事务队列。控制类动作建议在命令清单中保留必要的 `confirm` 说明，宿主不会把扩展按钮扩展到任意未声明命令。
- 完整的扩展描述字段、数量上限和观察/检测规则见[协议参考](protocol.md#串口扩展描述-v1v2)。无效或未知版本的扩展会被跳过，但不影响插件自有页签。

## 8. 打包、签名与安装

### 准备入口与目录

- **Rust 插件**：按 [XMODEM 示例](../examples/xmodem/README.md#脱离宿主工作区独立构建) 或 [`crates/plugin-sdk/README.md`](../crates/plugin-sdk/README.md) 构建独立的 `*.exe`。只把 `plugin.json` 与声明的入口 `*.exe` 放进插件目录。
- **Python 插件**：用 PyInstaller 等工具打包成单文件 `.exe`，例如 [`examples/python/package.ps1`](../examples/python/package.ps1)。Python 运行时随插件包分发，不进入主体。
- 其他语言只需能作为独立进程运行并通过标准输入输出收发 JSON Lines。

### 生成密钥并签名

`plugin-pack` 负责离线单文件包。包格式为 `RCOM-PKG` v1，包含签名元数据、清单原文、入口程序和 64 字节 Ed25519 签名；平台固定校验 `windows-x86_64`，清单最大 64 KiB，入口最大 64 MiB。目录中多出文件、子目录、符号链接或入口摘要不符都会拒绝。

```powershell
# 首次可从工作区构建工具
cargo build --release --locked -p rustcom-plugin-host --bin plugin-pack
$tool = '.\target\release\plugin-pack.exe'

# 在仓库外生成私钥并打印对应公钥
$public = & $tool keygen D:\keys\plugins.pk8
$public

# 打包：目录必须正好是 plugin.json 和入口 exe
& $tool pack D:\dist\hello D:\keys\plugins.pk8 D:\dist\hello.rcom-plugin
```

宿主只信任编译时内嵌的插件发布公钥：默认是内置开发公钥，私有或正式发行可用编译期环境变量 `RUSTCOM_PUBLISHER_KEY` 替换为 64 位十六进制公钥。使用自己的密钥构建宿主并打包公共示例：

```powershell
$public = & $tool keygen D:\keys\plugins.pk8
$env:RUSTCOM_PUBLISHER_KEY = $public
.\package.ps1 -SigningKey D:\keys\plugins.pk8
```

`RUSTCOM_PUBLISHER_KEY` 与 `.rcom-plugin` 发布公钥必须对应，否则安装会在签名验证阶段拒绝。私钥只保存在仓库外或构建产物中，不要提交源码或公开分发。更新宿主公钥不会改变已安装旧客户端信任的发布者。

### 安装和升级

在 RustCOM 的「插件」页点击「安装签名包」，选择 `.rcom-plugin` 后先预览名称、版本、发布者公钥指纹、权限和命令变更，确认后安装。新安装插件默认禁用，点击「信任并启用」后左侧出现其页签；禁用或移除会停止新调用并清理其界面。同 ID 升级保留启用状态，受管升级保留一个回滚点，可在插件卡片点击「回滚至 v…」。

插件源目录和安装包可以移走，宿主把受管插件解包到个人目录。卸载或替换前请自行检查插件产生的业务文件。内置公共示例：

| 插件 | 目录 | 特点 |
|---|---|---|
| CRC-16 | [`examples/crc16`](../examples/crc16/plugin.json) | 离线计算，Rust 直接使用 JSON Lines，API v1 |
| XMODEM | [`examples/xmodem/README.md`](../examples/xmodem/README.md) | Rust SDK，API v5 流式读取、进度面板和长事务 |
| Python | [`examples/python/README.md`](../examples/python/README.md) | Python 标准库客户端、pySerial 兼容适配与 PyInstaller |

## 9. 插件更新提示

插件清单可声明 `update_url`，例如 `"https://downloads.example.org/device/latest.json"`。宿主在启动检查或用户点击「检查更新」时请求该地址，按[更新](updates.md)中的签名清单格式比较版本，只提示有新版本，不自动下载或替换插件。用户取得新 `.rcom-plugin` 后通过「插件 → 安装签名包」确认权限变更再升级。

用 `plugin-pack feed` 为插件生成签名清单：

```powershell
& $tool feed plugin:com.example.hello 0.2.0 `
  https://downloads.example.org/hello/0.2.0/hello.rcom-plugin `
  D:\dist\hello.rcom-plugin D:\keys\plugins.pk8 D:\dist\latest.json
```

不要把插件清单签名与主程序更新混淆。主程序直接检查 GitHub 最新 Release 的单个 `rustcom.exe`，不需要插件清单。`plugin-pack feed` 只接受 `plugin:<id>` 目标。

## 10. 调试建议

- 调试时直接运行插件进程并手写 JSON Lines，或查看宿主界面显示的标准错误。标准输出只能发送协议行，普通日志必须写到标准错误。
- 先验证离线命令，再声明 `serial.observe`/`serial.exchange`；从 API v1 开始逐步增加能力，便于定位协议版本问题。
- 用模拟回环测试读写、进度面板、取消和退出；真实串口命令应处理 `bind.demo == true`、连接代次变化、超时和进程退出。
- 对文件写入先校验路径，拒绝路径穿越和符号链接；对破坏性操作添加 `confirm` 和合理 `timeout_secs`，失败时返回错误而不是伪造成功。
- 插件页的公开示例可以直接作为起点：先看 `examples/crc16/src/main.rs` 的最小协议，再看 `examples/xmodem/src/main.rs` 的 SDK、长事务和进度面板用法。
