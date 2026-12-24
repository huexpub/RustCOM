# 主体框架与插件架构

[文档目录](README.md) · [编写插件](plugin-guide.md) · [插件与扩展契约速查](plugin-extension-contract.md) · [协议参考](protocol.md)

本文说明 RustCOM 主体分层、串口共享会话、插件进程和两类插件界面（自有 Tab 页与串口扩展页）的协作方式。面向插件字段、JSON 消息和开发步骤的细节分别见[编写插件](plugin-guide.md)与[协议参考](protocol.md)。

## 1. 总体分层

```text
┌──────────────────────────────────────────────────────────────┐
│ apps/desktop：Windows 入口、资源、打包发布                     │
├──────────────────────────────────────────────────────────────┤
│ crates/ui：GPUI 窗口与全部界面                                 │
│   串口终端 / TX shell / 日志与缩略图 / 搜索高亮历史             │
│   插件管理器 / 自有 Tab 页 / 串口页右侧扩展栏 / 嵌入式窗口      │
├───────────────────────────────┬──────────────────────────────┤
│ crates/plugin-host：插件进程    │ crates/core：串口核心          │
│ 清单校验、进程与 JSON Lines、   │ SessionHub 共享端口、FIFO 调度  │
│ 权限与授权、观察、签名包、更新   │ 事务、超时/恢复、日志缓冲       │
├───────────────────────────────┴──────────────────────────────┤
│ crates/plugin-api：清单、线协议与扩展描述类型                   │
│ crates/plugin-ui：插件面板与行内标注                           │
│ crates/plugin-sdk：Rust 插件客户端                             │
│ crates/analysis：ANSI/UTF-8 解码、高亮、检索与被动设备匹配      │
└──────────────────────────────────────────────────────────────┘
```

- **`crates/core`**：拥有串口会话、端口消费者租约（`SessionHub`）、写入事务的 FIFO 调度、连接代次、控制线/波特率恢复、串口日志事件缓冲和记录。终端页面与插件都通过同一个 Hub 使用端口，同端口同参数共享会话，不同端口并行。
- **`crates/plugin-api`**：宿主与插件共同依赖的纯数据类型，包含清单、请求/响应 JSON Lines 消息、面板、API v7 UI Schema 和 API v8 `serial_extensions` v4 页面/输入/预览/执行/解码类型。插件独立仓库只依赖此 crate 与 SDK 即可构建。
- **`crates/plugin-host`**：负责扫描/登记插件、校验清单和签名、按调用启动独立进程并管理标准输入输出、执行能力与串口权限检查、传递观察事件、调度扩展 `describe`/`preview`/`execute`/`decode` 作业、管理签名包和更新检查。宿主不把真实 COM 句柄交给插件进程。
- **`crates/ui`**：GPUI 桌面状态机。串口页负责连接、日志主体、TX shell 和日志分析工作台；右栏负责通知、搜索、高亮、书签、扩展、运行状态；左栏显示串口、历史、插件管理和所有声明顶层 `tab` 的自有页。`plugins/` 子模块分别承担内置 Tab 页渲染（`view.rs`、`schema.rs`、`live.rs`、`ports.rs`）、串口扩展页（`extensions.rs`）、扩展日志解码（`decode.rs`）和嵌入式窗口宿主（`embedded.rs`）。
- **`crates/analysis`**：纯分析能力，供接收日志和扩展识别共享，包括 ANSI/UTF-8 解码、高亮、搜索索引和基于 RX/USB 的被动设备关联。
- **打包与发布**：主程序发布单个 `rustcom.exe`；插件通过 `.rcom-plugin` 单文件 Ed25519 签名包安装到个人目录 `%LOCALAPPDATA%\RustCOM\plugins/<id>`。公开仓库只包含框架、SDK、公共示例和文档；私有插件位于独立仓库，不进入公开构建。

## 2. 主体运行链路

```text
启动
  └─ 加载个人偏好、高亮方案、插件登记（默认不自动连接/发送）
       └─ Desktop 初始化 PluginPage 与 Host（本地插件就绪）

串口连接
  └─ 串口页或声明 tab 的插件向 SessionHub 申请端口租约
       └─ 同端口同参数复用会话；参数冲突或已有独占消费者时拒绝
            ├─ RX/TX 事件 → Log 缓冲 → UI 日志块/缩略图/记录/搜索/高亮
            │                    ├─ 终端只读观察消费者 → 插件 events
            │                    └─ USB VID/PID 枚举 + RX 尾窗 → detection
            └─ 写入/事务 → 终端 TX 队列 → 共享 FIFO 调度 → 串口驱动写入

插件调用
  └─ UI 收集命令与输入（Tab 页 fields / 扩展页 SerialExtensionInput / 空 input）
       └─ Host 校验启用状态、能力、连接代次、待确认与超时
            ├─ 离线命令：直接启动一次性进程
            ├─ 串口命令：先申请/进入共享 FIFO 票据，再启动进程并 bind
            └─ 持久进程：只读观察者、运行时 UI 工作进程、嵌入式窗口进程
```

- 每个插件 ID 同一时间只允许一条命令或一个观察进程；不同插件 ID、不同端口可以并发。观察进程最多同时 8 个，只读事件，不可发送串口写请求。
- 串口命令在通过 `hello/ready` 握手后收到 `bind`（连接代次、是否模拟回环、USB-Serial/JTAG 标记）；事务锁由宿主掌握，结束时自动恢复 DTR/RTS 和临时波特率。
- 一次调用的最终状态必须由 `result` 或 `error` 结束；面板 `view` 最多 8 次，按标题合并展示。取消、断线、超时或插件退出会终止进程并回收事务和等待票据。
- 主窗口与插件之间的数据交换只通过 JSON Lines 或宿主渲染的结构化结果，不共享内存或 GPUI 对象。

## 3. 插件的三种形态

插件界面分为**自有 Tab 页**与**串口页右侧扩展页**两条线，由清单顶层字段决定：

| 形态 | 清单声明 | 导航/界面表现 |
|---|---|---|
| 仅 Tab 插件 | `tab`，无有效 `serial_extensions` | 左侧出现独立工具页；页面由内置命令/字段渲染器、API v7 声明式 Schema 或插件自有嵌入窗口呈现 |
| 仅扩展页插件 | 有效 `serial_extensions`，无 `tab` | 不生成左侧页或独立页；只在串口页右侧「扩展」栏出现，始终跟随串口页端口；插件管理卡片提供「打开扩展页」 |
| Tab + 扩展页插件 | `tab` 与有效 `serial_extensions` 同时存在 | 左侧有独立工作台页，串口页右侧扩展栏同时出现其扩展标签；扩展标签名优先取 `tab`，未声明时取动态页面标题 |

注意事项：

- 顶层 `tab` 才代表左侧导航入口，名称最多 12 字符；API v7 `contributes.tabs` 只属于插件页内部的二级页签，不能代替顶层 `tab`。
- 仅扩展页插件没有端口选择控件，也不能固定其他端口；声明 `tab` 的插件可以在自有页选择跟随串口页或固定端口，固定到其他端口时其扩展不会显示在当前串口页扩展栏。
- 插件清单可用 `short_name`、`icon` 与 `description` 声明标签短显示名、SVG 图标（用于左侧页签、扩展标签与预留输入工具栏槽）和扩展页功能简述（最多 256 字符）。扩展面板顶部固定显示插件头：小字「插件名称 · v版本」、较大字号功能简述和分割线；简述优先取清单 `description`，为空且页面已加载时回退 `SerialPage.description`。插件未激活时不调用 `describe`，分割线下方只显示统一卡片「插件未激活 / 点击图标激活」；用户点击标签图标显式激活后才获得串口授权、调用离线 `describe` 并展示完整页面。支持多插件同时激活，且激活/关闭由标签自身控制。

## 4. Tab 页输入与功能生成

自有 Tab 页在没有 `ui` / `contributes` 且非 `embedded_window` 时使用宿主内置命令页渲染器：

- 页面按清单 `groups` 分组展示命令与 `planned` 规划项；无字段命令显示为按钮，带字段命令渲染为表单卡片。
- 字段类型：`text`、`hex` 为文本输入框（`hex` 语义由插件校验），`file`、`folder` 使用系统路径选择器；宿主在启动进程前校验所有字段 trim 后非空，并把全部值序列化为 JSON 对象字符串作为 `invoke.input`。
- 无字段离线命令共享插件页的 HEX 输入框；无字段串口命令得到空字符串。
- 串口命令可声明 `confirm` 二次确认、`timeout_secs` 总期限和 `demo_only` 模拟回环限制；命令执行中可取消，结果输出、`view` 面板和观察面板在同一个插件页内展示。
- 声明 API v7 `ui`/`contributes` 时由宿主 GPUI 控件渲染 Schema；声明 `ui_presentation: "embedded_window"` 时由插件进程创建自己的 HWND，宿主只负责嵌入左侧 Tab 内容区、转发命令/面板/串口能力状态和动作请求。

## 5. 串口扩展页的输入、帧生成与执行

扩展页严格遵循“页面描述 → 表单输入 → 离线帧生成 → 确认 → 共享事务执行/离线配置”的链路：

```text
describe（激活后才调用；离线，不访问串口）
  └─ SerialPage：quick_actions + requests（可含 card / header / row actions / table）+ dialogs
       ├─ quick action 点击 ──► 静态 confirm（可选）──► execute（kind=quick, values={}）
       ├─ 请求动作 actions 点击
       │    ├─ 带 dialog ──► 宿主模态对话框（可含 file/folder 原生选择器）──► execute（id=对话框 ID）
       │    ├─ 带静态 confirm ──► 模态确认弹窗 ──► execute（带 action）
       │    └─ 直接执行 ──► execute（带 action；table_updates 原地更新表格行；观察型扩展按 reload 静默原地刷新数据）
       └─ request 字段变化
            ├─ 草稿 revision+1，清理旧预览
            └─ 防抖 180ms ──► preview（离线）
                 ├─ valid=false/error ──► 显示参数错误，禁止提交
                 └─ valid=true/hex ──► 帧预览卡片、复制、动态 confirm
                      └─ 提交 ──► 动态 confirm > 模板静态 confirm ──► execute
                           ├─ 默认：共享 FIFO 串口事务（serial.exchange + serial.control）
                           └─ observe:true：离线配置命令（serial.observe）
                                └─ 返回 SerialExecuteResult / error ──► 结果卡片 / 失败提示
```

- **面板结构**：扩展栏采用浏览器式横向标签条，标签顶部为直角，底部分割线绘制在标签后方，当前标签覆盖分割线并与下方内容区连为一体。插件头（插件名称与版本小字、功能简述、分割线）固定在滚动区上方，其下才是当前插件内容；滚动容器由每个插件独立的 GPUI `ScrollHandle` 跟踪，切换标签保留各自滚动位置。
- **输入**：请求模板支持 `text`、`number`、`hex`、`bytes`、`select`、`checkbox`、`switch` 以及 `file` / `folder` 九种字段（`file`/`folder` 使用系统路径选择器）、默认值、选项、数字范围提示和最多 4 条只引用前面字段的 `visible_when` 条件；宿主只把当前可见字段及其当前值（全部字符串）打包为 `SerialExtensionInput`。请求模板还支持 `card` 卡片分组、卡片标题行动作（`header: true`）、行内/底部平铺动作 `actions`（`row`/`trailing`/`selected`/`icon`/`icon_only`/`primary`/`dialog`/`confirm`/`reload`）、嵌套列表 `table`（单行截断列、行尾图标动作）与页面模态对话框 `dialogs`；点击动作或表格行动作时输入携带 `action`，对话框提交时 `id` 为对话框 ID 且省略 `action`。快捷指令无字段，只有静态 `confirm`，不走 `preview`。扩展页采用紧凑间距与宽度让数值字段可在窄侧栏同行显示；底部 `primary` 动作与主提交按钮采用一致的绿色主按钮样式和 30 逻辑像素高度。
- **帧生成**：`preview` 是离线零字段命令，不是查询串口；它只校验输入并返回完整线路帧（含 CRC/校验）、摘要和可选动态确认文案。过期响应按草稿 revision 丢弃并重新调度；扩展未激活时预览与提交均不发起。
- **执行**：`execute` 接收 `SerialExtensionInput`（普通表单提交与 `preview` 结构相同，动作点击额外带 `action`，对话框提交以 `id` 为对话框 ID）并在插件内重新校验；默认进入当前扩展绑定端口的共享 FIFO 队列，执行前检查激活状态、连接代次和队列，执行中可取消。失败、超时保留草稿供修正；参数变化则会清空旧预览并重新生成。结果中的可选 `table_updates` 可在展示前原地更新缓存页面的表格行（`disabled`/`cells`/行动作 `selected`），配合 `reload: false` 可让启用/禁用等操作只更新图标与行状态、不重新调用 `describe`；执行期间保留上一结果卡并在标题行内显示执行/取消状态，避免内容高度瞬时收缩导致滚动偏移被夹紧。
- **只读观察扩展**：`serial_extensions.observe=true` 时，未激活时扩展面板在插件头分割线下方只显示统一激活提示卡片；激活后在串口页当前会话上附加只读观察进程，实时接收 `events` 并回复面板；其 `execute` 是离线配置命令，表单提交、对话框提交以及 `reload` 为 `true` 的动作成功后触发 `describe` 静默原地刷新页面数据（原地替换页面描述，不显示整页加载态，保留输入草稿与最近回执；滚动容器通过按插件保存的 `ScrollHandle` 保持偏移，刷新后不跳回顶部；`reload: false` 保留当前页面并展示结果），观察进程保持独立并加载新配置；观察面板作为最后一张信息卡片渲染在表单卡片之后。
- **被动识别与日志解码**：`detection` 仅使用串口页当前已连接的 RX 尾窗与 USB 枚举信息做被动匹配，不启动插件进程、不自动激活；`decode` 只在用户展开日志记录时，向当前可见且已激活的解码扩展发离线解码请求，返回 `applicable: false` 时隐藏，返回字段偏移时在原始 HEX 中高亮。
- 扩展页生命周期命令（`describe`/`preview`/`execute`/`decode`）都必须先在清单 `commands` 中声明，并满足零输入字段及各角色 `serial`/能力约束；无效或旧版 `serial_extensions` 被跳过且不影响插件自有 Tab 页。

## 6. 状态生命周期与安全边界

- **激活集合**：每个扩展独立激活，`set_serial_grant` 授予其扩展权限；取消激活立即撤销授权、取消进行中作业、清除其草稿/结果/解码缓存，观察者随之停止。
- **连接代次**：断线、重连或端口变化产生新代次/新绑定，旧执行结果与解码结果被忽略或清除，防止过期回复作用到新连接；页描述与草稿在非取消激活的重绑场景可保留，预览与回执按新会话重建。
- **数据保存**：个人偏好、日志和受管插件在 `%LOCALAPPDATA%\RustCOM`；插件私有业务文件由插件自行管理。宿主不因插件源目录移动而破坏受管安装。
- **权限与信任**：插件进程拥有当前用户权限，宿主能力检查不是系统沙箱。桌面端只启用通过 Ed25519 签名校验的受管插件包；未经校验的登记被禁用。私钥、私有插件和日志不应提交公开仓库。

相关文档：

- [插件开发指南](plugin-guide.md)：清单、三类插件开发、输入/预览/执行、SDK、打包签名与调试
- [插件与扩展契约速查](plugin-extension-contract.md)：扩展开发边界、输入输出 JSON 与常见易错点
- [协议参考](protocol.md)：JSON Lines 消息、API v1–v8 限制与调度规则
- [功能与使用](features.md)：终端、日志、右栏扩展与管理页的用户操作说明
