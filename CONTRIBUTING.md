# 贡献指南

感谢你关注 RustCOM。欢迎提交问题反馈、文档修正、框架改进和公开示例插件。

## 提交问题

- 说明复现步骤、期望结果和实际结果，附上版本信息（更新中心显示的版本或提交号）。
- 涉及串口问题时请写明端口类型（真实串口或模拟回环）、波特率和相关设置。
- 请勿在 Issue 中粘贴令牌、私钥、未脱敏的设备固件或包含敏感设备的完整日志。

## 代码与插件

- 主体框架、协议、SDK、UI 和 `examples/` 下的公共示例属于公开仓库。
- 私有工具插件请放在独立私有仓库开发，通过 `.rcom-plugin` 安装，不要向公开仓库提交私有业务代码或签名私钥。
- 新插件建议先阅读[插件开发指南](docs/plugin-guide.md)、[主体框架与插件架构](docs/architecture.md)、[插件与扩展契约速查](docs/plugin-extension-contract.md)与[协议参考](docs/protocol.md)，并通过 Rust SDK 或 Python 标准库客户端接入。
- 写接口、清单或协议字段时要考虑旧版本插件兼容；破坏性变更请在 PR 中说明。

## 本地检查

在 Windows x64 工作区根目录运行：

```powershell
cargo +stable fmt --all -- --check
cargo clippy --offline --locked --workspace --all-targets --no-deps -- -D warnings
cargo test --offline --locked --workspace -- --quiet
python -B -m unittest discover -s examples/python -p "test_*.py"
```

原生窗口烟雾测试需要交互式桌面：

```powershell
cargo test --offline --locked -p rustcom-ui native_smoke -- --ignored --nocapture
```

## 许可证

提交贡献即表示你同意按仓库的 [MIT License](LICENSE) 分发相关代码和文档。
