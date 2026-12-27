# 编写 RustCOM 插件

[文档目录](README.md) · [插件与扩展契约速查](plugin-extension-contract.md) · [协议参考](protocol.md) · [更新与分发](updates.md)

RustCOM 插件是一个独立可执行文件加上一份 `plugin.json` 清单。宿主按需启动插件进程，通过标准输入输出交换 JSON Lines 消息，负责权限、串口事务、界面和离线签名包。插件进程拥有当前用户的系统权限，宿主不提供沙箱，只安装你信任的插件。

插件不链接宿主或界面代码。**自有 Tab 页**和**串口页右侧扩展页**是两套独立入口，可以单独提供，也可以同时提供；两者共用同一套进程协议、串口共享会话与签名打包流程，不需要重新编译主程序。

## 1. 插件形态与清单

### 1.1 三种插件形态

插件形态由清单顶层的 `tab` 与 `serial_extensions` 共同决定：

| 形态 | 清单组合 | 左侧导航独立页 | 串口页右侧「扩展」 | 典型用途 |
|---|---|---|---|---|
| 仅 Tab 插件 | 只声明 `tab` | 有 | 无 | 离线工具、设备专用面板、声明式 UI 或自有窗口工作台 |
| Tab + 扩展页插件 | 同时声明 `tab` 与有效 `serial_extensions` | 有 | 有 | 既有完整独立工作台，又在串口页提供快捷指令/请求帧生成 |
| 仅扩展页插件 | 只声明有效 `serial_extensions`，省略 `tab` | 无 | 有 | 内容监测播报、被动日志解码、轻量配置型扩展 |

关键边界：

- 顶层 `tab` 决定是否在左侧导航生成独立入口，名称最多 12 个字符；省略 `tab` 时不会生成左侧页签，也不会生成独立插件页。管理器「插件」卡片中的「打开工具页 / 打开扩展页」按此区分。
- 扩展页由 `serial_extensions`（v4，仅 API v8 识别）声明，与顶层 `tab` 解耦。仅扩展页插件始终跟随串口页当前端口；声明 `tab` 的插件可以在自有页选择跟随串口页或固定其他端口，固定到其他端口时扩展页不会出现在当前串口页的扩展栏中。
- API v7 的 `contributes.tabs` 是**自有 Tab 页内部**的分区页签，不是左侧导航页；左侧导航只认清单顶层 `tab`。声明 `ui`、`contributes` 或 `ui_presentation: "embedded_window"` 的插件仍应通过顶层 `tab` 暴露该页。
- 扩展页由 RustCOM 核心统一布局和渲染，插件只返回受校验的 JSON 页面描述和结果；插件不向串口页注入任意控件、HTML 或窗口。扩展页标签显示名优先取 `tab`，其次清单 `short_name`，再次激活并加载 `describe` 后取 `SerialPage.title`，否则暂用插件 `name`；清单 `icon` 声明 SVG 图标名，用于左侧插件页签、扩展标签及预留的输入工具栏图标槽；清单 `description` 提供扩展页顶部插件头的功能简述（未激活时也显示）。

宿主与插件职责分离：

| 主题 | RustCOM 宿主 | 插件进程 |
|---|---|---|
| 自有 Tab 页 | 提供导航、分组、输入控件、二次确认、结果/进度面板或 API v7 声明式 UI | 实现命令协议、业务校验、串口读写和结果输出 |
| 扩展页 | 渲染标签栏、激活状态、快捷指令、请求表单、帧预览、确认、执行结果和解码高亮 | 通过离线 `describe` 返回页面结构，通过离线 `preview` 生成帧预览，通过 `execute` / `decode` 返回业务结果 |
| 串口 | 打开端口、共享会话、FIFO 票据、代次校验、超时、取消和参数恢复 | 不打开系统 COM 句柄，只发送 `exchange` / `read` / `configure` / `lines` 等协议请求 |
| 授权与安装 | 启用状态、串口能力检查、扩展显式激活、签名校验与回滚 | 不读取或依赖宿主内部状态；安装前由用户确认权限 |

### 1.2 插件目录与清单

一个可以打包的插件目录只能包含两个普通文件，不能有子目录或符号链接：

```text
my-plugin/
  plugin.json
  my-plugin.exe
```

`plugin.json` 使用 UTF-8 编码，最大 256 KiB。入口 `entry` 必须与清单在同一目录，是不含路径的小写 `.exe` 文件名。宿主拒绝额外字段、未知版本和不符合约束的清单。

#### 仅 Tab 插件：最小离线工具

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

#### 仅扩展页插件：只读观察与配置

```json
{
  "schema": 1,
  "id": "com.example.observer",
  "name": "内容监测",
  "description": "监听串口 RX 文本并按规则提示。",
  "version": "0.1.0",
  "api_min": 8,
  "api_max": 8,
  "entry": "observer.exe",
  "capabilities": ["command", "serial.observe"],
  "serial_extensions": {
    "version": 4,
    "observe": true,
    "describe": "describe",
    "execute": "configure"
  },
  "commands": [
    { "id": "describe", "title": "读取扩展页面", "serial": false },
    { "id": "configure", "title": "保存监测规则", "serial": false }
  ]
}
```

这里没有顶层 `tab`，所以左侧没有独立页；启用后只在串口页右侧「扩展」栏出现。`observe: true` 表示激活后宿主附加只读观察进程，`execute` 作为离线配置命令使用，不向设备写入。

#### Tab + 扩展页插件：独立工作台 + 快捷请求

```json
{
  "schema": 1,
  "id": "com.example.device",
  "name": "设备工具",
  "description": "xMbus / 标准 Modbus 设备调试扩展。",
  "tab": "设备",
  "version": "0.1.0",
  "api_min": 8,
  "api_max": 8,
  "entry": "device-tool.exe",
  "capabilities": [
    "command",
    "serial.exchange",
    "serial.control",
    "serial.stream",
    "serial.configure"
  ],
  "serial_extensions": {
    "version": 4,
    "describe": "extension_describe",
    "preview": "extension_preview",
    "execute": "extension_execute",
    "detection": {
      "title": "示例设备",
      "rx_hex_patterns": ["FE A5"],
      "usb": []
    },
    "decode": { "command": "decode_frame" }
  },
  "groups": [
    { "title": "常用操作", "hint": "读取状态或修改运行参数。", "planned": ["批量升级"] }
  ],
  "commands": [
    {
      "id": "extension_describe",
      "title": "描述扩展页面（离线）",
      "serial": false,
      "group": "常用操作"
    },
    {
      "id": "extension_preview",
      "title": "生成帧预览（离线）",
      "serial": false,
      "group": "常用操作"
    },
    {
      "id": "extension_execute",
      "title": "执行扩展操作",
      "serial": true,
      "group": "常用操作",
      "timeout_secs": 300
    },
    {
      "id": "decode_frame",
      "title": "解析串口消息（离线）",
      "serial": false,
      "group": "常用操作"
    },
    {
      "id": "read_status",
      "title": "读取状态",
      "serial": true,
      "group": "常用操作",
      "fields": [
        { "id": "address", "label": "设备地址", "kind": "hex", "default": "00000001" }
      ],
      "confirm": "将向当前串口设备发送查询命令。",
      "timeout_secs": 15
    }
  ],
  "update_url": "https://downloads.example.org/device/latest.json"
}
```

启用后左侧出现 `设备` 页；串口页右侧扩展区同时出现设备扩展标签。扩展页生命周期命令（`describe`、`preview`、`execute`、`decode`）也必须在 `commands` 中声明为零输入字段命令，具体约束见第 4 节。

### 1.3 清单字段

| 字段 | 约束与含义 |
|---|---|
| `schema` | 固定为 `1` |
| `id` | 全局唯一，1–64 个小写 ASCII 字母、数字、点、下划线或连字符，首字符为字母或数字 |
| `name` | 非空，最多 64 字符，不含控制字符 |
| `short_name` | 可选；短显示名，用于扩展标签等短标签位置，非空且最多 12 字符；不会单独生成左侧导航页 |
| `icon` | 可选；宿主内置 SVG 图标名（小写 ASCII 字母、数字、`-`、`_`，1–32 字符），用于左侧插件页签、扩展标签与预留的输入工具栏图标槽；缺失或找不到资源时回退 `plug-zap` |
| `icon_svg` | 可选；插件自带的内联 SVG 源码（`<= 8 KiB`，须以 `<svg` 开头、`</svg>` 结尾，禁止脚本/外部链接/事件处理器等危险内容），优先于 `icon`，随清单一起受 `RCOM-PKG` 签名保护，无需主框架内置图标或重新编译 |
| `description` | 可选；扩展页顶部插件头显示的功能简述，最多 256 字符且不含控制字符；未激活时也会显示在统一激活卡片上方 |
| `version` | SemVer 版本号，例如 `0.1.0`、`1.2.0-beta.1` |
| `api_min`、`api_max` | 插件支持的协议闭区间；宿主协商 `min(api_max, 8)`，并要求 `api_min <= 协商值` |
| `entry` | 插件目录内的可执行文件名，使用与 `id` 相同的字符规则并以 `.exe` 结尾 |
| `tab` | 可选；声明后在左侧导航增加插件独立页，值为短名称，非空且最多 12 字符。省略时不生成独立页，仅扩展页插件通常不声明此项；同时声明 `tab` 和 `serial_extensions` 时两者并存，只声明 `tab` 时为仅 Tab 插件 |
| `commands` | 最多 16 条命令，`id` 在插件内唯一，`title` 非空且最多 64 字符；声明了命令时必须声明 `command` 能力 |
| `groups` | 可选，最多 8 组，按顺序展示在自有页；`title` 非空唯一且最多 32 字符，`hint` 最多 256 字符，`planned` 最多 12 项且每项最多 64 字符 |
| `serial_extensions` | 可选，串口页扩展描述 v4，仅协商到 API v8 时生效，见第 4 节；无效或未知版本会被跳过，但不影响已声明的插件自有页签 |
| `contributes` | API v7 可选，声明自有页内部页签、侧栏、工具栏和浮动操作，需要 `ui` 能力 |
| `ui` | API v7 可选，单页声明式 UI Schema；不能与顶层 `contributes` 同时使用 |
| `ui_presentation` | API v7 可选，`schema`（默认，宿主渲染）或 `embedded_window`（插件自有窗口，需 `ui` + `ui.embedded`，不能再声明 `ui`/`contributes`） |
| `update_url` | 可选，HTTPS URL，不接受登录信息或片段；用于检查签名插件更新，见[更新](updates.md) |

`plugin.json` 级说明：插件自有窗口通过 `ui_host_state.theme` 接收 RustCOM 已解析的外观模式（`dark` / `light`），在插件初始化后及模式变化时推送。主题协议仅定义模式，具体颜色、布局和控件样式由插件自行设计；缺少该字段时按 `dark` 处理，以兼容旧宿主消息。

命令字段：

| 字段 | 约束与含义 |
|---|---|
| `id`、`title` | 必填，规则同插件标识和标签 |
| `serial` | 布尔值，默认 `false`；为 `true` 时命令需要通过串口会话执行 |
| `demo_only` | 仅允许用于 `serial` 命令；为 `true` 时只在模拟回环端口执行，真实串口拒绝 |
| `group` | 可选，必须引用 `groups` 中声明的 `title`；未分组命令在分组页末尾的备用区展示 |
| `fields` | 最多 6 个声明式输入字段；`kind` 可为 `text`、`hex`、`file`、`folder`，`default`/`placeholder` 最多 512 字符，`id` 在命令内唯一 |
| `confirm` | 可选二次确认文案，非空且最多 256 字符；非空时点击命令先确认再启动进程 |
| `timeout_secs` | 可选命令总期限，`1–900` 秒；省略时离线命令默认 5 秒，串口 v2–v5 默认 12 秒，API v6 及以上默认 45 秒 |

界面把有 `fields` 的命令值序列化为 JSON 对象字符串，作为 `invoke.input` 传给插件，例如上面的 `read_status` 会收到 `{"address":"00000001"}`。不同命令类型的输入约定如下：

| 命令类型 | `fields` | `invoke.input` |
|---|---|---|
| 普通离线命令 | 有 | JSON 对象字符串，所有字段值 trim 后必须非空；值均为字符串 |
| 普通离线命令 | 无 | 自有 Tab 页的共享 HEX 输入框当前文本 |
| 普通串口命令 | 无 | 空字符串 |
| 扩展 `describe` | 必须无 | 空字符串 |
| 扩展 `preview` / `execute` | 必须无 | 宿主生成的 `SerialExtensionInput` 紧凑 JSON 字符串 |
| 扩展 `decode` | 必须无 | 宿主生成的 `SerialDecodeInput` 紧凑 JSON 字符串 |

普通命令的 `hex` 字段只表示输入用途，宿主不会替插件规范化或校验十六进制；插件应在命令逻辑中自行校验。普通命令任一字段为空时界面会在启动进程前拒绝执行；`file` / `folder` 字段通过系统路径选择器写入路径。

### 1.4 能力与版本

| 能力 | 最低 API | 约束与效果 |
|---|---|---|
| `command` | 1 | 声明命令；`commands` 非空时必须声明。纯观察插件可以没有命令 |
| `serial.observe` | 2 | 开启只读观察，接收 RX/TX 事件批次并更新面板；不占用写权。`serial_extensions.observe` 也要求此能力 |
| `serial.exchange` | 2 | 声明至少一条 `serial: true` 命令，允许串口读写事务；非 observe 扩展的 `execute` 也必须声明为串口命令 |
| `serial.control` | 3 | 同时需要 `serial.exchange`，允许事务内申请 DTR/RTS，每条命令最多 32 次；非 observe 扩展执行同样要求此能力 |
| `serial.flash` | 4 | 同时需要 `serial.exchange`，向用户展示长时写入权限标记，适合配合 `timeout_secs` 使用 |
| `serial.stream` | 5 | 同时需要 `serial.exchange`，允许无结束符分块读取和最多 262144 次流式操作 |
| `serial.configure` | 6 | 同时需要 `serial.exchange`、`serial.stream` 和 `serial.control`，允许事务内改波特率、清输入、查询未读字节数 |
| `ui` | 7 | 声明自有页面的声明式 UI Schema / 贡献点或插件自有窗口的基础 UI 权限 |
| `ui.runtime` | 7 | 需要 `ui`；允许持久 UI 工作进程接收事件并运行时 `ui_update` 替换已声明 Tab/侧栏内容 |
| `ui.embedded` | 7 | 需要 `ui`；允许插件在自身进程中创建原生窗口，由宿主嵌入左侧 Tab 区域并转发宿主能力 |

`serial` 命令至少要求 `serial.exchange`，`demo_only` 只能标记在 `serial: true` 命令上。协议版本协商为 `min(api_max, 8)`，插件在握手时应使用同一版本。

## 2. Tab 插件页：输入与执行

顶层 `tab` 声明后，左侧导航在「串口」下方按启用顺序出现插件工具页，插件管理器中的卡片提供「打开工具页」。有独立页的插件可以：

- **选择插件端口**：从串口页的当前端口中选择「跟随串口页」，或固定其他已枚举端口；选择固定端口后需点击「打开所选端口」。同一端口同参数自动共享核心会话、日志和事务调度，参数不一致会被拒绝；最后一个消费者释放后才关闭。仅扩展页插件没有端口选择区，始终跟随串口页。
- **查看连接与权限提示**：页头显示端口、波特率、连接状态、插件 ID、导航标签、来源和能力提示；离线插件提示不访问串口。
- **运行命令与输入参数**：`groups` 非空时按分组渲染卡片，组内依次显示提示、无字段命令按钮、带字段命令表单和禁用的 `planned` 规划项；分组外命令进入末尾备用区。`groups` 为空时按简单命令和表单命令顺序平铺。
- **声明式字段输入**：
  - `text`、`hex` 使用单行文本输入框，显示字段标签、默认值与占位提示；`hex` 语义由插件自行校验。
  - `file`、`folder` 显示当前路径和「选择文件 / 选择文件夹」按钮，通过系统路径选择器写入路径。
  - 所有字段共享同一份命令级状态；切换页面不会清空当前草稿。任一字段 trim 后为空时不会启动进程。
- **无字段离线命令共享 HEX 输入**：插件命令中包含任一 `serial: false` 且没有 `fields` 的命令时，插件页会显示共享「HEX 输入」框；这些命令的文本作为 `invoke.input` 原样传入。无字段串口命令收到空字符串。扩展页生命周期命令由扩展页按 `SerialExtensionInput` / `SerialDecodeInput` JSON 调用，不依赖这个输入框。
- **确认与期限**：`confirm` 非空时，点击命令先显示确认卡，列出插件、命令 ID、离线/串口属性、参数 JSON 和最长执行时间；确认后再启动进程。`timeout_secs` 会在按钮旁显示期限提示。
- **进度面板与结果**：命令执行过程中可最多发送 8 次 `view` 面板（标题、键值行、日志、观察标注），宿主按标题合并更新；最终以一条 `result` 或 `error` 结束。界面显示最终输出或错误、面板和运行状态，运行期间提供「取消运行」。切换页面不会取消任务；禁用、移除、取消或串口断线会回收进程与事务。
- **只读观察**：声明 `serial.observe` 的插件在自有页提供「开始只读观察 / 只读观察中 · 停止」开关。观察进程接收当前会话的 `events` 批次并回复面板，不占用写权，甚至在终端和其他工具同时收发时可读取完整流。纯观察插件可以没有任何命令，只声明 `serial.observe`。

API v7 可以提供声明式 UI Schema 或插件自有原生窗口来替代内置命令页；详见第 3 节。API v8 的串口扩展页与 Tab 页相互独立，详见第 4 节。

## 3. Tab 页声明式 UI

API v7 插件可以完全声明自有 Tab 页的布局和内容，宿主不按插件 ID 硬编码页面。页面由版本化的 UI Schema 描述，宿主校验后用原生 GPUI 控件绘制；插件不能注入 GPUI 对象、HTML、CSS、闭包或任意宿主操作。**该 UI 仍属于自有 Tab 页内容**，左侧导航入口由顶层 `tab` 提供，`contributes.tabs` 只是页内多页签。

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
      { "id": "quick_ping", "title": "广播探测", "icon": "search", "command": "quick_ping" }
    ],
    "floating_actions": [
      { "id": "reset", "title": "解除静默", "icon": "refresh", "command": "discover_reset" }
    ]
  }
}
```

约束：

- `contributes.tabs` 按顺序显示为插件页内部页签；`sidebar_panels` 显示在右侧；`toolbar` 和 `floating_actions` 只能引用无输入字段的已声明命令。
- 也可使用顶层单页 `ui: { "version": 1, "root": ... }`，但不能与 `contributes` 同时声明。
- `ui` / `contributes` 需要清单声明 `ui` 能力，协商版本至少为 v7。
- Schema v1 最多 8 层嵌套、256 个节点、每个容器 64 个子项；文本和标题有长度上限。未知类型、未知字段、重复 ID 或超限文档会被拒绝。
- 布局容器：`stack`、`row`、`columns`、`card`、`toolbar`、`tabs`、`divider`。
- 展示控件：`heading`、`text`、`badge`、`key_value`、`alert`、`progress`、`code`、`list`、`table`、`empty`。
- 交互控件：`button`（`command` 或 `event` 动作）、`form`（渲染某条命令的全部字段并通过宿主命令管线提交，保留 `confirm` 和串口限制）。
- 宿主插槽 `host_slot`：`connection`（串口、连接状态、端口选择和只读观察）、`panels`（插件返回的面板/日志）、`result`（运行状态、输出和错误）。插件决定插槽位置，宿主决定内容。
- 所有命令动作都经过现有权限检查：命令必须已在清单声明，串口命令需要 `serial.exchange` 和已连接会话，危险命令仍弹出二次确认。
- 声明 `ui.runtime` 时宿主启动持久 UI 工作进程。握手后发送 `ui_init`，插件用 `ui_update` 注册清单声明的 Tab/侧栏 ID；之后宿主用 `ui_event` 传递按钮事件（动作 `type: "event"`），插件可再次发送 `ui_update` 并用 `result`/`error` 结束该次事件。每个请求最多 8 次更新，单次响应最多 5 秒，初始化最多 10 秒。
- 完整 Schema 与消息细节见[协议参考](protocol.md#声明式插件-ui-与-api-v7)。

### 插件自有窗口（`embedded_window`）

若插件需要完全自由的界面（自定义布局、控件树、动画或第三方 GPUI 组件），可在 `plugin.json` 声明：

```json
{
  "api_min": 7,
  "api_max": 8,
  "tab": "设备",
  "ui_presentation": "embedded_window",
  "capabilities": ["command", "serial.observe", "serial.exchange", "ui", "ui.embedded"]
}
```

约束与流程：

- 嵌入模式不能同时声明 `ui` 或 `contributes`；由插件可执行进程自己创建并渲染原生窗口（Windows 下为 HWND）。顶层 `tab` 注册它在左侧的入口。
- 宿主启动持久 UI 进程（环境变量 `RUSTCOM_PLUGIN_UI_MODE=embedded_window`），握手后发送 `ui_window_init`；插件用 `ui_window` 返回 HWND 并以 `result` 结束初始化（限时 15 秒）。
- 宿主把该 HWND 设为主窗口的子窗口，按左侧 Tab 内容区（排除标题栏、导航、状态栏、右栏和已打开侧面板）同步位置、大小与显隐；切走 Tab 只隐藏、不杀进程。
- 插件通过 `ui_command` 请求宿主执行清单中声明的命令，宿主通过 `ui_command_result` 回传结果，并用 `ui_panel` 推送命令/观察进程的面板。插件仍不直接打开串口，串口读写完全由宿主执行。
- 面向用户的提示、完成或错误消息可通过 `ui_host_action` 的 `notify { message, tone? }` 统一推送到 RustCOM 右侧「通知」中心（自动带上插件名并弹出轻量气泡与未读角标），避免各插件自行实现重复的通知栏。
- 宿主通过 `ui_host_state` 推送连接状态、端口和主题（`theme` 为 `dark` / `light`）；插件通过 `ui_host_action`（`select_port`、`configure_port`、`open_port`、`close_port`、`reconnect_port`、`toggle_observer`、`cancel_command`）请求宿主能力动作，宿主用 `ui_host_result` 回复结果。`configure_port` 可携带独立于 RustCOM 串口页的 `port`、`baud`、`data_bits`、`parity`、`stop_bits`、`flow_control` 和 `open` 标志；实际打开、关闭、参数校验与共享会话冲突检查仍由宿主执行。
- **插件弹窗完全由插件自由设计。** 插件可以在自己的 GPUI 窗口中创建配置弹窗、确认弹窗、表单、向导、进度层、错误提示和自定义遮罩。RustCOM 不会把这些弹窗改写成宿主页面，也不限制插件使用 GPUI 或其他随插件分发的原生 UI 组件。
- 嵌入式插件的自由范围是插件自己的窗口客户区。弹窗应绘制在该窗口内部，背景区域由插件自己处理输入阻断和焦点恢复。插件也可以创建额外的原生窗口，但必须自行处理窗口生命周期、焦点、DPI、位置、关闭和宿主退出；RustCOM 只管理通过 `ui_window` 注册的主嵌入窗口。
- **自由 UI 不等于绕过宿主权限。** 串口打开、串口参数实际应用、命令执行、事务排队、取消、会话代次和危险操作仍必须通过宿主协议或声明的命令完成。插件可以自定义“修改地址”“重启”“进入 IAP”“OTA”等确认内容，但点击确认后仍由宿主校验权限、连接状态和命令清单，再执行串口事务。
- 如果插件需要与 RustCOM 主窗口共享状态，应通过 `ui_host_action` / `ui_host_result` 或声明式命令通道传递结构化请求，不要依赖修改宿主布局、注入宿主 GPUI 控件或模拟鼠标键盘。
- 协议细节与示例见[协议参考](protocol.md#插件自有窗口embedded_window)。

## 4. 串口扩展页

插件可在清单中声明 `serial_extensions` v4（仅协商到 API v8 时生效），由串口页右侧「扩展」栏呈现。v4 不再使用旧的静态面板/工具栏/浮动声明（v1–v3 已移除）；扩展区展示什么完全由插件通过离线 `describe` 返回的 `SerialPage` 动态描述，宿主用原生 GPUI 统一渲染快捷动作、请求表单、帧预览、确认与回执，插件不注入任意界面控件。

### 4.1 声明与命令角色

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

| 命令角色 | 清单声明 | 能力要求 | 输入 | 输出 |
|---|---|---|---|---|
| `describe` | `serial: false`，零字段 | `command` | 空字符串 | `SerialPage` JSON 字符串 |
| `preview` | `serial: false`，零字段 | `command`、已激活 | `SerialExtensionInput` JSON | `SerialPreviewResult` JSON 字符串 |
| `execute`（默认） | `serial: true`，零字段 | `serial.exchange`、`serial.control`、已激活 | `SerialExtensionInput` JSON | `SerialExecuteResult` JSON 字符串 |
| `execute`（`observe: true`） | `serial: false`，零字段 | `command`、`serial.observe`、已激活 | `SerialExtensionInput` JSON | `SerialExecuteResult` JSON 字符串 |
| `decode` | `serial: false`，零字段 | `command` | `SerialDecodeInput` JSON | `SerialDecodeResult` JSON 字符串 |

约束：

- `version` 固定为 `4`；`describe` 与 `execute` 必须成对声明，`preview` 可选；有效声明必须包含页面能力（`describe` + `execute`）、`detection` 或 `decode` 之一。`describe`、`preview`、`execute`、`decode` 命令 ID 两两不同，并且都必须已在 `commands` 中声明。
- 清单顶层 `tab` 与 `serial_extensions` 决定三类形态（见第 1.1 节）。扩展标签显示名优先采用 `tab`，其次 `short_name`，均未声明时在激活并加载 `describe` 后采用 `SerialPage.title`，加载前暂用 `name`；插件 `icon` 决定左侧插件页签与扩展标签上的 SVG 图标，清单 `description`（最多 256 字符）决定扩展页顶部插件头的功能简述，未激活时也显示。
- `preview` 必须离线、确定、无副作用；它只校验参数并生成完整线路帧和可选动态确认文案，绝不访问串口。默认 `execute` 复用共享 FIFO 串口事务队列；`observe: true` 时 `execute` 离线执行，不访问串口。
- 无效或未知版本的扩展会被宿主跳过，但不影响已声明的插件自有 Tab 页。没有 `describe` 的扩展（例如只声明 `detection` 或 `decode`）仍会出现在扩展标签栏，点击后显示无页面提示卡；这类扩展仍需显式激活后才参与日志解码等需要授权的操作。

### 4.2 `describe`：动态生成扩展页面

`describe` 返回 `SerialPage` JSON 字符串，包含页面标题/说明、最多 16 个快捷指令、最多 20 个请求模板和最多 16 个模态对话框（`dialogs`）。完整 JSON 字段见[协议参考](protocol.md#串口扩展描述-v4)。扩展面板顶部固定显示插件头：11px 小字「插件 `name` · v`version`」、12px 常规字重功能简述与 1px 分割线；简述优先取清单 `description`，未声明且页面已加载时回退 `SerialPage.description`。插件未激活时同样显示插件头，分割线下方才是统一激活卡片；页面 `description` 不再在卡片列表顶部重复渲染。

```json
{
  "version": 1,
  "title": "xMbus",
  "description": "xMbus / 标准 Modbus 调试扩展。",
  "quick_actions": [
    { "id": "device_info", "label": "读取设备信息", "icon": "info", "description": "广播读取 F0 设备信息" }
  ],
  "requests": [
    {
      "id": "modbus",
      "label": "Modbus 请求",
      "description": "选择帧模式与功能码，实时校验并生成完整线路帧。",
      "submit_label": "发送请求",
      "preview": true,
      "fields": [
        { "id": "mode", "label": "帧模式", "kind": "select", "default": "xmbus",
          "options": [{ "value": "xmbus", "label": "xMbus 扩展帧 (FE A5)" }, { "value": "std", "label": "标准 Modbus RTU" }] },
        { "id": "function", "label": "Function code", "kind": "select", "default": "03",
          "options": [{ "value": "03", "label": "Read Holding Registers (0x03)" }, { "value": "06", "label": "Write Single Register (0x06)" }] },
        { "id": "reg_read_count", "label": "寄存器数量", "kind": "number", "default": "1", "min": 1, "max": 125,
          "visible_when": [{ "field": "function", "equals": "03" }] }
      ]
    }
  ]
}
```

**快捷指令（`quick_actions`）**

- 无输入字段，点击后直接经 `execute` 执行；支持静态 `confirm`，宿主先弹出模态确认弹窗，确认后再执行。
- 快捷指令**不调用 `preview`**，因此不会按参数动态生成确认文案。它只有 `id`、`label`、可选内置图标 `icon`（缺省或找不到时用闪电图标）、可选说明 `description` 和静态 `confirm`。
- 当前宿主快捷按钮渲染图标和 `label`；请用简短明确的动宾短语作为 `label`，`description` 作为描述元数据（最多 256 字符）保留。
- 执行时宿主发送空 `values` 的 `SerialExtensionInput`：`{"version":1,"kind":"quick","id":"..."}`。

**请求模板（`requests`）**

- 一个扩展可声明多个请求模板；多于一个时在卡片内顶部按标签页切换，当前模板和每个模板的草稿分别保留。
- 可选 `card` 字段（非空，最多 32 字符）将请求模板分组为多张卡片：相同 `card` 归为一张卡片并在内部用页签切换，不同 `card` 按首次出现顺序依次渲染；未声明 `card` 时保持单卡片页签布局。观察型扩展的观察面板作为信息卡片渲染在这些表单卡片之后。
- 请求模板可选 `actions`（整个请求含表格与行内动作合计最多 64 项且 ID 唯一）在表单内提供平铺动作按钮：`header: true` 的动作显示在主卡片标题行右侧（适合导入、导出、新建等主操作）；`row` 相同者按行排在字段上方，非 `trailing` 左对齐并自动换行，`trailing` 固定该行最右侧（只有右侧动作时靠右）；无 `row` 的动作排在底部主提交按钮之前，其中 `primary: true`（且非 `icon_only`）的动作与主提交按钮使用相同的绿色主按钮样式和 30 逻辑像素高度（例如「测试 TTS」与「保存设置」并排一致）。`selected` 高亮当前项，`icon` 使用内置图标，`icon_only: true`（需声明 `icon`）只渲染方形图标按钮并以 `label` 作为悬停提示，`confirm` 先二次确认，`dialog` 引用 `dialogs` 打开模态对话框；`reload`（默认 `true`）仅对观察型扩展生效，控制成功后是否调用 `describe` 静默原地刷新页面数据（不显示整页加载卡片，保留草稿与滚动偏移）；表格行级动作可在结果中返回 `table_updates` 并设 `reload: false`，直接更新缓存页面对应行的 `disabled`、`cells` 与行动作 `selected`（例如启用/禁用规则只改图标与行状态，不重新调用 `describe`）。`fields` 为空且 `submit_label` 为空时宿主不渲染主提交按钮（适合只有方案/规则管理动作的卡片）。点击动作时宿主发送带 `action` 的 `SerialExtensionInput`；动作不触发 `preview`。
- 请求模板可选 `table` 在卡片内部再渲染一张带背景色的嵌套列表卡片：`title`、`empty` 与内部 `actions`（如右上角「新增」）位于嵌套卡片标题行；`columns`（1–6 项，含 `id`/`label`/可选 `width`/`mono`）定义列头，`rows`（最多 64 项，含 `id`/`cells`/`disabled`/`actions`）逐行展示单元格与行尾操作按钮。列单元格单行显示，固定宽度列与弹性列都使用 `truncate` 截断并在超宽时显示省略号 `…`；每行右侧预留操作图标位置，行动作可与单元格在同一行。拉宽面板可显示更多内容。行动作同样支持 `icon`、`icon_only`、`selected`、`dialog`、`confirm`、`reload`，但不能设置 `row`/`trailing`/`header`；`cells` 长度必须等于列数。点击表格标题行动作或行动作时的输入与请求动作一致（`id` 为请求模板 ID，`action` 为该动作 ID）。编辑等临时输入应通过 `dialog` 打开模态对话框，而不是在列表内嵌入编辑表单。
- 页面可声明 `dialogs`（最多 16 个）作为模态对话框模板（如新建方案、导入方案、新增规则、编辑规则）：沿用请求模板字段结构（`id` 与 `requests` 共用唯一空间），禁止 `card`、`preview`、`confirm`、`actions`、`table`。点击引用它的动作后宿主在当前扩展面板内弹出遮罩卡片；提交时发送 `id = 对话框 ID` 且省略 `action` 的输入，成功后关闭对话框（观察型扩展在后台静默刷新页面数据），失败保持对话框以便修正。
- 字段 `kind` 支持 `text`、`number`、`hex`、`bytes`、`select`、`checkbox`、`switch`、`file`、`folder`：
  - `text`、`number`、`hex`、`bytes` 使用单行文本输入框，默认值预填；`number` 在标题旁显示 `min..max` 范围提示；`placeholder` 为空时使用默认值作为输入提示。宿主只校验声明合法性和默认值范围，实际数值/十六进制合法性由 `preview` / `execute` 校验。
  - `select` 在按钮下方展开选项菜单，选项 1–32 个且值唯一；默认值需是已声明选项或空（空时取第一项）。
  - `checkbox` 与 `switch` 值为 `"true"` / `"false"` 字符串，默认 `"false"`（或显式声明）。
  - `file`、`folder` 通过系统路径选择器写入路径（「选择文件」/「选择文件夹」按钮），用于导入方案或目录选择，不需要用户手填路径。
- `visible_when` 最多 4 条条件，只能引用同一模板中**更早声明**的字段；只有全部条件都相等时字段才可见并参与输入。宿主只把当前可见字段及其当前值写入 `values`。
- 字段提供可选标签、`description`、`submit_label`、静态 `confirm` 和 `preview`（是否请求实时帧预览）。`preview: true` 只有在 `serial_extensions.preview` 存在且扩展已激活时才生效。
- 扩展页整体采用紧凑间距（普通按钮 24 逻辑像素高，主提交按钮与底部 `primary` 动作 30 像素高）；卡片按可用宽度自动换行，并按字段类型分配首选宽度（数值/HEX/布尔约 112、文本/下拉约 204、字节串与文件/文件夹约 300 逻辑像素），两个数值字段可在默认 320 像素侧栏同一行显示。扩展标签顶部为直角，底部分割线绘制在标签后方，当前标签覆盖分割线并与下方内容区连为一体；每个扩展的滚动容器绑定独立的 GPUI `ScrollHandle`，刷新数据或切换标签时保留滚动偏移。拖动扩展栏时保留当前模板和输入草稿，插件无需监听宽度或重复 `describe`。

### 4.3 输入 → 校验 → 帧生成 → 执行流程

扩展页的输入与功能生成链路如下：

1. **初始化**：扩展面板顶部固定显示插件头（小字「插件 `name` · v`version`」、功能简述与分割线）。插件未激活时宿主不调用 `describe`、不启动插件进程，只在插件头下方显示统一激活卡片（「插件未激活 / 点击图标激活」）。用户点击标签图标激活后才调用离线 `describe`，在分割线下方显示加载卡片，并在返回页面后为每个请求模板与模态对话框建立草稿、填入默认值并渲染输入控件。
2. **字段变化**：激活后用户修改任一可见字段，宿主更新草稿、递增修订号并清除旧预览，然后按约 180 ms 防抖调度离线 `preview`（仅当扩展声明了 `preview` 且当前模板 `preview: true`；模板首次选中或扩展激活后也会自动触发）。
3. **预览调用**：宿主发送当前可见字段的 `SerialExtensionInput`：
   ```json
   {"version":1,"kind":"request","id":"modbus","values":{"mode":"xmbus","function":"03","reg_read_count":"1"}}
   ```
   `values` 是字段 ID 到字符串值的映射（最多 16 项、值最多 512 字符），布尔值使用 `"true"` / `"false"`。`preview` 永不访问串口；过期预览结果会被丢弃，若草稿已再次变化则重新调度。
4. **预览展示与校验**：`preview` 返回 `SerialPreviewResult`：
   - 参数无效：`valid: false` 且非空 `error`，`title` / `summary` / `hex` 必为空且不能带 `confirm`；页面以红色显示「参数无效 · 原因」，提交按钮禁用并保留当前输入。
   - 参数有效：给出 `title`、`summary`、1–2048 字节完整线路帧的 `hex`（可含空格，插件应包含 CRC/校验）以及可选动态确认文案 `confirm`。界面在「帧预览」卡片显示摘要与 HEX、支持复制，只有有效预览且没有进行中的预览/待处理修改时才允许提交请求。
5. **提交与确认**：
   - 需要预览的模板：先等待预览完成；预览错误显示错误并拒绝提交；有效时优先使用 `preview.confirm` 作为动态确认文案，否则使用模板静态 `confirm`。
   - 不需要预览的模板或快捷指令：仅有静态 `confirm` 时先确认；没有确认文案直接执行。
   - 确认以扩展面板遮罩模态弹窗（居中卡片）显示操作名、确认文案和当前 `values` 键值，不在页面底部插入确认卡；取消回到表单且不丢草稿。
   - 请求动作与对话框：点击带 `dialog` 的动作打开宿主模态对话框；带静态 `confirm` 的动作先弹出模态确认弹窗；其余直接执行（输入带 `action`，不等待预览）。对话框提交发送 `id = 对话框 ID`、无 `action` 的输入，不经过确认弹窗；成功后关闭对话框并按需静默刷新页面数据，失败保留输入与错误供重试。
6. **执行**：
   - 默认扩展的 `execute` 是 `serial: true` 零字段命令，宿主把相同的 `SerialExtensionInput` JSON 交给共享 FIFO 串口事务队列，要求扩展已激活、当前端口已连接、调用代次匹配且插件声明 `serial.exchange` 与 `serial.control`。等待或执行期间可点击「取消运行」；断线、取消激活或插件退出会终止并释放队列。
   - 返回 `SerialExecuteResult`（`title`、`summary`、最多 32 项 `fields`、最多 32 行 `logs`，以及可选最多 64 项 `table_updates`）时，宿主先把 `table_updates` 应用到已渲染表格行（`disabled`/`cells`/行动作 `selected`），再显示「最近响应」结构化结果卡片；业务失败使用普通 `error`，显示「执行失败 · 原因」。失败、超时不会清空草稿和已有预览，便于修正后重试；修改参数会按第 2 步清除旧预览并自动重新生成。执行期间保留上一结果卡并在卡片标题行内显示执行状态与取消按钮，避免高度变化引起滚动跳动。
   - `observe: true` 的扩展 `execute` 离线执行、不访问串口；普通表单提交、模态对话框提交以及 `reload` 为 `true` 的动作成功后宿主调用 `describe` 静默原地刷新页面数据：原地替换页面描述，不显示整页加载卡片，保留输入草稿、最近回执和滚动位置（每个扩展的滚动容器由独立 GPUI `ScrollHandle` 跟踪，刷新后保持偏移不跳回顶部）；只有页面尚未加载或结构变化后的失败路径才显示加载/错误卡片。`reload: false` 的动作和快捷指令不调用 `describe`，保留当前草稿与结果卡片；结果中的 `table_updates` 会先原地更新对应表格行（启用/禁用等行级动作可只改图标与置灰，不整页刷新），`reload: true` 时再后台静默刷新整页数据。
7. **状态保留与清理**：激活状态下切换扩展标签、切换请求模板或收起扩展栏会保留各自草稿、预览与最近回执；取消激活会立即撤销串口授权、取消进行中的执行、清除交互状态与解码结果，随后回到统一的「插件未激活 / 点击图标激活」卡片。

### 4.4 只读观察扩展

```json
{
  "serial_extensions": {
    "version": 4,
    "observe": true,
    "describe": "describe",
    "execute": "configure"
  }
}
```

- 插件声明 `command` 和 `serial.observe`，`describe` / `execute` 均为零字段、`serial: false`；`preview` 可选且同样离线。
- 用户激活后，宿主在串口页当前连接上启动只读观察进程（`hello → bind → events → view`），仅接收 RX/TX 事件且不占用写权；连接建立或重连后自动重新订阅，断开时停止并显示等待状态。观察进程与配置命令相互独立，插件负责持久化并让观察进程在下一批事件加载新规则。
- 面板顶部固定显示插件头（清单 `name` · v`version`、功能简述与分割线，未激活时同样可见）；未激活时分割线下方只显示统一激活卡片；激活后扩展页按 `card` 分组渲染表单卡片，观察面板（标题与键值行来自 `view`）作为最后一张信息卡片渲染在表单卡片之后；离线时可编辑配置，表单或对话框提交、`reload` 动作成功后静默原地刷新页面数据并保留草稿与滚动位置（独立 GPUI `ScrollHandle` 跟踪滚动偏移，不跳回顶部），快捷指令保留编辑草稿。取消激活停止观察并清除面板与草稿。

### 4.5 被动识别（`detection`）与按需解码（`decode`）

- `detection` 只观察当前串口页会话已经收到的 RX 与端口枚举的 USB VID/PID，不额外打开串口、不启动插件进程、不发送探测命令、不自动激活。RX 文本正则忽略大小写并支持跨行锚点，在 16 KiB 滚动尾窗中匹配；`rx_hex_patterns` 对原始 RX 字节在 4 KiB 滚动字节尾窗中匹配；`usb` 匹配 4 位十六进制 VID/PID。命中后只展开右侧「扩展」栏并显示识别提示，仍需用户点击扩展图标激活；连接代次变化、断开、插件禁用/移除/更新时清除识别状态。
- `decode` 使用 v2 协议：用户展开串口日志记录详情时，宿主只用当前可见、已启用且**已激活**且声明 `decode` 的扩展，把该行原始字节范围封装为 `{"version":2,"seq":...,"rx":...,"offset":...,"line":...,"hex":"..."}` 异步发给插件（离线命令，不占用串口事务）。插件返回 `SerialDecodeResult`；不属于自己协议的数据返回 `applicable: false`（`title` / `summary` / `fields` 全空），宿主隐藏该结果。多个解码插件结果并列显示；悬停带 `offset`/`length` 的字段时在详情区原始 HEX 中高亮对应字节范围。取消激活、断线、清屏或重建日志时清除结果；超过 2048 字节的记录在本地直接标记失败。
- 完整字段约束、消息格式和上限见[协议参考](protocol.md#串口扩展描述-v4)、[插件与扩展契约速查](plugin-extension-contract.md)。

## 5. 插件进程生命周期

每次普通调用启动一个新进程，工作目录为插件目录。标准输出只承载协议 JSON Lines，每行含换行最多 65,536 字节，UTF-8 编码，写完立即刷新；诊断日志写到标准错误，宿主会读取并在界面上显示，保留的诊断内容有上限。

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
{"type":"invoke","id":1,"command":"read_status","input":"{\"address\":\"00000001\"}"}
{"type":"view","id":1,"panel":{"title":"设备状态","rows":[["温度","25 °C"]],"logs":[],"notes":[]}}
{"type":"result","id":1,"output":"读取完成"}
```

规则：

- 握手必须核对 `api` 和插件 `id`，`ready` 原样返回。
- 串口命令在 `invoke` 前收到 `bind`，字段见[协议参考](protocol.md#串口绑定与调用)。离线命令没有 `bind`。`observe: true` 的扩展 `execute` 也是离线命令。
- `invoke.id` 由宿主分配；后续 `exchange`、`read`、`configure`、`lines`、`view` 和最终 `result`/`error` 都使用同一个请求 ID。
- 每条命令以恰好一条 `result` 或 `error` 结束，然后以状态 0 退出。协议错误、异常退出或多余输出会被宿主视为失败。
- 失败时返回结构化错误，例如 `{"type":"error","id":1,"code":"invalid_arg","message":"参数无效"}`，不要把错误写到标准输出。
- 纯观察插件不接收 `invoke`，而是保持进程并接收 `events` 批次，用带事件请求 ID 的 `view` 回复；宿主最多同时运行 8 个观察进程。每个插件 ID 同时只允许一条命令或一个观察进程，不同插件 ID、不同端口可以并发。
- 扩展页的 `describe` / `preview` / `decode` 也是一次性离线调用；`execute` 按第 4.1 节决定离线或串口事务。插件应对每个角色按各自输入契约处理 `invoke.input`，不要把不同角色的 JSON 混用。

## 6. 使用 Rust SDK

Rust SDK 位于 `crates/plugin-sdk`，只依赖 `rustcom-plugin-api`、`serde_json` 和 `hex`，不链接宿主、核心或界面。SDK 提供 API v1–v7 的握手、绑定、串口读写、流式读取、事务配置、面板和运行时 UI 辅助；API v8 扩展命令通过通用 `invoke` / `finish` / `error` 与 `rustcom_plugin_api` 中的 `SerialPage`、`SerialPreviewResult`、`SerialExecuteResult`、`SerialExtensionInput`、`SerialDecodeInput` 等类型处理，无需链接宿主。将 SDK 与示例一起复制到独立仓库或直接用路径依赖即可构建。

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

扩展页命令通常使用 API v8 通用 `invoke` 处理 JSON 输入输出；`describe` / `preview` / `decode` 离线执行，串口 `execute` 与混合命令可用 `invoke_with_bind()` 自动区分（下面的 `build_page`、`validate_and_preview`、`execute_with_serial` 代表插件自身的业务函数）：

```rust
use rustcom_plugin_api::{SerialExtensionInput, SerialPage};
use rustcom_plugin_sdk::Client;

let mut client = Client::connect_stdio("com.example.device", 8).map_err(|e| e.to_string())?;
let (bind, call) = client.invoke_with_bind().map_err(|e| e.to_string())?;
match call.command.as_str() {
    "extension_describe" => {
        let page: SerialPage = build_page(); // 由插件构造动态页面
        client.finish(serde_json::to_string(&page).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    }
    "extension_preview" => {
        let input: SerialExtensionInput = serde_json::from_str(&call.input)
            .map_err(|e| e.to_string())?;
        let preview = validate_and_preview(&input)?;
        client.finish(serde_json::to_string(&preview).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    }
    "extension_execute" => {
        let input: SerialExtensionInput = serde_json::from_str(&call.input)
            .map_err(|e| e.to_string())?;
        let result = execute_with_serial(bind.as_ref(), &input)?; // 串口 execute 使用 client.exchange/read 等
        client.finish(serde_json::to_string(&result).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    }
    _ => client.error("unknown_command", "未知命令").map_err(|e| e.to_string())?,
}
```

常用方法：

| 方法 | 用途 |
|---|---|
| `connect_stdio(plugin, api)` / `connect` | 握手并校验宿主 `hello`；`api` 传清单协商结果 |
| `bind` / `invoke_with_bind` / `invoke` | 读取串口绑定或调用；混合插件可用 `invoke_with_bind()` 同时兼容离线和串口 |
| `write(tx, timeout_ms)` | 只写事务，等价于空 `until`，要求宿主返回空数据 |
| `exchange(tx, until, timeout_ms)` | 写入并等待结束符，返回截至结束符的数据，保留尾部 |
| `read(max_bytes, timeout_ms)` / `read_quiet` | API v5+ 流式读取，1–4096 字节；超时返回 `None`；`read_quiet` 增加静默窗口 |
| `configure` / `set_baud_rate` / `reset_input_buffer` / `in_waiting` | API v6 事务参数操作 |
| `control_lines` / `lines` | API v3+ DTR/RTS，需要 `serial.control` |
| `view` | 发送面板，每条命令最多 8 次 |
| `ui_init` / `ui_event` / `ui_update` | API v7 持久运行时 UI 辅助 |
| `finish` / `result` / `error` | 以结果或业务错误结束调用 |

完整类型定义和错误语义见 [`crates/plugin-api/src/lib.rs`](../crates/plugin-api/src/lib.rs) 与 [`crates/plugin-sdk/README.md`](../crates/plugin-sdk/README.md)。`examples/xmodem` 是使用 SDK 的完整流式长事务示例。

## 7. 使用 Python 客户端

`examples/python/rustcom_plugin.py` 是只依赖 Python 标准库的客户端，提供 API v2–v6 的串口绑定、交换/只写、流式读取、事务配置、控制线、面板和观察者辅助；`invoke` / `result` / `error` 也可直接用于 API v8 扩展命令，但扩展 JSON 需要自行用 `json` 编解码。将 `rustcom_plugin.py` 与插件脚本放在同一目录，或通过 PyInstaller 一起打包为单个 `.exe`。宿主不内嵌 Python 运行时。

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

## 8. 串口事务、观察与共享

- **串口由宿主持有**。插件不打开系统 COM 句柄。声明 `tab` 的插件可在自有页选择「跟随串口页」或固定另一个端口；仅扩展页插件没有端口选择区，始终跟随串口页。同端口同参数由核心共享同一个会话和事务调度；参数不一致会拒绝，不同端口可以并行。
- **API v6 使用 FIFO 票据**。调用先在连接上排队，等待期间不启动插件进程、不碰串口；到达队首才取得事务。每条连接最多 32 个等待票据，每条最多 32 条人工待发队列分开计数，已经接受的人工发送保持在票据之前。API v1–v5 遇到忙或人工待发时返回「串口忙」。扩展页的串口 `execute` 与普通串口命令使用同一队列和连接代次检查。
- **事务内资源自动恢复**。事务开始时记录 DTR/RTS 与波特率；正常结束、取消、断线或失败后宿主尝试还原。修改参数使用 `configure`，不要依赖进程自己恢复。
- **写入与响应分离**。`write` 只写不等待结束符；`exchange` 写后等待一个结束符或超时；`read` 按块读取不等待结束符，读取超时保留事务租约。命令结束时以 `result`/`error` 收尾，宿主取消或断线会使 SDK 返回错误，进程应非零退出而不要报告成功。
- **模拟回环与真实设备**。`bind.demo == true` 表示当前是内置模拟回环，只回传字节，不模拟业务协议。清单 `demo_only` 命令只允许在回环执行；涉及真实设备写入、复位或擦写的命令应提供 `confirm` 和合适的 `timeout_secs`。扩展 `preview` 返回的帧预览和动态确认也可用于提醒危险参数。
- **只读观察**。声明 `serial.observe` 后，插件页提供观察开关；扩展 `observe: true` 时，激活扩展即自动订阅串口页当前连接。观察进程收到 `events` 并回复面板，不占用写权，可以在终端和其他插件同时收发时读取完整流。收到的每个事件包含序号、相对时间、方向和 HEX 原始字节；详细结构见[协议参考](protocol.md#观察事件与面板)。
- **扩展页生命周期命令**。`describe`、`preview`、`decode` 和 observe 扩展的 `execute` 都是离线命令，不占用串口、不改动事务；非 observe 扩展的 `execute` 会进入共享串口事务队列，受激活状态、连接代次、取消和超时约束。

## 9. 打包、签名与安装

### 9.1 准备入口与目录

- **Rust 插件**：按 [XMODEM 示例](../examples/xmodem/README.md#脱离宿主工作区独立构建) 或 [`crates/plugin-sdk/README.md`](../crates/plugin-sdk/README.md) 构建独立的 `*.exe`。只把 `plugin.json` 与声明的入口 `*.exe` 放进插件目录。
- **Python 插件**：用 PyInstaller 等工具打包成单文件 `.exe`，例如 [`examples/python/package.ps1`](../examples/python/package.ps1)。Python 运行时随插件包分发，不进入主体。
- 其他语言只需能作为独立进程运行并通过标准输入输出收发 JSON Lines。

### 9.2 生成密钥并签名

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

### 9.3 安装和升级

在 RustCOM 的「插件」页点击「安装签名包」，选择 `.rcom-plugin` 后先预览名称、版本、发布者公钥指纹、权限和命令变更，确认后安装。新安装插件默认禁用，点击「信任并启用」后可访问其界面：声明 `tab` 的插件在左侧出现工具页，仅扩展页插件在串口页右侧「扩展」栏出现，也可在插件卡片点击「打开扩展页」；禁用或移除会停止新调用并清理其界面。同 ID 升级保留启用状态，受管升级保留一个回滚点，可在插件卡片点击「回滚至 v…」。

插件源目录和安装包可以移走，宿主把受管插件解包到个人目录。卸载或替换前请自行检查插件产生的业务文件。内置公共示例：

| 插件 | 目录 | 特点 |
|---|---|---|
| CRC-16 | [`examples/crc16`](../examples/crc16/plugin.json) | 离线计算，Rust 直接使用 JSON Lines，API v1 |
| XMODEM | [`examples/xmodem/README.md`](../examples/xmodem/README.md) | Rust SDK，API v5 流式读取、进度面板和长事务 |
| Python | [`examples/python/README.md`](../examples/python/README.md) | Python 标准库客户端、pySerial 兼容适配与 PyInstaller |

## 10. 插件更新提示

插件清单可声明 `update_url`，例如 `"https://downloads.example.org/device/latest.json"`。宿主在启动检查或用户点击「检查更新」时请求该地址，按[更新](updates.md)中的签名清单格式比较版本，只提示有新版本，不自动下载或替换插件。用户取得新 `.rcom-plugin` 后通过「插件 → 安装签名包」确认权限变更再升级。

用 `plugin-pack feed` 为插件生成签名清单：

```powershell
& $tool feed plugin:com.example.hello 0.2.0 `
  https://downloads.example.org/hello/0.2.0/hello.rcom-plugin `
  D:\dist\hello.rcom-plugin D:\keys\plugins.pk8 D:\dist\latest.json
```

不要把插件清单签名与主程序更新混淆。主程序直接检查 GitHub 最新 Release 的单个 `rustcom.exe`，不需要插件清单。`plugin-pack feed` 只接受 `plugin:<id>` 目标。

## 11. 调试建议

- 调试时直接运行插件进程并手写 JSON Lines，或查看宿主界面显示的标准错误。标准输出只能发送协议行，普通日志必须写到标准错误。
- 先验证离线命令，再声明 `serial.observe`/`serial.exchange`；从所需最低 API 版本开始逐步增加能力，便于定位协议版本问题。
- 扩展页开发建议按顺序验证：`describe` 返回合法 `SerialPage`；`preview` 对每个请求模板的合法/非法参数返回严格符合 `SerialPreviewResult` 的结果（无效时返回 `valid: false` + 非空 `error`，且 `title` / `summary` / `hex` 为空、不带 `confirm`）；`execute` 对相同 `SerialExtensionInput` 重新校验并返回 `SerialExecuteResult`；最后测试 `observe` / `decode` / `detection`。
- 用模拟回环测试读写、进度面板、取消和退出；真实串口命令应处理 `bind.demo == true`、连接代次变化、超时和进程退出。
- 对文件写入先校验路径，拒绝路径穿越和符号链接；对破坏性操作添加 `confirm` 和合理 `timeout_secs`，失败时返回错误而不是伪造成功。扩展页的静态确认放在模板/快捷指令的 `confirm`，依赖参数的动态确认放在 `preview.confirm`。
- 插件页的公开示例可以直接作为起点：先看 `examples/crc16/src/main.rs` 的最小协议，再看 `examples/xmodem/src/main.rs` 的 SDK、长事务和进度面板用法。

## 12. 插件数据目录与 `settings.json` 参数规范

插件需要持久化自身界面布局、运行参数或业务方案时，应统一写入个人数据目录，**禁止**向 `%LOCALAPPDATA%\RustCOM\plugins\<id>\` 写入可变数据（升级或回滚插件会替换该目录）：

```text
%LOCALAPPDATA%\RustCOM\plugin-data\<plugin_id>\
  settings.json       # 插件自身参数与界面状态（必须带 schema 版本）
  ...                 # 其他插件业务数据子目录（如 bundles/、profiles/ 等）
```

### `settings.json` 约定

1. **命名与路径**：目录名必须与清单 `plugin.json` 的 `id` 完全一致（例如 `rustcom.espfs` → `%LOCALAPPDATA%\RustCOM\plugin-data\rustcom.espfs\settings.json`）。
2. **版本字段**：顶层必须包含整数型 `schema`（从 `1` 起递增，标识配置结构版本）和字符串型 `plugin_version`（写入该文件的插件版本，用于排查与兼容）：
   ```json
   {
     "schema": 1,
     "plugin_version": "0.1.0",
     "right_width": 460.0,
     "baud": 921600
   }
   ```
3. **升级与容错**：
   - 除 `schema` 外，其余字段均应提供默认值（如 Rust 的 `#[serde(default)]`），缺省字段自动回退默认值，未知字段宽容忽略。
   - 当插件未来升级结构时递增 `schema`，启动读取时按旧 `schema` 做迁移；遇到无法识别的更高版本或损坏 JSON 时，不崩溃、安全回退默认值，避免静默覆盖用户原文件。
   - 写入时推荐先写同目录临时文件（如 `settings.json.tmp`）再替换，防止中断导致配置损坏。

## 13. 插件间松耦合服务（`services` 与 `Notify.speak`）

插件之间禁止直接互相调用或硬编码依赖其他插件 ID，统一通过 RustCOM 核心按**服务能力**路由：

1. **提供服务（如 TTS 插件）**：在 `plugin.json` 中声明 `"services": ["tts.speak"]`，并提供离线命令 `{"id": "speak", "title": "语音播报", "serial": false}`（`input` 为待朗读的纯文本）。只要插件在「插件管理」中处于**已启用**状态，宿主即可随时后台调用，**无需连接串口或激活串口扩展**。
2. **消费服务（任意嵌入式插件）**：发送 `UiHostAction::Notify { message, tone, speak: Some("烧录成功") }` 时，宿主会先推送右侧通知，再自动查找已启用的 `tts.speak` 插件朗读 `speak` 短语；若未安装或未启用 TTS 插件，则静默兜底播放 Windows 系统提示音（按 `tone` 区分成功/警告/错误音调）。

## 14. 统一工作台右栏能力（`inspector`）与插件角色定位

RustCOM 右侧工具栏（通知、搜索、扩展、运行、高亮、书签）由宿主工作台统一维护，不再绑定到单一的串口页。内置的「串口」页只是默认激活且不可卸载的核心工作台页面之一；外部插件按自身定位分为两类：

1. **工作台页面插件（声明了 `tab`）**：可在 `plugin.json` 中声明 `"inspector"` 数组，按需接入宿主右栏能力：
   ```json
   {
     "tab": "MQTT",
     "inspector": ["notice", "search", "bookmark", "highlight"]
   }
   ```
   - `"notice"`：通知中心（所有页面默认可用，可省略或显式声明）。
   - `"search"`：接入右栏「搜索」面板。宿主发送 `Request::UiSearch { request, query, regex, case_sensitive, direction }`，插件返回 `Response::UiSearchResult { request, total, hits, error }`；用户点击搜索结果或上一条/下一条时，宿主发送 `Request::UiNavigate { target }`。
   - `"bookmark"`：接入右栏全局「书签」面板。插件在消息/记录卡片上触发 `UiHostAction::Bookmark { target, title, preview, meta }`，宿主纳入全局书签列表；用户点击「定位」时自动切回该插件 Tab 并发送 `Request::UiNavigate { target }`。
   - `"highlight"`：接入右栏「高亮」面板。宿主在启动及用户修改全局高亮规则时，自动通过 `UiHostState.highlights` 推送已启用的 `UiHighlightRule` 列表，插件渲染文本时直接按规则着色。
2. **内生服务 / 扩展插件（未声明 `tab`）**：如 `TTS`，没有独立左侧页面，也不允许声明 `inspector` 右栏能力；通过 `services`（如 `"tts.speak"`）作为基础服务供宿主通知与所有页面随时调用，并可同时通过 `serial_extensions` 附着在串口页右栏「扩展」中提供规则配置。

## 15. 嵌入式插件（`embedded_window`）焦点仲裁、输入框与交互规范

由于嵌入式插件运行在独立进程并通过 Windows `SetParent(WS_CHILD)` 挂载到主窗口，为避免与 RustCOM 宿主右栏（搜索、高亮、书签）产生双焦点或快捷键落错窗口，所有嵌入式 GPUI 插件必须遵循以下统一协作规范：

### 15.1 双向单焦点仲裁（必须实现）

1. **宿主回收焦点时（插件主动失焦并交还硬件焦点）**：
   - 宿主在点击主窗口或右栏面板时，会对可见插件子窗口执行 `EnableWindow(child, 0) → SetFocus(parent) → EnableWindow(child, 1)` 脉冲剥夺硬件焦点，并下发 `WM_ACTIVATE(WA_INACTIVE)` 与 `Request::UiFocus { focused: false }`。
   - 插件收到 `Request::UiFocus { focused: false }` 时，先检查 `last_local_click`（若 120ms 内本插件刚刚被点击，则忽略过期失焦消息），否则标记 `pending_blur = true`；在 `render()` 顶部调用 `release_native_focus(hwnd)`（若 `GetFocus() == hwnd` 则 `SetFocus(GetParent(hwnd))`）并通过 **`window.defer(cx, |window, cx| window.blur(cx))`** 在帧外延迟执行失焦（确保 GPUI 派发 `InputState::on_blur` 并立刻停掉闪烁光标）。
   - 同时注册 `cx.observe_window_activation(window, |s, window, cx| ...)`，窗口失活时立即 `release_native_focus(s.hwnd)` + `window.blur(cx)`。
2. **插件获取焦点时（通知宿主失焦）**：
   - 在插件根容器的 `capture_any_mouse_down` 中：记录 `last_local_click = Some(Instant::now())`，清除 `pending_blur = false`，调用 `focus_native_window(hwnd)`（仅在 `GetFocus() != hwnd` 时调用 `SetFocus(hwnd)` + 异步 `PostMessageW(hwnd, WM_ACTIVATE, WA_ACTIVE, 0)`；**禁止**调用 `SendMessageW` 同步重入，也**禁止**调用 `AttachThreadInput(..., FALSE)` 破坏 `SetParent` 内置的队列关联），并立即向宿主发送 `UiHostAction::Focus`。
   - 宿主收到 `UiHostAction::Focus` 后（同样受 120ms `last_host_click` 防乱序保护），通过 `window.defer` 延迟调用 `window.blur(cx)` 使宿主右侧输入框失焦。
3. **点击插件内空白区域失焦**：
   - 在插件根容器挂载 `on_mouse_down(MouseButton::Left, ...)`：当 `!window.default_prevented()` 时调用 `window.blur(cx); cx.notify();`，避免光标一直停留在上一个输入框。

### 15.2 GPUI `.occlude()` 模态遮罩必查项

- 在 GPUI 中，`.occlude()` 会遮挡背后祖先元素的 hitbox，导致根容器的 `capture_any_mouse_down` 与 `on_mouse_down` **在遮罩区域内完全不会触发**。
- 因此，插件中**凡是带 `.occlude()` 的模态窗/浮层**（尤其是内部含输入框的弹窗），必须在遮罩自身单独挂载 `capture_any_mouse_down`（拦截右键 + 焦点仲裁）与 `on_mouse_down`（空白处失焦）。

### 15.3 统一视觉与右键约定

- **输入框聚焦样式**：禁止使用刺眼的绿色外框着色；边框统一保持常规 `Border`，聚焦时仅微调输入框背景色（Dark 模式 `#101317 → #1b222c`，Light 模式 `#ffffff → #f0f6ff`）。
- **禁用默认右键菜单**：RustCOM 工具工作台不建议在输入框和界面中弹出默认右键菜单；宿主及所有插件均应在根容器与 `.occlude()` 遮罩的 `capture_any_mouse_down` 中拦截 `MouseButton::Right` 并调用 `cx.stop_propagation()`。
- **只读长文本局部复制**：需要支持用户拖选复制局部内容的消息正文（如 JSON / HEX / 报文详情），推荐使用无边框的 `Textarea::new(&state).readonly(true).appearance(false).bordered(false)`。

## 16. 统一文件日志服务（`logfs`）

左侧「历史」页是 RustCOM 的统一日志文件管理中心（`logfs`）。内置「串口」默认接入 `logfs`，并在开启「记录」时持续写入；外部插件若需要将运行记录、收发历史或主题报文持久化并纳入「历史」页统一管理，只需声明 `"logfs"` 能力：

1. **在 `plugin.json` 中声明能力**：
   ```json
   {
     "capabilities": ["command", "ui", "ui.embedded", "logfs"]
   }
   ```
   - 宿主会在左侧「历史」页顶部以类似「全局设置」的下划线 Tab 栏自动为该插件生成专属 Tab（紧跟在「串口」之后），支持列表查看、内联预览、外部打开、打开目录与删除归档。
2. **通过 `UiHostAction` 写入日志**（宿主自动负责目录创建、文件名时间缀与安全清洗，插件无需自行管理磁盘路径）：
   - `UiHostAction::LogStart { session, ext }`：创建新日志文件到 `%LOCALAPPDATA%\RustCOM\history\plugins\<plugin_id>\<YYYYMMDD-HHMMSS>-<session>.<ext>`（`ext` 支持 `"log"` 默认 / `"jsonl"` / `"txt"` / `"csv"`）。
   - `UiHostAction::LogWrite { session, content }`：追加写入文本（单条不超过 32 KiB；若该 `session` 尚未打开则自动创建 `.log` 文件）。
   - `UiHostAction::LogStop { session }`：刷新缓冲区并关闭日志文件（写入中的文件在「历史」页会显示绿色「记录中 / 写入中」标记且禁止误删）。

## 17. 全局声明式插件设置（`manifest.settings` 与 `settings_title`）

插件配置推荐按性质分层：强业务结构与复杂列表留在插件自有 UI 并保存在 `plugin-data/<plugin_id>/`；而**全局默认偏好、开关、数值及无 Tab 内生服务插件（如 TTS）的基础参数**，可在 `plugin.json` 中通过 `settings` 与可选的 `settings_title`（最多 16 字符，缺省为 `<短名称>设置`）声明。

在 RustCOM 的工作台架构下，全局设置顶栏采用平行 Tab 布局：`串口设置` → 各已启用插件的全局设置 Tab（按标题字母序排列）→ `外观` → `更新中心`（框架本体设定锁定在最后），并支持顶部跨分类实时搜索；插件设置项直接平铺在主画布上并以 `1px` 分割线区隔，不套额外卡片外框：

```json
{
  "settings_title": "TTS配置",
  "settings": [
    {
      "id": "rate",
      "label": "全局语速",
      "description": "所有插件通过 notify.speak 播报时的语速（-10 ~ 10）。",
      "kind": "int",
      "default": "0",
      "min": -10,
      "max": 10
    },
    {
      "id": "notify_enabled",
      "label": "响应通知语音播报",
      "kind": "bool",
      "default": "true"
    }
  ]
}
```

- **支持的控件类型（`kind`）**：`bool`（`"true"` / `"false"`）、`int`（可选 `min` / `max`）、`select`（提供 `options: [{ value, label }]`）、`string`（单个插件最多声明 24 项）。
- **宿主下发方式**：
  1. **环境变量 `RUSTCOM_PLUGIN_SETTINGS`**：宿主启动任意命令、服务（如 `tts.speak`）、观察进程或嵌入式 UI 时，均会注入合并默认值后的紧凑 JSON 对象（如 `{"rate":"2","volume":"100","notify_enabled":"true"}`），无 Tab 插件无需额外 IPC 即可读取。
  2. **实时推送 `UiHostState.settings`**：嵌入式 UI 插件除启动环境变量外，用户在「全局设置」修改参数时还会实时收到新的 `UiHostState.settings` 键值表。

## 18. 插件在线更新（GitHub / Gitea Release）

插件只需在 `plugin.json` 中声明仓库 HTTPS 地址 `update_url`（以及私有仓库可选的只读 `update_token`），即可接入宿主「更新中心」与「插件管理」的一键更新：

```json
{
  "update_url": "https://git.your-domain.com/owner/repo",
  "update_token": "readonly_access_token_optional"
}
```

- **自动识别规则**：
  - `https://github.com/<owner>/<repo>` → 自动请求 `https://api.github.com/repos/<owner>/<repo>/releases/latest`
  - `https://<gitea-host>/<owner>/<repo>` → 自动请求 `https://<gitea-host>/api/v1/repos/<owner>/<repo>/releases/latest`
- **发布规范**：在对应仓库发布正式 Release（非草稿/预发布），Tag 使用 SemVer（如 `v0.2.0` 或 `0.2.0`），并在 Release 附件中上传打包好的 `.rcom-plugin` 文件（推荐命名 `<plugin_id>-<version>.rcom-plugin`）。
- **安全保障**：`update_token` 仅向同域 HTTPS 发送 `Authorization: token ...`（跨站重定向自动拦截不转发），且下载后的 `.rcom-plugin` 仍须经宿主统一的 Ed25519 签名与权限变更确认后才会安装。

## 19. 插件声明式 MCP 能力（`manifest.mcp`）与远程服务

RustCOM 在「全局设置 → 远程服务」内置了统一的轻量 HTTP 服务（默认关闭、默认仅监听 `127.0.0.1`、强 Bearer Token 鉴权、默认只读），同时对外提供：

1. **标准 MCP Streamable HTTP（`POST /mcp`，JSON-RPC 2.0）**：内置串口状态、端口列表、日志读取、历史文件查询、通知与书签读取，以及在显式开启「允许写入与发送」后的 `serial_send`。
2. **移动端 / 桌面端 Web 实时监控（`GET /`）**：使用相同 Token 登录，支持 RX/TX 实时流、文本/HEX 切换、关键字筛选、跟随/清屏及受控发送栏。

插件**无需自己启动 HTTP 或 MCP 服务器**，也无需为不需要 MCP 的插件（如烧录、语音播报）做任何改动；仅当插件希望将部分查询或控制能力暴露给外部 AI 客户端时，在 `plugin.json` 中声明 `mcp` 数组即可：

```json
{
  "mcp": [
    {
      "name": "list_topics",
      "description": "获取当前已收集的 MQTT 主题列表",
      "command": "mcp_list_topics",
      "read_only": true,
      "input_schema": {
        "type": "object",
        "properties": {
          "prefix": { "type": "string", "description": "按主题前缀筛选" }
        }
      }
    },
    {
      "name": "publish",
      "description": "向指定主题发布一条消息",
      "command": "mcp_publish",
      "read_only": false,
      "input_schema": {
        "type": "object",
        "properties": {
          "topic": { "type": "string" },
          "payload": { "type": "string" }
        },
        "required": ["topic", "payload"]
      }
    }
  ]
}
```

- **字段约束**：
  - `name`：小写标识符（`1..=64` 字符），宿主对外自动加插件短前缀（如 `mqtt_list_topics`）避免多插件重名。
  - `command`：必须引用本插件 `commands` 中已声明的命令 ID；外部 AI 调用 `tools/call` 时，宿主会将 `arguments` 序列化为 JSON 字符串作为该命令的 `input`，沿用现有进程沙箱、超时与串口授权机制。
  - `read_only`：缺省为 `true`（只读分析）；设为 `false` 的写入/发送工具仅在用户在「全局设置 → 远程服务」中开启「允许写入与发送」时才会出现在 `tools/list` 并允许执行。
  - `input_schema`：可选 JSON Schema 对象（不超过 8192 字节），缺省为空对象 schema。
  - 单个插件最多声明 16 个 MCP 工具；未启用插件的 MCP 工具不会暴露。
