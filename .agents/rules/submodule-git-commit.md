# RustCOM 插件子模块 Git 提交约束

1. **修改插件代码时，只提交并推送对应插件子模块仓库**（如 `private/plugins/rustcom_plugin_espfs`、`private/plugins/rustcom_plugin_mqtt`、`private/plugins/rustcom_plugin_tts`、`private/plugins/rustcom_plugin_xmbus`）。
2. **禁止顺带提交或推送 RustCOM 主仓库**：仅在修改了主框架代码（如 `crates/`、`apps/`、`docs/`）或用户明确要求更新主仓库子模块指针时，才操作主仓库 git。
