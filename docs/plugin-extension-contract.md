# 插件开发与串口扩展声明速查（API v8 / `serial_extensions` v4）

本文把插件开发中最容易混淆的边界、命令声明、`serial_extensions` v4 契约和扩展栏行为收敛为一页，作为写插件时的对照清单。完整字段约束见[协议参考](protocol.md#串口扩展描述-v4)，开发步骤与示例见[编写插件](plugin-guide.md#4-串口扩展页)。

插件界面分为两条独立产品线：清单顶层 `tab` 提供左侧自有 Tab 页，`serial_extensions` 提供串口页右侧扩展页；两者可以单独声明，也可以组合为 Tab + 扩展页插件。API v7 的 `contributes.tabs` 只是自有 Tab 页内部的二级页签，不是左侧导航页。

## 1. 职责边界：宿主做什么，插件做什么

| 主题 | RustCOM 宿主（统一渲染与管理） | 插件（只负责协议与业务） |
|---|---|---|
| Tab 页与形态 | 顶层 `tab` 控制左侧入口；自有页可选内置命令/字段渲染、API v7 Schema 或 `embedded_window`；仅扩展页插件无独立页 | 声明正确的 `tab` 与 `serial_extensions` 组合；只实现命令、扩展角色和业务逻辑 |
| 扩展区界面 | 浏览器式标签页、灰/绿扩展图标激活开关、关闭按钮、字段控件、下拉菜单、预览卡片、确认卡片、结果卡片、错误/重试提示 | 不注入 GPUI 控件/HTML/窗口；只通过命令返回受校验的 JSON 描述和结果 |
| 激活与授权 | 维护每个插件独立的激活集合与串口权限；支持同时激活多个插件；取消激活立即撤销授权 | 不感知"当前是否激活"；`execute` 要求扩展已激活，串口事务还要求连接就绪 |
| 串口队列 | 共享 FIFO 票据、连接代次、DTR/RTS/波特率恢复、超时与取消 | 不打开系统 COM 句柄；只发 `exchange` / `read` / `configure` 等事务请求 |
| 参数预览 | 防抖调度 `preview`（约 180 ms）、丢弃过期结果、按 `visible_when` 过滤提交字段、显示校验错误 | `preview` 必须离线、确定、无副作用：校验参数并生成完整线路帧（含 CRC）与可选确认文案 |
| 二次确认 | 请求模板按"预览动态 `confirm` > 模板静态 `confirm`"弹出确认卡；快捷指令仅支持静态 `confirm`（不调用预览）；无文案直接执行 | 为请求模板声明静态 `confirm` 或在 `preview.confirm` 中按参数生成动态文案；为快捷指令声明静态 `confirm` |
| 日志解码 | 只在用户展开记录时，向"当前可见 + 已激活 + 声明 decode"的插件异步分发；隐藏 `applicable: false`；多插件分别展示；悬停字段在原始 HEX 高亮 | `decode` 为离线零字段命令；只解析宿主传入的单个记录字节范围，不访问串口 |

**硬原则**：宿主不按插件 ID 写特判；插件不依赖宿主已有布局；所有扩展动作都走清单声明的命令，串口事务走共享队列，观察插件的配置命令离线执行。

## 2. 清单与命令声明规则

- `api_min` / `api_max` 必须与当前宿主协商到 **API 8**；`serial_extensions` 仅 API 8 识别。
- 扩展用到的每条命令都必须先出现在 `commands` 中，并且 `id` 唯一、最多 16 条命令。
- 扩展相关命令必须是**零输入字段**（`fields` 省略或为空）——输入由宿主通过 `Invoke.input` JSON 字符串直接传递，不走普通命令字段表单：

| 命令角色 | 清单声明 | 能力要求 | 输入 | 输出 |
|---|---|---|---|---|
| `describe` | `serial: false`，零字段 | `command` | 空字符串 | `SerialPage` JSON 字符串 |
| `preview` | `serial: false`，零字段 | `command` | `SerialExtensionInput` JSON | `SerialPreviewResult` JSON 字符串 |
| `execute`（`observe: true`） | `serial: false`，零字段 | `command`、`serial.observe` | `SerialExtensionInput` JSON | `SerialExecuteResult` JSON 字符串 |
| `execute`（默认） | `serial: true`，零字段 | `serial.exchange`、`serial.control` | `SerialExtensionInput` JSON | `SerialExecuteResult` JSON 字符串（业务失败用普通 `error`） |
| `decode` | `serial: false`，零字段 | `command` | `SerialDecodeInput` JSON | `SerialDecodeResult` JSON 字符串 |

- `describe`、`preview`、`execute`、`decode` 的**命令 ID 两两不同**；`describe` 与 `execute` 必须成对声明，`preview` 可选；`decode` / `detection` 可单独存在（此时扩展标签下显示无动态页面的提示卡）。
- 清单顶层 `tab` 决定是否生成左侧独立插件页。三类插件由此区分：只声明有效 `serial_extensions` 而不声明 `tab` 是仅扩展页插件，不生成左侧页签和独立插件页，始终跟随串口页端口，右侧扩展标签使用 `SerialPage.title`（加载前暂用 `name`）；同时声明 `tab` 和有效 `serial_extensions` 是 Tab + 扩展页插件，扩展标签优先使用 `tab`；只声明 `tab` 是仅 Tab 插件。`contributes.tabs` 仅属于自有 Tab 页内部，不产生左侧入口。
- 插件显式声明 `serial.observe` 才可观察；声明了 `serial.exchange` 就必须至少有一条 `serial: true` 命令（扩展的 `execute` 算在内）。
- 有独立插件页的普通命令可继续使用 `fields` / `confirm` / `group` / `timeout_secs`；扩展命令不要复用普通命令页面表单。仅扩展页插件没有独立端口选择入口，始终跟随串口页。

## 3. `serial_extensions` v4 声明速查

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
      "usb": []
    },
    "decode": { "command": "decode_frame" }
  }
}
```

- `version` 固定为 `4`。**旧版 v1–v3 的 `panels` / `actions` / `toolbar` / `floating` 已彻底移除，不要再声明。**
- 有效声明必须满足：`describe + execute` 成对，或存在 `detection`，或存在 `decode`；无效/旧版本的扩展描述会被宿主跳过，但不影响已声明的插件自有页签。
- `detection` 只做被动识别：观察当前串口已收到的 RX（文本正则 / 十六进制字节串）与 USB VID/PID，不启动插件进程、不探测、不自动激活；命中后只展开扩展栏并提示。
- `decode.command` 与页面命令共用离线零字段命令约束；`decode` 输入/输出版本为 **2**。

### 只读观察扩展

```json
{"serial_extensions":{"version":4,"observe":true,"describe":"describe","execute":"configure"}}
```

插件声明 `command` 和 `serial.observe`，两个命令均为零字段、`serial: false`。激活后可离线编辑。提交表单成功后宿主重新获取页面，快捷指令保留编辑草稿。配置命令和观察进程各自独立，插件负责持久化并让观察进程加载新规则。

连接后，宿主订阅当前串口的新事件，使用 `hello → bind → events → view`。观察插件根据 `rx` 选择方向，遇到 `skipped` 清空跨包缓存。取消激活停止观察。此模式适用于持续监测，与展开单条记录才触发的 `decode` 相互独立。

## 4. 数据契约速查

### 4.1 页面描述 `SerialPage`（`describe` 返回，version 1）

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
      "description": "选择帧模式与功能码，实时校验参数并生成完整线路帧。",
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

- `quick_actions` 最多 16，`requests` 最多 12，请求字段最多 16；`kind` 取 `text` / `number` / `hex` / `bytes` / `select` / `checkbox` / `switch`。
- `visible_when` 最多 4 条且只能引用同一请求中**排在前面的字段**；宿主只把可见字段写入 `values`。
- 页面可以只有快捷指令或只有请求模板；两者都为空时 `description` 必须非空。

### 4.2 预览/执行输入 `SerialExtensionInput`（version 1）

```json
{"version":1,"kind":"request","id":"modbus","values":{"mode":"xmbus","address":"00000001","function":"03","start":"0000","reg_read_count":"1"}}
```

- `kind`：`quick`（快捷指令）或 `request`（请求模板）；`id` 对应页面中的动作/模板 ID。
- `preview` 与 `execute` 收到结构完全相同的输入；布尔值以 `"true"` / `"false"` 字符串传递。

### 4.3 预览结果 `SerialPreviewResult`（version 1）

```json
{"version":1,"valid":true,"title":"Modbus Read Holding Registers","summary":"标准 Modbus · 地址 0x1 · 1 B（含 CRC）","hex":"01 03 00 00 00 01 84 0A"}
```

- 参数校验失败返回 `valid: false` + 非空 `error`（`title/summary/hex` 必须为空，无 `confirm`），此时是正常结果而不是命令错误。
- 有效结果 `hex` 必须是 1–2048 字节的完整线路帧十六进制（可含空格，应包含 CRC/校验）；`confirm` 可按当前参数动态生成。`preview` 仅对声明 `preview: true` 且宿主存在 `preview` 命令的请求模板生效；快捷指令不调用 `preview`。
- 只有扩展已激活、`valid: true` 且没有待处理修改/进行中的预览时，宿主才允许提交请求。

### 4.4 执行结果 `SerialExecuteResult`（version 1）

```json
{"version":1,"title":"读取保持寄存器","summary":"成功读取 2 个寄存器","fields":[{"name":"寄存器 0x000A","value":"0x0003（3）"}],"logs":["TX ...","RX ..."]}
```

- `fields` 最多 32 项，`logs` 最多 32 行；字段与日志都受长度限制（详见协议参考）。
- 业务失败（设备异常、超时等）直接返回普通 `error { code, message }`，宿主在扩展结果区显示「执行失败 · 原因」，不影响插件其他功能。

### 4.5 日志解析（`decode` v2）

输入：`{"version":2,"seq":123,"rx":true,"offset":0,"line":0,"hex":"FEA5F65A"}`  
输出：`{"version":2,"applicable":true,"title":"...","summary":"...","fields":[{"name":"功能码","value":"...","raw":"F6","offset":2,"length":1}]}`

- 不属于自己协议的数据必须返回 `applicable: false`（此时 `title` / `summary` / `fields` 均为空），宿主隐藏该插件结果而不是显示未知协议块。
- 只有 `fields[].offset` / `fields[].length` 同时存在时才会启用悬停高亮（映射回原始 HEX 字节范围）；`raw` 用于字段原始字节文字展示。

## 5. 扩展栏交互约定（宿主统一实现）

- 扩展栏以浏览器式横向标签页排列当前串口可见的启用插件扩展，可同时激活多个；扩展图标本身即激活开关。激活与关闭都集中在标签上：点击扩展图标切换激活（灰为未激活，绿为已激活），激活后整个标签变为绿色背景，点击名称切换查看，激活标签右侧独立颜色（红/珊瑚色）的 `×` 取消激活（未激活标签的 `×` 为灰色不可点击）；不再提供顶部「扩展 / 收起」标题行、重复的插件标题栏或激活卡片。
- 无论是否激活，宿主都会调用离线 `describe` 并完整显示扩展页面；未激活时页面原样展示，但所有输入控件、快捷指令、参数预览生成与提交执行均禁用，并在顶部提示点击标签上的扩展图标激活；激活后即时恢复可用并自动生成预览。收起/展开整个扩展栏由右侧「扩展」图标切换。
- 取消激活会立即撤销串口授权、取消进行中的任务、清除交互状态与解码结果；随后页面以未激活禁用态重新获取并展示。激活状态下切换标签或收起扩展栏会保留输入草稿、预览结果与最近回执。
- 快捷指令默认直接执行；若声明了静态 `confirm`，宿主先显示确认卡再执行。快捷指令没有输入字段，也不会调用 `preview`。
- 请求模板在扩展声明了 `preview` 且模板设置 `preview: true` 时，字段变化后自动防抖预览（约 180 ms），提交前校验预览状态；动态 `preview.confirm` 优先于模板静态 `confirm`。未启用预览的模板直接使用静态确认或直接执行。
- 预览始终离线且不占串口；参数变化会清除旧预览并重新生成；执行失败或超时保留草稿与已有预览（不自动改参数）供修正后重试。执行经共享 FIFO 队列，等待期间可取消。

### 面板宽度和布局

插件按操作顺序声明快捷指令、模板和字段。RustCOM 根据卡片内部可用宽度自动换行，每行的剩余宽度由该行控件平分。拖动面板时保留当前模板和输入草稿。插件无需监听窗口大小，也无需重复调用 `describe`。

| 内容 | 宿主排版 | 插件编写建议 |
| --- | --- | --- |
| 快捷指令 | 每项首选 124 逻辑像素，默认宽度通常排两列，末行单项填满 | 用简短的动宾短语，建议 4–6 个汉字；当前按钮渲染图标与 `label`，`description` 作为描述元数据保留。`icon` 填内置图标名，如 `cpu`、`search`、`grid`，缺省或找不到时用闪电图标 |
| 请求模板 | 标签等宽分行，多模板时只在标签处显示模板名 | 用 `description` 补充用途，避免重复标题 |
| 参数 | 数值、十六进制、复选框和开关首选 144，文本和下拉框 224，字节串 320 逻辑像素。空间不足时单项可继续缩小 | 保持 `label` 完整，选项把辨识信息放在前面。不要用空格对齐，也不要假设相邻字段同排 |
| 帧预览 | 摘要与 HEX 分行，复制操作独立于字节正文 | 摘要描述关键参数，HEX 按字节用空格分隔 |

这些尺寸属于宿主样式，不参与协议校验。建议在 280、320、520 逻辑像素的面板上检查最长选项、条件字段和禁用状态。

## 6. 常见易错点（避免插件错乱）

1. **不要声明旧字段**：`panels`、`actions`、`toolbar`、`floating` 在 v4 中均非法；旧的 `{"serial_extensions":1}` 面板查询协议已删除。
2. **不要让 `describe` / `preview` / `decode` 访问串口**：它们必须是 `serial: false` 且零字段；默认扩展只有 `execute` 为 `serial: true`，`observe: true` 扩展的 `execute` 同样是 `serial: false` 离线命令。
3. **不要在 `execute` 里信任界面参数**：`execute` 会用相同 `SerialExtensionInput` 重新校验（调用同一套规划函数最省事）。
4. **不要把确认逻辑只藏在插件 UI 或 `execute` 内部**：确认文案应通过模板/快捷指令静态 `confirm` 或请求模板的 `preview.confirm` 暴露给宿主，否则用户无法提前看到；快捷指令只有静态 `confirm`，参数相关确认只能放在请求模板的 `preview.confirm` 中。
5. **页面字段引用顺序**：`visible_when.field` 必须指向同一请求中更早定义的字段；未知/非法枚举值在 `preview` 返回 `valid: false` 而不是让命令行崩溃。
6. **离线解码要返回 `applicable`**：多插件同时激活时，每个插件都应能安全地拒绝陌生数据（`applicable: false`）并保持空字段。
7. **不要在宿主硬编码插件 ID**：xMbus 的所有操作、页面、帧预览与解码都只通过上述通用契约声明；新增插件只需按同样规则提供命令与 `serial_extensions`。
8. **修改后同步测试**：扩展协议/描述改动请同步更新 `crates/plugin-api/src/serial.rs` 单元测试、`crates/plugin-host` 流式测试与插件 `tests/manifest.rs` / `tests/host_flow.rs` / `tests/process_stdio.rs`。

## 7. 当前 xMbus 实例对照

| 扩展角色 | xMbus 命令 | 说明 |
|---|---|---|
| 页面描述 | `extension_describe` | 5 个快捷指令（读取设备信息/硬件信息/广播发现/解除静默/Cluster 映射）+ 2 个请求模板（`modbus`：01/03/05/06/0F/10 与 xmbus/std；`device_ops`：F0/F7 查询、改址、重启、进入 IAP） |
| 帧预览 | `extension_preview` | 校验参数并生成含 CRC 完整线路帧；写操作返回动态确认文案；不访问串口 |
| 共享事务执行 | `extension_execute` | 经宿主 FIFO 执行上述快捷指令/请求，返回 `SerialExecuteResult` 结构化字段与 TX/RX 日志 |
| 检测 | `detection` | `title = "xMbus 设备"`，`rx_hex_patterns = ["FE A5"]` |
| 日志解码 | `decode_frame` | 离线 v2 解析 xMbus / 标准 Modbus / OTA 帧；非目标数据返回 `applicable: false`；字段带偏移用于悬停高亮 |
