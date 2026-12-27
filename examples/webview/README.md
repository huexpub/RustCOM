# WebView2 嵌入式插件最小模板

用于演示如何在 RustCOM 中通过 `tao` + `wry`（Windows WebView2）接入 `embedded_window` 协议：

- 返回原生子窗口句柄（`Response::UiWindow`）并跟随宿主缩放/显隐
- 同步宿主暗黑 / 白色主题（`UiHostState.theme`）与全局设置（`UiHostState.settings`）
- 通过 `window.ipc.postMessage` 向宿主发送单焦点仲裁（`UiHostAction::Focus`）与通知（`UiHostAction::Notify`）

> 本目录仅保留最简源码作为开发参考，未纳入顶层 workspace 编译；需要独立预览时可在此目录执行 `cargo run -- --preview`。
