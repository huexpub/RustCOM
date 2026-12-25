# RustCOM 文档

RustCOM 是 Windows 上的串口调试与插件工作台，主体使用 Rust、Tokio 和 GPUI，宿主通过独立进程和 JSON Lines 协议加载插件。公开仓库只包含框架、SDK 和公共示例插件。

## 文档导航

| 文档 | 内容 |
|---|---|
| [主体框架与插件架构](architecture.md) | 主体分层、串口共享会话、插件进程边界、三类插件形态、Tab 页输入与扩展页帧生成链路 |
| [编写插件](plugin-guide.md) | 三类插件形态、清单字段（含自带 `icon_svg`）、Tab 页输入/执行、API v7 声明式 UI、扩展页 `describe`/`preview`/`execute` 与观察/解码、SDK、打包签名与更新 |
| [插件与扩展契约速查](plugin-extension-contract.md) | API v8 插件开发边界、`serial_extensions` v4 命令角色、输入/预览/执行 JSON 契约、扩展栏交互与常见易错点 |
| [协议参考](protocol.md) | JSON Lines 线协议、API v1–v8、串口调用限制、共享调度与串口扩展描述约束 |
| [功能与使用](features.md) | 串口页、置顶与侧栏切换、字体缩放、`.rcomlog` 导入导出、日志与缩略图、右栏工具、扩展页交互、多端口共享和本地数据目录 |
| [更新](updates.md) | 主程序 GitHub Release 检查、插件签名清单与更新提示 |

## 示例与 SDK

| 资源 | 说明 |
|---|---|
| [`examples/crc16`](../examples/crc16/plugin.json) | 最小离线命令插件（仅 Tab 页），Rust，API v1 |
| [`examples/xmodem`](../examples/xmodem/README.md) | 基于 Rust SDK 的流式长事务插件，API v5，XMODEM-CRC 收发示例 |
| [`examples/python`](../examples/python/README.md) | Python 标准库协议客户端、pySerial 兼容适配器和 PyInstaller 演示插件 |
| [`crates/plugin-sdk`](../crates/plugin-sdk/README.md) | Rust 插件同步客户端 API |
| [`crates/plugin-api`](../crates/plugin-api/src/lib.rs) | 清单、消息、串口扩展、UI Schema 和面板类型定义 |

## 快速入口

- 运行主程序与模拟回环：[README](../README.md#下载与运行)
- 了解主体分层与插件形态：[主体框架与插件架构](architecture.md)
- 写一个自己的插件：[编写插件](plugin-guide.md)
- 查看扩展声明与输入输出速查：[插件与扩展契约速查](plugin-extension-contract.md)
- 查看协议字段和限制：[协议参考](protocol.md)
- 查看签名包与插件更新：[更新](updates.md)
- 问题反馈与本地检查：[贡献指南](../CONTRIBUTING.md)
- 开源许可证：[MIT License](../LICENSE)
