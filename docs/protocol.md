# 插件协议参考

[文档目录](README.md) · [编写插件](plugin-guide.md) · [更新与分发](updates.md)

RustCOM 宿主与插件之间使用 UTF-8 JSON Lines：每条消息一行 JSON，以 `\n` 结束，写完立即刷新。标准输出只承载协议，标准错误用于诊断。本文描述 API v1–v7、串口事务、面板、声明式插件 UI 和 `serial_extensions` 的实际约定；类型定义可从 [`crates/plugin-api`](../crates/plugin-api/src/lib.rs) 获取。

## 基础约定

- 每行消息包含换行符最多 **65,536 字节**，超长、未换行、非法 JSON、未知字段或多余消息均拒绝。
- `invoke.input` 最大 **8,192 字节**。有 `fields` 的命令传 JSON 对象字符串；没有字段的离线命令使用插件页 HEX 输入；没有字段的串口命令传空字符串。
- 请求消息带 `id`（宿主分配的 `u64`），插件的回复必须使用同一 `id`。插件每次只处理一个活动调用。
- `hello/ready` 的 `api` 必须等于清单协商版本 `min(api_max, 7)`，`plugin` 必须等于清单 `id`。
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

协议版本的协商结果总是 `min(api_max, 7)`。新增字段只在该版本协商后出现，低版本插件不会收到高版本消息。`timeout_secs` 的范围是 `1–900` 秒，确认界面会显示命令期限。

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

## 串口扩展描述 v1/v2

`serial_extensions` 是清单可选对象，仅 API v4–v7 识别；v1 和 v2 不改变 JSON Lines 协议版本。描述版本 v1 只支持面板和工具栏；v2 增加可选的 `detection`、`floating`。未知版本或无效描述会被宿主跳过，插件自有页签和命令仍然可用；有效描述必须包含至少一个面板、工具栏动作、浮动动作或检测规则。RustCOM 只在串口页右侧「扩展」栏呈现这些内容，不在串口日志主体叠加徽标、快捷条或浮动窗口。

```json
{
  "serial_extensions": {
    "version": 2,
    "panels": [
      {
        "id": "device",
        "title": "设备信息",
        "view": "key_value",
        "fields": ["status"],
        "initial": [["status", "—"]],
        "actions": ["refresh"]
      }
    ],
    "actions": [
      { "id": "refresh", "command": "status", "effect": "query", "icon": "refresh" },
      { "id": "restart", "command": "restart", "effect": "control", "icon": "info" }
    ],
    "toolbar": ["restart"],
    "floating": ["restart"],
    "detection": {
      "title": "示例设备",
      "rx_patterns": ["^BOOT:ready$"],
      "rx_hex_patterns": ["FE A5"],
      "usb": [{ "vid": "1234", "pid": "5678" }, { "vid": "abcd" }]
    }
  }
}
```

| 字段 | 约束 |
|---|---|
| `version` | `1` 或 `2` |
| `panels` | 最多 8 个；`id` 唯一且符合标识规则，`title` 非空，`view` 必须为 `key_value`，`fields` 1–16 个唯一字段名，`initial` 的行键必须属于 `fields`，`actions` 只能引用 `effect: "query"` 的动作 |
| `actions` | 最多 16 个；`id` 和 `command` 合法且各自唯一；每个动作必须被面板、`toolbar` 或 `floating` 引用；可选 `icon` 使用小写 ASCII 内置图标名（字母、数字、`-`、`_`） |
| `toolbar` | 唯一动作 ID 列表，只能引用 `control` 动作；每个动作对应清单中同 ID 的功能；作为右侧「扩展」工具中的快捷操作显示 |
| `floating` | v2 可选，最多 16 个唯一动作 ID，只能引用 `control` 动作；兼容字段，与 `toolbar` 一样归并到右侧「扩展」工具的快捷操作区 |
| `detection` | v2 可选；`title` 非空且最多 64 字符；`rx_patterns` 0–8 条且每条 1–256 字节、不含控制字符、不重复、不区分大小写多行正则；`rx_hex_patterns` 0–8 条十六进制字节串（可含空格），每条 1–64 字节、不重复；`usb` 0–8 项，`vid`/可选 `pid` 为 4 位十六进制字符且去重；三类规则合计至少一条 |

扩展动作的 `command` 必须是插件清单中同 ID、没有输入字段的串口命令，并且插件声明 `serial.exchange` 与 `serial.control`。面板查询调用的 `Invoke.input` 固定为：

```json
{"serial_extensions":1}
```

成功的查询类命令应返回结构化 JSON 字符串作为 `result.output`：

```json
{"version":1,"fields":[["status","就绪"]]}
```

字段名必须属于该面板，最多 16 项，值不超过 256 字节且不含控制字符。控制动作输入为空，返回普通文本结果。用户在右侧「扩展」中点击操作后直接发起执行，不叠加额外确认弹窗；宿主仍检查插件状态、连接代次、端口匹配、动作白名单和忙碌状态，并走共享 FIFO 事务队列。断线、禁用、移除或描述变化会清除进行中的结果与授权。

`detection` 仅使用串口页当前连接已经收到的 RX 与端口枚举中的 USB VID/PID。RX 文本用 ANSI/UTF-8 增量解码并在 16 KiB 滚动尾窗中匹配正则，`rx_hex_patterns` 直接对原始 RX 字节的 4 KiB 滚动尾窗做字节串匹配，USB 条件直接匹配枚举结果。命中后当前串口页会自动激活对应扩展并展开右侧「扩展」工具。若没有识别到设备，用户也可以打开右侧「扩展」，从当前串口可用的插件列表中选择要激活的扩展后显示其操作与面板。识别和手动激活都不启动探测进程、不订阅新端口、不发送探测或复位命令。连接代次或端口变化、断开、插件禁用/移除/更新时清除识别状态。插件固定到其他端口时不显示在当前串口页的扩展列表中。串口页扩展区由 RustCOM 核心布局和渲染，插件只能提供受校验的面板与动作声明。

## 声明式插件 UI（API v7）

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
- 插件窗口的布局与内部控件完全由插件进程决定；宿主只限制整体显示区域（排除标题栏、左侧导航、状态栏、右栏与已打开侧面板）。

```jsonl
{"type":"hello","api":7,"plugin":"com.example.window"}
{"type":"ready","api":7,"plugin":"com.example.window"}
{"type":"ui_window_init","id":1,"session":1}
{"type":"ui_window","id":1,"handle":123456}
{"type":"result","id":1,"output":"ready"}
{"type":"ui_host_state","id":2,"state":{"theme":"dark","connection":{"connected":true,"status":"已连接","tone":"success","port":"COM3","label":"COM3","baud":115200,"data_bits":"eight","parity":"none","stop_bits":"one","flow_control":"none","follow":true,"leased":false,"demo":false,"generation":3,"observing":false,"can_observe":true,"running":false,"can_control":true,"options":[{"port":"COM3","label":"COM3","demo":false,"selected":false}]}}}
{"type":"ui_host_action","request":5,"action":{"type":"configure_port","port":"COM3","baud":9600,"data_bits":"eight","parity":"none","stop_bits":"one","flow_control":"none","open":true}}
{"type":"ui_command","request":1,"command":"query","input":"{}"}
{"type":"ui_panel","id":3,"panel":{"title":"状态","rows":[["版本","1.0"]],"logs":["TX 01"],"notes":[]}}
{"type":"ui_command_result","id":4,"request":1,"ok":true,"output":"完成"}
```

## 错误处理

`error` 消息的 `code` 和 `message` 都应非空；常见错误码可使用 `unknown_command`、`invalid_input`、`timeout`、`device_error` 等便于界面展示的短标识。业务错误以 `error` 结束进程；宿主通道失败（握手错误、消息非法、回复 ID 不匹配、超长行等）由 SDK 返回错误，插件应打印到标准错误并以非零状态退出。不要通过伪造 `result` 表示失败。
