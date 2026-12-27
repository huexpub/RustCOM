# 插件协议参考

[文档目录](README.md) · [编写插件](plugin-guide.md) · [更新与分发](updates.md)

RustCOM 宿主与插件之间使用 UTF-8 JSON Lines：每条消息一行 JSON，以 `\n` 结束，写完立即刷新。标准输出只承载协议，标准错误用于诊断。本文描述 API v1–v8、串口事务、面板、声明式插件 UI 和 `serial_extensions` 的实际约定；类型定义可从 [`crates/plugin-api`](../crates/plugin-api/src/lib.rs) 获取。

## 基础约定

- 每行消息包含换行符最多 **65,536 字节**，超长、未换行、非法 JSON、未知字段或多余消息均拒绝。
- `invoke.input` 最大 **8,192 字节**。普通命令有 `fields` 时传字段值组成的 JSON 对象字符串；没有字段的普通离线命令使用插件页共享 HEX 输入；没有字段的普通串口命令传空字符串。`serial_extensions` 命令由宿主按角色传参：`describe` 传空字符串，`preview`/`execute` 传 `SerialExtensionInput` JSON，`decode` 传 `SerialDecodeInput` JSON。
- 请求消息带 `id`（宿主分配的 `u64`），插件的回复必须使用同一 `id`。插件每次只处理一个活动调用。
- `hello/ready` 的 `api` 必须等于清单协商版本 `min(api_max, 8)`，`plugin` 必须等于清单 `id`。
- 插件进程以当前用户权限运行；宿主不把真实 COM 系统句柄传给插件，只通过绑定后的协议请求代理串口操作。
- 串口调用成功以 `result` 结束，业务失败以 `error` 结束，随后进程以状态 0 退出；协议或链路错误通常由 SDK 报错并让进程非零退出。

## API 版本与期限

| API | 新增内容 | 默认期限 |
|---|---|---|
| 1 | 离线命令：`hello`/`ready`、`invoke`、`result`/`error` | 离线 5 秒 |
| 2 | 串口绑定 `bind`、只读观察 `events`/`view`、`exchange`、观察与命令面板 | 串口 12 秒 |
| 3 | 事务内 `lines`/`line_state` 控制 DTR/RTS；`bind.usb_jtag` 元数据 | 串口 12 秒 |
| 4 | 命令分组与输入字段、`confirm`、`timeout_secs`、`serial.flash` | 串口 12 秒，可用 `timeout_secs` 覆盖为 1–900 秒 |
| 5 | 流式 `read(max_bytes, timeout_ms)` 与 `serial.stream` 能力 | 同上，流式操作每次调用最多 262,144 次；可选 `quiet_ms` 静默窗口 |
| 6 | 共享 FIFO 票据、`configure`/`configured`、`serial.configure` | 握手启动额度 30 秒，命令默认 45 秒；等待票据额度 `min(命令期限, 30 秒)`，取得事务后执行阶段再计命令期限 |
| 7 | 声明式插件 UI Schema、`contributes`、`ui`/`ui.runtime`、`ui_init`/`ui_event`/`ui_update`；插件自有窗口 `ui_presentation: "embedded_window"` 与 `ui.embedded`（`ui_window_init`/`ui_window`/`ui_command`/`ui_command_result`/`ui_host_state`/`ui_panel` 等） | 同上；运行时 UI 初始化 10 秒，单次事件响应 5 秒，每请求最多 8 个页面更新；嵌入式窗口初始化 15 秒 |
| 8 | 串口扩展描述 v4：动态页面 `describe`（离线）与帧预览 `preview`（离线）、执行 `execute`（默认串口事务；`observe:true` 时为离线配置）、串口日志按需解码 v2（`applicable`） | 同上；`describe`/`preview`/`decode` 与 observe 扩展的 `execute` 按离线命令期限，串口 `execute` 按串口命令期限 |

协议版本的协商结果总是 `min(api_max, 8)`。新增字段只在该版本协商后出现，低版本插件不会收到高版本消息。`timeout_secs` 的范围是 `1–900` 秒，确认界面会显示命令期限。

## 握手、绑定与调用

宿主发给插件的消息：

| `type` | 字段 | 说明 |
|---|---|---|
| `hello` | `api`, `plugin` | 进程启动后的第一行 |
| `bind` | `generation`, `demo`, `usb_jtag`（v3+，false 时省略） | 串口命令在 `invoke` 前发送；离线命令没有此消息 |
| `invoke` | `id`, `command`, `input` | 启动一次命令 |
| `events` | `id`, `skipped`, `events` | 只读观察批次，见后文 |
| `line_state` | `id`, `dtr`, `rts` | 对 `lines` 的确认 |
| `configured` | `id`, `waiting` | API v6 对 `configure` 的确认，`waiting` 为非负未读字节数 |
| `received` | `id`, `hex` | 对 `exchange`/`read`/只写的回复，HEX 可为空 |
| `ui_init` | `id`, `session` | API v7 初始化持久 UI 工作进程，需要 `ui.runtime` |
| `ui_event` | `id`, `component`, `event`, `value` | API v7 将组件事件送到持久 UI 工作进程 |
| `ui_window_init` | `id`, `session` | API v7 初始化插件自有窗口，需要 `ui.embedded` |
| `ui_rect` | `id`, `x`, `y`, `width`, `height` | API v7 嵌入式窗口：宿主为客户区预留的整数像素矩形 |
| `ui_visible` | `id`, `visible` | API v7 嵌入式窗口：当前 Tab 是否显示 |
| `ui_command_result` | `id`, `request`, `ok`, `output` | API v7 嵌入式窗口：宿主执行插件命令的结果 |
| `ui_host_state` | `id`, `state` | API v7 嵌入式窗口：宿主能力状态（主题、串口连接、端口选项、观察/运行状态） |
| `ui_host_result` | `id`, `request`, `ok`, `message` | API v7 嵌入式窗口：宿主能力动作的执行结果 |
| `ui_panel` | `id`, `panel` | API v7 嵌入式窗口：命令或观察进程返回的面板 |

插件发给宿主的消息：

| `type` | 字段 | 说明 |
|---|---|---|
| `ready` | `api`, `plugin` | 确认握手 |
| `view` | `id`, `panel` | 更新面板，每条命令最多 8 次 |
| `exchange` | `id`, `tx`, `until`, `timeout_ms` | 写入 HEX 数据并等待结束符，或只写/只读 |
| `read` | `id`, `max_bytes`, `timeout_ms`, `quiet_ms`（可选） | API v5+ 无结束符读取；指定 `quiet_ms` 时按字节间静默窗口聚合 |
| `configure` | `id`, `baud`（可选）, `purge`（默认 false） | API v6 事务参数操作 |
| `lines` | `id`, `dtr`（可选）, `rts`（可选） | 事务内控制线请求 |
| `result` | `id`, `output` | 成功的最终文本结果 |
| `error` | `id`, `code`, `message` | 失败的最终业务错误 |
| `ui_update` | `id`, `registration`, `schema` | API v7 注册或替换清单声明的 Tab/侧栏 Schema，每请求最多 8 次 |
| `ui_window` | `id`, `handle` | API v7 嵌入式窗口：登记插件自有窗口的 Win32 HWND |
| `ui_command` | `request`, `command`, `input` | API v7 嵌入式窗口：请求宿主执行一条已声明命令 |
| `ui_host_action` | `request`, `action` | API v7 嵌入式窗口：请求宿主执行串口选择/独立配置/打开/关闭/重连、只读观察或取消等能力动作 |

握手示例：

```jsonl
{"type":"hello","api":2,"plugin":"com.example.tool"}
{"type":"ready","api":2,"plugin":"com.example.tool"}
{"type":"bind","generation":4,"demo":false}
{"type":"invoke","id":7,"command":"query","input":""}
{"type":"result","id":7,"output":"OK"}
```

## 串口绑定与调用

### 绑定信息

- `generation`：当前连接代次。重连或重新打开端口会产生新代次，旧进程的请求不会作用于新连接。
- `demo`：`true` 表示模拟回环，只回传写入的字节，不模拟具体设备协议。声明 `demo_only` 的命令只在 `demo` 为真时允许执行。
- `usb_jtag`：API v3+ 在端点是由 USB-Serial/JTAG（USB PID `0x1001`）打开时为 `true`，仅用于插件选择复位时序等；false 时字段省略，SDK 按 `false` 处理。

### `exchange`、`write` 与 `read`

- `exchange.tx` 和 `exchange.until` 都是 JSON 十六进制字符串，分别最多 **4096 原始字节**（8192 个十六进制字符）。`timeout_ms` 范围 **1–240,000 ms**。
- `tx` 非空时先写入数据；`until` 非空时等待结束符（按字节序列匹配），返回截至结束符的数据并保留尾部；`tx` 为空时只读，`until` 为空时只写。只写必须收到空的 `received` 回复。
- `exchange` 超时会结束/失效当前事务；`read` 是 API v5+ 的流式读取，参数 `max_bytes` 范围 **1–4096**，`timeout_ms` 范围 1–240,000 ms。`read` 返回 1 到 `max_bytes` 字节；超时返回空 `hex`，**读取超时不释放事务租约**，插件可以继续读写或重试。需要清单协商 API v5+ 并声明 `serial.stream`。
- `quiet_ms` 可选，范围 **1–240,000 ms**。设置后，宿主先等待首个字节，再持续收集后续字节，直到连续 `quiet_ms` 内没有新字节，或达到 `timeout_ms` 总期限，或达到 `max_bytes`。该窗口只依据原始字节到达时间，不使用 `CR/LF`，适合 Modbus 等二进制协议。
- 断线、取消、RX 队列溢出、进程退出或调用超时会撤销租约并释放后续队列。普通 `exchange` 等待回复期间，终端人工发送会按 FIFO 排队。

### `configure`（API v6）

`configure` 需要清单协商 API v6 并同时声明 `serial.exchange`、`serial.stream`、`serial.control` 与 `serial.configure`。`baud` 若出现必须为正 u32；`purge` 默认 `false`。宿主在同一事务内先应用波特率，再按需清空驱动输入缓冲，最后返回 `configured.waiting`（当前事务未消费字节数）。两个字段都省略时只查询 `waiting`。

每次调用最多允许 **256 次实际变更**（指定 `baud` 或 `purge=true`），仅查询不计变更次数，但所有 `exchange`/`read`/`configure` 共用每次调用 **262,144 次**的流式操作预算。`purge` 清空驱动输入和当前事务未读数据，不删除终端已捕获的历史日志。事务结束时控制线、波特率由宿主恢复；恢复失败会阻止该连接后续写入。

### `lines` 控制线

`lines` 需要 API v3+ 与 `serial.control`，可只指定 `dtr` 或 `rts` 中的一个，或两个都指定；宿主回复 `line_state` 给出实际布尔状态。每条命令最多 32 次控制线变更。开启硬件 RTS/CTS 流控时 RTS 由驱动管理，相关请求可能被拒绝。插件不应假设 DTR/RTS 对应某个产品电路，某些自动下载电路需要按设备手册组合时序。

## 观察事件与面板

### 只读观察

声明 `serial.observe` 的插件可由用户在插件页开启观察。宿主接收进程后发送 `events` 批次，每批最多 64 个事件、原始字节总计最多 24 KiB；每个事件字段为：

```json
{"type":"events","id":11,"skipped":0,"events":[{"seq":42,"us":125000,"rx":true,"hex":"41542B0D0A"}]}
```

`seq` 是日志事件序号，`us` 是相对微秒，`rx=true` 表示接收，`rx=false` 表示发送，`hex` 为原始字节。`skipped` 表示观察者落后时跳过的空隙，插件应重置跨事件解析上下文。观察者用同一请求 `id` 的 `view` 回复一个面板，纯观察者不接收 `invoke`，不得发送 `exchange`、`read`、`configure` 或 `lines`；宿主会终止越权观察进程。观察进程最多同时 8 个；同一插件 ID 同时只允许一个观察进程或一条命令。

### 面板 `Panel`

```json
{
  "title": "设备状态",
  "rows": [["状态", "就绪"], ["版本", "1.2"]],
  "logs": ["已连接", "查询完成"],
  "notes": []
}
```

- 标题最多 256 字节；`rows` 最多 32 项（每项两个字符串），`logs` 最多 32 条，`notes` 最多 64 条；单个字符串最多 512 字节。
- `notes` 用于观察面板的行内标注，字段 `first`、`last`、`start`、`end`、`text`。事件序号范围是包含式，字节偏移是半开区间 `[start, end)`，只适用于方向相同的事件；`first <= last`，同事件时 `start < end`，偏移不超过 4096。
- 同一标题的进度面板会用最新 `rows` 替换行并追加 `logs`；命令面板的 `notes` 必须为空。每条命令最多 8 个 `view`。插件面板在界面中按标题合并，频率受宿主限制。

## 共享调度与配额

- **人工与插件队列**：每条连接人工待发队列最多 32 项，每项最多 4096 字节；API v6 插件票据最多 32 个。分配票据前已接受的人工发送保持在票据前，之后接受的人工发送不能越过队首票据。v6 调用在取得队首票据前不启动插件进程、不访问串口；取消会安全移除票据并唤醒后继。
- **并发与冲突**：每个插件 ID 同时只允许一条命令或一个观察进程；不同插件 ID 和不同端口可以并发。一个端口若已被终端或插件以另一组参数打开，参数不一致会被拒绝，不重复打开系统端口。
- **配额**：v4 及以下每条命令最多 16,384 次 `exchange`、8 个面板和 32 次控制线变更；v5+ 声明 `serial.stream` 后可进行最多 262,144 次 `exchange`/`read`（以及 v6 查询），v6 实际配置变更最多 256 次。命令执行超时、断线、取消、进程崩溃或 RX 溢出都会撤销租约。
- **失败恢复**：事务记录起始 DTR/RTS 与波特率，结束或失败时恢复；失败释放后隔离 200 ms 再调度后续工作。恢复失败会清空队列并拒绝后续写入，直到连接恢复可控。
- **只写语义**：`write` 成功表示宿主驱动接受写入，不代表设备已执行或收到应答；需要应答时使用匹配结束符的 `exchange` 或 `read`。非幂等写入不要在异常后自动重试。

## 串口扩展描述 v4

`serial_extensions` 是清单可选对象，仅 API v8 识别；扩展描述本身不改变 JSON Lines 协议版本。v4 不再接受 v1–v3 静态面板/工具栏/浮动描述：扩展区需要展示什么，完全由插件通过离线 `describe` 命令返回的 `SerialPage` 动态描述，宿主用原生 GPUI 统一渲染。清单顶层 `tab` 与 `serial_extensions` 组合定义三种形态：只声明有效 `serial_extensions` 而无 `tab` 是仅扩展页插件，不生成左侧页签和独立页，始终跟随串口页端口；两者同时声明为 Tab + 扩展页插件，可在自有页选择端口；只声明 `tab` 为仅 Tab 插件。API v7 的 `contributes.tabs` 只是自有 Tab 页内部页签。未知版本或无效描述会被宿主跳过，但不影响已声明的插件自有页签和命令；有效描述必须包含完整的页面能力（`describe` + `execute` 成对出现，可带 `preview`）、`detection` 或 `decode` 之一。扩展标签显示名优先使用 `tab`，其次清单 `short_name`，均未声明时在激活并加载 `describe` 后使用页面 `title`，加载前暂用插件 `name`；清单 `icon` 声明 SVG 图标名，用于左侧插件页签、扩展标签与预留的输入工具栏图标槽。清单可选 `description`（最多 256 字符、不含控制字符）声明扩展页头部功能简述：扩展面板固定顶部显示小字「`name` · v`version`」、较大字号简述和分割线，简述优先取清单 `description`，为空且页面已加载时回退 `SerialPage.description`；未激活时同样显示插件头，分割线下方才显示激活提示卡片或页面卡片。

```json
{
  "serial_extensions": {
    "version": 4,
    "describe": "extension_describe",
    "preview": "extension_preview",
    "execute": "extension_execute",
    "detection": {
      "title": "xMbus 设备",
      "rx_patterns": [],
      "rx_hex_patterns": ["FE A5"],
      "usb": [{ "vid": "1234", "pid": "5678" }]
    },
    "decode": { "command": "decode_frame" }
  }
}
```

| 字段 | 约束 |
|---|---|
| `version` | 固定为 `4` |
| `describe` | 可选；离线零字段命令（`serial: false`、无 `fields`、声明 `command`），返回 `SerialPage` JSON 字符串。声明页面时 `describe` 与 `execute` 必须同时存在 |
| `preview` | 可选；离线零字段命令，不与 `describe`/`execute` 同 ID，接收 `SerialExtensionInput` 并返回 `SerialPreviewResult` JSON 字符串；绝不访问串口。仅对声明 `preview: true` 且已激活的请求模板生效；快捷指令不调用预览 |
| `observe` | 可选，默认 `false`。设为 `true` 时必须提供页面并声明 `serial.observe`，激活后订阅当前串口的新事件，`execute` 使用零字段离线命令，无需串口写权限 |
| `execute` | 声明页面时必需；默认使用串口零字段命令（`serial: true`、无 `fields`，插件声明 `serial.exchange` 与 `serial.control`），接收相同的 `SerialExtensionInput`，通过共享 FIFO 事务执行并返回 `SerialExecuteResult` JSON 字符串 |
| `detection` | 可选；`title` 非空且最多 64 字符；`rx_patterns` 0–8 条且每条 1–256 字节、不含控制字符、不重复、不区分大小写多行正则；`rx_hex_patterns` 0–8 条十六进制字节串（可含空格），每条 1–64 字节、不重复；`usb` 0–8 项，`vid`/可选 `pid` 为 4 位十六进制字符且去重；三类规则合计至少一条 |
| `decode` | 可选；`command` 必须是本插件清单中同 ID、零字段、`serial: false` 的离线命令，并且插件声明 `command` 能力；与 describe/preview/execute 命令 ID 互不重复 |

### 页面描述（`SerialPage`）

`describe` 的 `result.output` 是结构化 JSON 字符串：

```json
{
  "version": 1,
  "title": "xMbus",
  "description": "xMbus / 标准 Modbus 调试扩展",
  "quick_actions": [
    { "id": "device_info", "label": "读取设备信息", "icon": "info", "description": "广播读取 F0 设备信息" }
  ],
  "requests": [
    {
      "id": "modbus",
      "label": "Modbus 请求",
      "description": "选择帧模式与功能码，实时生成完整线路帧",
      "submit_label": "发送请求",
      "preview": true,
      "fields": [
        { "id": "mode", "label": "帧模式", "kind": "select", "default": "xmbus", "options": [
          { "value": "xmbus", "label": "xMbus 扩展帧 (FE A5)" },
          { "value": "std", "label": "标准 Modbus RTU" }
        ] },
        { "id": "function", "label": "Function code", "kind": "select", "default": "03", "options": [
          { "value": "03", "label": "Read Holding Registers (0x03)" },
          { "value": "06", "label": "Write Single Register (0x06)" }
        ] },
        { "id": "start", "label": "起始地址", "kind": "hex", "default": "0000" },
        { "id": "reg_read_count", "label": "寄存器数量", "kind": "number", "default": "1", "min": 1, "max": 125, "visible_when": [{ "field": "function", "equals": "03" }] },
        { "id": "reg_value", "label": "写入值", "kind": "hex", "default": "0000", "visible_when": [{ "field": "function", "equals": "06" }] }
      ]
    }
  ]
}
```

| 字段 | 约束 |
|---|---|
| `version` | 固定为 `1` |
| `title` | 可选，最多 64 字符，不含控制字符 |
| `description` | 可选，最多 512 字符 |
| `quick_actions` | 最多 16 项；`id` 唯一且符合标识规则；`label` 非空且最多 64 字符；可选 `icon` 使用小写 ASCII 内置图标名；`description` 最多 256 字符（描述元数据，当前快捷按钮渲染图标与 `label`）；可选静态 `confirm`（非空且最多 256 字符）；快捷指令无输入字段，不调用 `preview` |
| `requests` | 最多 20 项；`id` 唯一；可选 `card`（非空且最多 32 字符的卡片分组标题）；`label` 非空且最多 64 字符；`description` 最多 512 字符；`submit_label` 最多 64 字符；可选 `confirm`；`preview`（默认 `false`）表示是否实时请求帧预览，仅当扩展声明 `preview` 命令且扩展已激活时生效；`fields` 最多 16 项；`actions` 与表格/行动作合计最多 64 项（ID 在整个请求内唯一，见下）；可选 `table` 嵌套列表卡片 |
| `requests[].actions[]` | 整个请求（含 `table.actions` 与所有行 `actions`）合计最多 64 项且 `id` 唯一；`label` 非空且最多 64 字符；可选 `icon`（小写 ASCII 内置图标名）；`icon_only`（默认 `false`，需要同时声明 `icon`）仅渲染方形图标按钮，文字 `label` 作为悬停提示；`selected`（默认 `false`）高亮当前项；`primary`（默认 `false`）在底部动作区使用与主提交按钮一致的主按钮样式（绿色高亮、30 逻辑像素高度，`icon_only` 时忽略）；`header: true`（默认 `false`）把动作放在主卡片标题行右侧（不能同时设置 `row`）；可选 `row`（非空且最多 32 字符）把动作归入字段上方的行分组，`trailing: true`（默认 `false`）固定在该行最右侧；可选 `dialog` 引用 `dialogs` 中声明的对话框 ID；`reload`（默认 `true`）控制观察型扩展成功后是否静默原地刷新页面数据（原地替换页面描述，不显示整页加载态，保留输入草稿与最近回执，并通过按插件保存的 GPUI `ScrollHandle` 保持滚动偏移不跳回顶部）；表格行级动作可在结果中返回 `table_updates`（行置灰/单元格/行动作 `selected`），配合 `reload: false` 可省略整页 `describe` 只更新图标与行状态；可选静态 `confirm`（非空且最多 256 字符） |
| `requests[].table` | 可选嵌套列表卡片：`title`/`empty` 最多 64/256 字符；`columns` 1–6 项，每项 `id` 唯一、`label` 非空且最多 32 字符、可选 `width`（24–512 逻辑像素，缺省弹性）、`mono`；`rows` 最多 64 项，`id` 唯一、`cells` 数量必须等于列数且每格最多 512 字符、`disabled` 置灰该行、`actions` 为该行操作；`table.actions` 为嵌套卡片标题行右侧动作（如新增）。表格动作与行动作禁止 `row`/`trailing`/`header`，其余字段与请求动作相同 |
| `dialogs` | 最多 16 项，与 `requests` 共用 ID 唯一空间；模态对话框模板，字段同请求模板（`id`/`label`/`description`/`submit_label`/`fields`），但不得声明 `card`、`preview: true`、`confirm`、`actions` 或 `table` |
| `requests[].fields[].kind` | `text`、`number`、`hex`、`bytes`、`select`、`checkbox`、`switch`、`file`、`folder` |
| 字段约束 | `id` 在同一请求（或对话框）内唯一且符合标识规则；`label` 非空且最多 64 字符；`default`/`placeholder` 分别最多 512/256 字符；`select` 需 1–32 个唯一值选项；`number` 可选 `min`/`max`（`min <= max`）与 `step`（`>= 1`）；`checkbox`/`switch` 默认值只能是 `true`/`false`；`text`/`hex`/`bytes`/`file`/`folder` 不得声明 `options`、`min`、`max`、`step`；`visible_when` 最多 4 条 `{ "field": "...", "equals": "..." }` 条件，引用同一请求中排在更早位置的字段（`equals` 最多 256 字符），只有全部条件相等时该字段才可见并被宿主提交 |

页面允许 `quick_actions` 与 `requests` 同时为空，但此时 `description` 不能为空。

请求模板可声明 `card` 作为卡片分组标题：具有相同 `card` 的请求模板被归入同一张卡片，在卡片内部以标签页切换当前模板；不同 `card` 按首次声明顺序渲染为多张并列卡片。未声明 `card` 的请求保持原有单卡片标签页布局，因此旧插件无需修改。页面 `description` 不再在卡片列表顶部重复渲染，而在清单未提供 `description` 且页面已加载时作为扩展面板插件头简述的回退来源；观察型扩展的观察面板（最后一张信息卡）渲染在页面表单卡片之后。

- **请求动作（`requests[].actions`）**：平铺按钮形式的轻量管理/选择操作。`header: true` 的动作显示在卡片第一行右侧（与卡片标题同一行，例如导入/导出/新建），必须带图标与文字；声明 `row` 的动作按 `row` 值分组，每组渲染为一行并位于字段上方：行内非 `trailing` 动作从左排列并自动换行，`trailing: true` 的动作固定在行最右侧（该行只有右侧动作时整体靠右）。未声明 `row` 的动作渲染在表单底部、主提交按钮之前。`selected` 用于高亮当前方案/规则等当前项，`icon` 使用内置 SVG 图标名；点击动作不等待预览，带 `dialog` 时打开模态对话框，否则按静态 `confirm` 确认后直接执行，执行输入带 `action` 字段。`fields` 为空且 `submit_label` 为空时宿主不渲染主提交按钮（适合只包含行内动作的管理卡片），存在动作时也不再显示“该请求没有输入参数”提示。
- **嵌套列表（`requests[].table`）**：请求卡片内部使用另一张带背景色的嵌套卡片统一展示列表内容。嵌套卡片标题行左侧为 `title`、右侧为 `table.actions`（如新增）；下方为列头与单行数据行：固定宽度列（`width`）与弹性列（缺省宽度）按行排列，每行右侧预留该行 `actions` 的固定图标位。所有列单元格单行显示，空间不足时自动截断并显示省略号（`…`）；面板拉宽后可显示更多内容，空间足够时显示完整文字。`disabled: true` 的行文字置灰；`icon_only: true` 的动作用于紧凑图标按钮（配合悬停提示），例如行尾的启用/编辑/删除。点击标题行动作或行动作发送与请求动作相同的 `SerialExtensionInput`（`id` = 请求模板 ID，`action` = 动作 ID）；`dialog` 动作打开模态对话框，编辑等临时输入应通过弹窗完成而不是内嵌表单。
- **模态对话框（`dialogs`）**：用于新建方案、导入文件、新增规则等需要临时输入的场景。宿主在当前扩展面板内以遮罩居中的模态卡片显示字段、执行状态与错误；字段支持与请求模板相同的控件及条件显示。点击引用该对话框的动作时打开；对话框提交时宿主发送 `SerialExtensionInput`（`id` 为对话框 ID、省略 `action`）。成功后关闭对话框并刷新观察型扩展页面；失败时保留对话框、输入与错误提示供修正重试；执行中可取消运行，空闲时可取消关闭对话框。
- **文件与文件夹字段**：`kind` 为 `file` / `folder` 时，宿主显示当前路径与系统原生选择器按钮（「选择文件」/「选择文件夹」），选择结果写入字段值，供导入方案等操作使用。

### 参数校验与帧预览（`preview`，离线）

宿主仅在扩展已声明 `preview`、当前请求模板 `preview: true` 且扩展已激活时，在用户修改请求表单、激活扩展或切换模板后以约 180 ms 防抖调用 `preview`；该命令永不访问串口、不占用共享事务队列。快捷指令没有输入字段，不调用预览。`Invoke.input` 为 `SerialExtensionInput` 的紧凑 JSON：

```json
{"version":1,"kind":"request","id":"modbus","values":{"mode":"xmbus","address":"00000001","function":"03","start":"0000","reg_read_count":"1"}}
```

点击请求动作时，输入携带 `action`（动作 ID）；对话框提交时 `id` 为对话框 ID 且省略 `action`：

```json
{"version":1,"kind":"request","id":"scheme_panel","action":"export_scheme","values":{"pattern":"...","speech":"..."}}
```

- `kind` 为 `quick`（快捷动作）或 `request`（请求模板）；`id` 为快捷动作 ID、请求模板 ID 或模态对话框 ID；`action` 仅在点击请求动作时出现（普通模板提交与对话框提交省略）；`values` 是字段 ID 到字符串值的映射（最多 16 项、值最多 512 字符）。宿主只提交当前可见字段的当前值，布尔字段以 `"true"`/`"false"` 字符串表示。当前宿主界面只为请求模板调用 `preview`（不带 `action`，也不为对话框调用）；`kind: "quick"` 保留在输入与执行契约中，供协议测试或自定义客户端使用。
- 成功结果 `result.output` 为 `SerialPreviewResult` JSON 字符串：

```json
{
  "version": 1,
  "valid": true,
  "title": "Modbus Read Holding Registers",
  "summary": "标准 Modbus · 从站 0x01 · 起始 0x0000 · 1 个寄存器",
  "hex": "01 03 00 00 00 01 84 0A",
  "confirm": "将写入单个保持寄存器。确认目标地址、寄存器地址与写入值无误？"
}
```

| 字段 | 约束 |
|---|---|
| `version` | 固定为 `1` |
| `valid` | `false` 时必须在 `error` 给出原因（最多 512 字符），且 `title`/`summary`/`hex` 为空、无 `confirm`，用于表示参数校验失败（不是调用失败） |
| `valid: true` 时 | `error` 为空；`title` 可选且最多 128 字符；`summary` 最多 512 字符；`hex` 为 1–2048 字节完整线路帧的十六进制（可含空格，插件应包含 CRC/校验）；可选 `confirm` 为按当前参数计算的动态确认文案（最多 256 字符） |

### 执行（`execute`，共享串口事务）

`observe: true` 时，配置操作可在激活后离线执行；普通表单提交、模态对话框提交以及 `reload` 为 `true` 的动作成功后重新调用 `describe` 并在后台静默原地刷新页面数据（原地替换页面描述，不切换到整页加载卡片，保留输入草稿、最近回执与滚动位置；每个扩展的滚动容器通过按插件保存的 GPUI `ScrollHandle` 保持偏移不跳回顶部），`reload: false` 的动作保留当前页面并展示结果。返回的 `table_updates` 会在本次结果展示前先应用到缓存页面，使启用/禁用等行级动作只更新对应行的单元格、置灰和图标选中态，无需重新调用 `describe`。执行期间宿主保留上一结果卡并在卡片标题行内显示执行/取消状态，避免额外卡片造成内容高度瞬时收缩而夹紧滚动偏移。其余扩展的 `execute` 复用共享 FIFO 串口事务队列，输入与 `preview` 相同。

```json
{
  "version": 1,
  "title": "读取保持寄存器",
  "summary": "从站 0x01 · 2 个寄存器",
  "fields": [{ "name": "寄存器 0x0000", "value": "0x1234" }],
  "logs": ["TX 01 03 00 00 00 02 C4 0B", "RX 01 03 04 12 34 56 78 ..."]
}
```

| 字段 | 约束 |
|---|---|
| `version` | 固定为 `1` |
| `title` / `summary` | 可选，分别最多 128 / 512 字符，不含控制字符 |
| `fields` | 最多 32 项，`name` 非空且最多 64 字符，`value` 最多 512 字符 |
| `logs` | 最多 32 行，每行最多 512 字符 |
| `table_updates` | 可选，最多 64 项；每项 `request`/`row` 为合法标识且匹配已渲染的请求模板与表格行，可选 `disabled`、`cells`（最多 6 项、每项最多 512 字符）与 `actions`（最多 64 项 `{ id, selected }`） |

可选 `table_updates` 示例：`{"request":"scheme_panel","row":"rule_0","disabled":false,"cells":["1","网络正常"],"actions":[{"id":"toggle_0","selected":true}]}`。`cells` 省略表示不改单元格，非空时长度必须等于目标行当前列数；`disabled` 省略表示不改行置灰；`actions` 更新对应行操作按钮的 `selected` 高亮。

上述字段可全为空。执行期间宿主占用共享串口事务队列；断线、取消、取消激活或插件退出都会终止并释放队列。结果解析或校验失败作为扩展执行错误显示。

### 扩展栏交互与授权

- 串口页右侧「扩展」栏以浏览器式横向标签页列出当前端口可见的已启用插件扩展，标签顶部为直角，底部分割线绘制在标签后方，当前标签覆盖分割线并与下方内容区连为一体；可同时存在多个插件；每个标签较高以容纳更大的扩展图标，图标本身即激活开关（灰为未激活、绿为已激活），激活后整个标签切换为绿色背景；点击名称切换当前查看的页面——激活与取消激活都只通过点击扩展图标切换，标签不再显示单独的 `×` 关闭按钮。收起/展开整个扩展栏直接点击右侧「扩展」图标，不再显示顶部「扩展 / 收起」标题行。扩展面板顶部固定显示插件头：11px 小字「`name` · v`version`」、12px 常规字重功能简述与 1px 分割线；简述优先取清单 `description`，为空且页面已加载时回退 `SerialPage.description`。插件未激活时同样显示插件头，分割线下方只显示一张统一卡片（标题「插件未激活」，提示「点击图标激活」），不调用 `describe`、不启动插件进程；用户点击标签图标激活后才调用离线 `describe`，加载时在分割线下方显示「正在加载扩展页面…」卡片，返回后正常渲染页面。激活状态下切换标签或收起扩展栏会保留各标签的输入草稿、预览与结果；取消激活会立即撤销授权、取消进行中的任务，并清除该插件的交互状态（随后回到统一的激活提示卡片）与解码结果。识别（`detection`）只会展开扩展栏并提示命中的标签，不会自动激活。
- 快捷动作：无输入字段，不调用 `preview`。页面声明静态 `confirm` 时点击先弹出模态确认弹窗，否则直接执行。请求模板：当扩展声明 `preview` 且模板 `preview: true` 时，字段变化触发防抖预览；仅当扩展已激活、预览 `valid: true` 且没有进行中预览/待处理修改时才能提交；动态 `preview.confirm` 优先于模板静态 `confirm`。未启用预览的模板使用静态模态确认弹窗或直接执行。等待执行时可取消；失败或超时显示错误并保留草稿与已有预览供重试；修改参数会清除旧预览并重新生成。
- 请求动作、嵌套列表与模态对话框：`header` 动作显示在卡片标题行右侧；带 `row` 的动作按行分组渲染在字段上方（非 `trailing` 靠左并换行，`trailing` 固定在右侧），无 `row` 的动作渲染在底部主提交按钮前，其中 `primary: true` 的动作与主提交按钮采用相同的绿色主按钮样式和 30 逻辑像素高度；`table` 在卡片内部渲染带背景色的嵌套列表卡片（列头、行单元格与行尾动作按钮，行动作支持启用高亮 `selected`、`confirm` 与 `dialog`；行动作可返回 `table_updates` 并设 `reload: false` 只更新本行状态）。点击任一动作发送带 `action` 的 `SerialExtensionInput`。动作带 `dialog` 时改为打开页面声明的模态对话框且不立即执行；带静态 `confirm` 时先弹出模态确认弹窗（遮罩居中卡片），不在滚动内容底部插入确认卡。对话框提交发送 `id = 对话框 ID` 且无 `action` 的输入，成功后关闭对话框并按需静默原地刷新页面数据（保留各扩展滚动偏移），失败保留输入与错误；字段 `file` / `folder` 使用系统路径选择器。
- 扩展区由 RustCOM 核心布局和渲染，插件不注入任意 GPUI 控件或窗口，也不改动串口日志主体；模态对话框由宿主在扩展面板内绘制遮罩与卡片，不存在插件自定义浮层。
- `detection` 仅使用串口页当前连接已经收到的 RX 与端口枚举中的 USB VID/PID。RX 文本用 ANSI/UTF-8 增量解码并在 16 KiB 滚动尾窗中匹配正则，`rx_hex_patterns` 直接对原始 RX 字节的 4 KiB 滚动尾窗做字节串匹配，USB 条件直接匹配枚举结果。连接代次或端口变化、断开、插件禁用/移除/更新时清除识别状态。插件固定到其他端口时不显示在当前串口页的扩展列表中。

### 串口日志按需解析（`decode` v2）

`decode` 声明使插件可以解析用户在串口日志中点击展开的单条记录：

- 宿主仅对**当前串口可见、已启用且已被用户激活**并声明了 `decode` 的扩展插件发起异步调用；未激活的插件不参与解析。多个已激活且声明解码的插件会各自得到一份输入并分别显示结果，互不覆盖；插件对不属于自己的记录返回 `applicable: false`，宿主隐藏该结果。
- 用户展开一条日志记录的详情区（已有 HEX、加书签、复制 HEX、收起、来源）时，宿主按该行在显示块中的原始字节范围构造 `Invoke.input`，通过离线命令（无 `Bind`、不占用、不清空也不改变串口事务）发给 `decode.command`。文本模式下字节范围为该显示行的原始切片；HEX 模式下为整块字节。
- `Invoke.input` 为紧凑 JSON：

```json
{"version":2,"seq":123,"rx":true,"offset":0,"line":0,"hex":"FEA5F65A"}
```

| 字段 | 含义 |
|---|---|
| `version` | 固定为 `2` |
| `seq` | 日志显示块起始事件序号 |
| `rx` | `true` 为 RX，`false` 为 TX |
| `offset` | 该行在原始块字节中的起始偏移（0–4096） |
| `line` | 文本模式下的显示行号；HEX 模式固定为 `0`（0–4096） |
| `hex` | 原始字节的十六进制字符串（无空格或允许空白，最多 2048 字节） |

- 命令成功时 `result.output` 必须是如下结构的 JSON 字符串：

```json
{
  "version": 2,
  "applicable": true,
  "title": "xMbus · F6 广播发现查询",
  "summary": "TX · 18 B · 地址 0xFFFFFFFF · 功能码 0xF6",
  "fields": [
    { "name": "发现命令", "value": "0x00 查询区间（广播发现）", "raw": "00", "offset": 7, "length": 1 }
  ]
}
```

| 字段 | 约束 |
|---|---|
| `version` | 固定为 `2` |
| `applicable` | 可选，默认 `true`；为 `false` 时 `title`、`summary` 必须为空且 `fields` 必须为空，宿主隐藏该插件结果 |
| `title` | 可选，最多 128 字符，不含控制字符 |
| `summary` | 可选，最多 512 字符，不含控制字符 |
| `fields` | 最多 64 项；`applicable: true` 时 `title`、`summary` 与 `fields` 不能同时为空 |
| `fields[].name` / `value` | `name` 非空且最多 64 字符；`value` 最多 512 字符；均不含控制字符 |
| `fields[].raw` | 可选，十六进制字节串（可含空白），最多 2048 字节 |
| `fields[].offset` / `length` | 可选，均 0–4096，且 `offset + length <= 4096` |

- 展开记录详情后显示「解析」区，每个有结果且 `applicable` 的解码插件占一个独立分段：等待时为「解析中…」，失败显示错误，成功显示插件名、`title`、`summary` 和字段表（名称、原始字节/偏移、值）。悬停带 `offset` 与 `length` 的字段时，在详情区原始 HEX 中高亮对应字节范围。「重新解析」按钮可强制重新请求。结果按插件 ID、日志块序号、行号与字节内容校验；取消激活、插件禁用/移除、断线、清屏或重建显示块时清除，过期或未知请求的结果被忽略。超出 2048 字节的记录在本地直接标记失败，不发送给插件。
- 激活解码插件时，当前已展开的日志行会补发解析请求；点击新行展开时才触发解析，不会随串口持续收发自动解析全部日志。

## 声明式插件 UI 与 API v7

API v7 允许插件通过 `ui`（单页）或 `contributes`（多页贡献点）声明自有页面的 UI Schema。Schema 由宿主校验并渲染，`contributes.tabs`、`sidebar_panels`、`toolbar`、`floating_actions` 取代按插件 ID 的宿主硬编码。

- `ui` / `contributes` 需要清单声明 `ui` 能力，且协商版本必须为 v7。
- `button` 的 `command` 动作只能引用无输入字段命令；`form` 渲染命令声明的全部字段并复用宿主命令管线与二次确认。
- `host_slot` 提供宿主受控能力块：`connection`、`panels`、`result`。
- `contributes` 的 Tab/侧栏 ID 可在运行时通过 `ui_update` 替换内容；需要清单声明 `ui.runtime`，并由宿主启动持久 UI 工作进程。

运行时 UI 消息：

```jsonl
{"type":"hello","api":7,"plugin":"com.example.ui"}
{"type":"ready","api":7,"plugin":"com.example.ui"}
{"type":"ui_init","id":1,"session":1}
{"type":"ui_update","id":1,"registration":"main","schema":{"version":1,"root":{"type":"stack","children":[]}}}
{"type":"result","id":1,"output":"ready"}
{"type":"ui_event","id":2,"component":"refresh","event":"refresh","value":""}
{"type":"ui_update","id":2,"registration":"main","schema":{"version":1,"root":{"type":"stack","children":[]}}}
{"type":"result","id":2,"output":"ok"}
```

Schema v1 嵌套最多 8 层、节点最多 256 个、容器子项最多 64 个；未知类型、未知字段、重复 ID 或超过上限的文档会被拒绝。单个 `ui_update` 响应行还受 65,536 字节行上限约束。

### 插件自有窗口（`embedded_window`）

`plugin.json` 设置 `"ui_presentation": "embedded_window"` 且声明 `ui` 与 `ui.embedded`（API v7）时，RustCOM 不在宿主进程内绘制插件页面，而是在插件自己的可执行进程中创建原生窗口并由插件自行渲染；宿主只负责登记 Tab、把 HWND 挂为子窗口、同步客户区矩形与显隐，并通过 JSON Lines 转发串口能力状态与命令/面板/动作请求。

- 嵌入模式不能再声明 `ui` 或 `contributes` 文档；`ui.embedded` 需要先声明 `ui`。
- 握手后宿主发送 `ui_window_init`；插件返回 `ui_window` 登记 HWND，并以 `result` 结束初始化（最长 15 秒）。宿主父窗口生命周期内不销毁插件进程，切到其他 Tab 时仅隐藏子窗口。
- 插件用 `ui_command` 请求宿主执行清单中的已声明命令；宿主完成命令后回发 `ui_command_result`，并通过 `ui_panel` 推送该命令或只读观察进程产生的面板。
- 宿主用 `ui_host_state` 推送当前主题与串口连接、端口选项。顶层 `theme` 为 `dark` 或 `light`，缺省时按 `dark` 处理。核心在插件初始化后及主题变化时推送当前模式。此字段仅提供模式，插件独立定义其亮色、暗色主题及各组件的具体颜色。`connection` 中包含当前生效的 `baud`、`data_bits`、`parity`、`stop_bits`、`flow_control`（默认分别为 `eight`、`none`、`one`、`none`，省略时按默认值处理）；插件用 `ui_host_action` 请求宿主能力动作，宿主以 `ui_host_result` 回复结果。可用动作包括：
  - `select_port { port? }`：省略 `port` 时跟随串口页，指定 `port` 时固定一个端口。
  - `configure_port { port, baud, data_bits?, parity?, stop_bits?, flow_control?, open? }`：为插件保存独立串口参数（默认 `eight`/`none`/`one`/`none`，`open` 默认 `false`）；`open:true` 时保存后立即打开所选端口。插件独立配置与 RustCOM 串口页可以不同；端口已由其他会话以相同参数打开时可共享，参数冲突会拒绝，已打开的同一端口需先关闭再改参数。
  - `open_port`：打开插件已固定但尚未打开的端口。
  - `close_port`：关闭或释放插件自己的固定端口租约；若端口同时被串口页或其他插件共享，只移除当前插件的租约。
  - `reconnect_port`：重新连接插件已租用的固定端口。
  - `toggle_observer`、`cancel_command`：切换只读观察或取消当前命令。
  - `notify { message, tone?, speak? }`：向 RustCOM 右侧统一通知中心推送消息（最多 240 字符，`tone` 可选 `neutral` / `muted` / `info` / `success` / `warning` / `danger`），宿主自动带上插件名并弹出右上角轻量气泡与未读角标；携带非空 `speak` 时，宿主自动路由到已启用的 `tts.speak` 内生服务插件播报（未安装/未启用时静默回退 Windows 系统提示音）。
  - `bookmark { target, title, preview?, meta? }`：向 RustCOM 右侧全局「书签」面板添加书签条目（`target` 与 `title` 非空且不超过 256 字符）；用户点击书签「定位」时宿主自动切回对应 Tab 并下发 `ui_navigate`。
  - `focus`：通知宿主单焦点仲裁器“用户刚刚点击了该插件窗口”，宿主立即对其自身输入框执行延迟失焦（受 120ms 点击时间戳保护）。
  - `log_start { session, ext? }` / `log_write { session, content }` / `log_stop { session }`（需在 `capabilities` 中声明 `"logfs"`）：向宿主统一日志服务（`logfs`）开启、追加写入（单次最多 32 KiB）与关闭日志文件，宿主托管保存至 `history/plugins/<plugin_id>/` 并自动在左侧「历史」页对应 Tab 中列出管理；`ext` 仅允许 `log`、`jsonl`、`txt`、`csv`。
- 清单支持通过 `"inspector": ["notice", "search", "bookmark", "highlight"]`（仅限声明了 `tab` 的插件）接入宿主右侧统一工具栏，对应新增消息：
  - `ui_host_state.state.highlights`（`UiHighlightRule[]`）：当插件声明 `"highlight"` 时，宿主在启动及每次修改全局高亮规则时自动同步已启用规则（`name`、`pattern`、`regex`、`case_sensitive`、`fg`、`bg`、`bold`、`direction`）。
  - `ui_host_state.state.settings`（`Record<string, string>`）：当插件在 `manifest.settings` 中声明了全局设置项时，宿主自动同步合并默认值与用户修改后的配置；同时所有插件子进程启动时都会通过环境变量 `RUSTCOM_PLUGIN_SETTINGS` 收到同一份 JSON 配置。
  - `ui_host_state.state.connection.custom_bauds`（`u32[]`）：用户在「全局设置 → 串口设置 → 波特率」中添加的自定义波特率列表。
  - `ui_search { id, request, query, regex?, case_sensitive?, direction? }`（宿主 → 插件）：右侧「搜索」面板提交检索；插件回复 `ui_search_result { request, total, hits, error? }`（`hits` 最多 100 条，每条含 `target`、`title`、`snippet`、`meta`）。
  - `ui_navigate { id, target }`（宿主 → 插件）：用户点击右栏搜索命中项或全局书签「定位」时下发，由插件自行展开节点并高亮目标记录。
  - `ui_focus { id, focused }`（宿主 → 插件）：宿主单焦点仲裁通知；`focused: false` 时插件在确认本地无更新点击后，交还 Win32 焦点并延迟调用 `window.blur(cx)`。
- 插件窗口的布局与内部控件完全由插件进程决定；宿主只限制整体显示区域（排除标题栏、左侧导航、状态栏、右栏与已打开侧面板）。

```jsonl
{"type":"hello","api":8,"plugin":"com.example.window"}
{"type":"ready","api":8,"plugin":"com.example.window"}
{"type":"ui_window_init","id":1,"session":1}
{"type":"ui_window","id":1,"handle":123456}
{"type":"result","id":1,"output":"ready"}
{"type":"ui_host_state","id":2,"state":{"theme":"dark","highlights":[{"name":"错误","pattern":"ERR","fg":16746889,"bold":true}]}}
{"type":"ui_host_action","request":5,"action":{"type":"notify","message":"烧录完成","tone":"success","speak":"烧录完成"}}
{"type":"ui_host_action","request":6,"action":{"type":"bookmark","target":"msg:42:device/status","title":"device/status","preview":"{\"ok\":true}","meta":"RX · 12:00:01 · Q0 · 11 B"}}
{"type":"ui_host_action","request":7,"action":{"type":"focus"}}
{"type":"ui_search","id":3,"request":1,"query":"status","regex":false,"case_sensitive":false}
{"type":"ui_search_result","request":1,"total":1,"hits":[{"target":"msg:42:device/status","title":"device/status","snippet":"{\"ok\":true}","meta":"RX · 12:00:01 · Q0 · 11 B"}]}
{"type":"ui_navigate","id":4,"target":"msg:42:device/status"}
{"type":"ui_focus","id":5,"focused":false}
```

## 错误处理

`error` 消息的 `code` 和 `message` 都应非空；常见错误码可使用 `unknown_command`、`invalid_input`、`timeout`、`device_error` 等便于界面展示的短标识。业务错误以 `error` 结束进程；宿主通道失败（握手错误、消息非法、回复 ID 不匹配、超长行等）由 SDK 返回错误，插件应打印到标准错误并以非零状态退出。不要通过伪造 `result` 表示失败。
