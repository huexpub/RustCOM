---
trigger: always_on
description: UI input placeholders and setting hints must describe function only, without example values.
---

# RustCOM UI 文案与设置排版约束

1. **禁止在输入框和界面提示中添加示例**：
   - 所有输入框 `placeholder`、设置项说明、弹窗提示文案，**只能说明功能、格式或数值范围**（如 `搜索设置项`、`包含正则（可留空）`、`输入波特率（50 ~ 4000000）`）。
   - **禁止**出现 `如 ...`、`例如 ...`、`示例：...` 以及任何具体设备名、厂商名、业务 Topic、假地址或项目标识。
   - 如需提供使用示例，只能写在插件或项目的 `README.md` 文档中，不得带入 UI 控件。

2. **全局设置布局规范（RustWorkbench 架构）**：
   - 顶层 Tab 顺序固定为：`串口设置` → 各已启用插件的平行设置 Tab（按标题排序，由 `manifest.settings_title` 指定）→ `外观` → `更新中心`（框架本体设定锁定在末尾）。
   - 插件全局设置页直接平铺在主画布上，**禁止套外层卡片框**；同一子页内不同参数项之间使用 `1px` `LINE` 横向分割线分隔。
