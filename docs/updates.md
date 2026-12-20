# 主程序与插件更新

[文档目录](README.md) · [编写插件](plugin-guide.md) · [协议参考](protocol.md)

RustCOM 将主程序更新和插件更新分开处理：主程序更新直接读取 GitHub 最新 Release 的单个 `rustcom.exe`；插件使用插件作者在自己的清单中声明的签名更新 JSON，只提示新版本，由用户手动安装新的 `.rcom-plugin`。

## 主程序更新

「全局设置 → 更新中心」显示内嵌在 EXE 中的版本和启动检查开关。应用启动加载插件后，如果启动检查开启，在后台请求最新 Release；网络不可用不会阻塞界面启动。也可随时点击「检查更新」。

- 默认接口为 `https://api.github.com/repos/huexpub/RustCOM/releases/latest`。构建主程序时可用编译期环境变量 `RUSTCOM_RELEASE_API_URL` 指向其他仓库或兼容接口；本地构建未指定，使用默认仓库地址。
- Release 的 `tag_name` 必须是北京时间格式 `YY.MM.DD.HH`（如 `26.12.20.11`）。标签的四个数字按数组比较，只有比当前 EXE 内嵌版本新才会提示更新，相同或较旧标签不触发安装。
- 最新 Release 必须已发布（拒绝草稿和预发布），且资产列表里有且只有一个名为 `rustcom.exe` 的文件。资产下载地址必须是 `github.com` 的 Release 下载地址，大小不超过 256 MiB；GitHub 返回 `digest: "sha256:..."` 时必须与下载内容的 SHA-256 匹配。
- 成功解析后，接口返回的原始 JSON 保存到 `%LOCALAPPDATA%\RustCOM\update-release.json`，仅作缓存和查看，不参与离线升级。
- 确认有新版后点击「下载并校验」，文件下载到临时目录并校验长度和摘要。只有校验通过后才会出现「安装并重启」。安装前请断开全部串口、停止录制、结束插件任务并关闭其他实例。
- 安装时程序在同目录创建临时助手，正常退出后由助手替换 `rustcom.exe` 并重启，旁边保留 `.rustcom-update-<随机标识>.bak` 旧版本副本。创建新版本进程失败时会尝试恢复旧版本；已经成功启动后的崩溃不在自动恢复范围内。
- 手动回退时先退出所有实例并备份个人目录，把 `.bak` 复制回 `rustcom.exe`。回退程序不会降级个人配置格式或插件数据。

主程序信任链依赖 GitHub 仓库写入权限、HTTPS 传输和可选资产摘要，客户端不携带 GitHub 登录令牌。目标仓库和 Release 资产需公开可读；私有仓库无法直接检查更新。首次使用请从 Releases 页面手动下载 `rustcom.exe`，之后的版本可由更新中心安装。

本地构建时，若设置了环境变量 `RUSTCOM_BUILD_VERSION`，该值会同时写入程序显示版本和 Windows 文件/产品版本；未设置时显示 Cargo 包版本。正式发布的 EXE 应使用与实际 Release 标签一致的构建版本。

主程序 Release 只包含单个 `rustcom.exe`，不再需要或生成 `latest.json`。

## 插件更新提示

插件清单 `plugin.json` 可加入可选的顶层字段：

```json
"update_url": "https://downloads.example.org/demo/latest.json"
```

省略该字段即完全离线；加入前请确保宿主支持该字段。只有已启用且声明地址的插件参与检查；没有地址的停用插件不会请求网络。

指向的 JSON 是插件签名清单 v1：

```json
{
  "schema": 1,
  "target": "plugin:com.example.hello",
  "platform": "windows-x86_64",
  "version": "0.2.0",
  "url": "https://downloads.example.org/hello/0.2.0/hello.rcom-plugin",
  "size": 12345678,
  "sha256": "<64 位小写十六进制>",
  "signature": "<128 位十六进制>"
}
```

- `target` 必须为 `plugin:<插件 id>`，`version` 使用 SemVer 并与安装版本比较，忽略构建元数据；相同或较低版本不提示。
- `url` 必须是 HTTPS 地址，指向对应的 `.rcom-plugin` 单文件包；`size` 和 `sha256` 描述插件包完整字节。
- `signature` 是对紧凑 UTF-8 JSON 数组 `["rustcom-update",schema,target,platform,version,url,size,sha256]` 的 Ed25519 签名，使用宿主信任的插件发布公钥验证。宿主默认信任内置开发公钥，或在构建时通过 `RUSTCOM_PUBLISHER_KEY` 替换为自己的 64 位十六进制公钥。
- 清单最大 64 KiB，更新包最大 256 MiB，插件包本身还受 64 MiB 入口限制。未知 schema、未知字段、平台或目标不符、摘要格式错误和签名不受信任均拒绝。

用 `plugin-pack` 为插件生成清单：

```powershell
$tool = '.\target\release\plugin-pack.exe'
& $tool feed plugin:com.example.hello 0.2.0 `
  https://downloads.example.org/hello/0.2.0/hello.rcom-plugin `
  D:\dist\hello.rcom-plugin D:\keys\plugins.pk8 D:\dist\latest.json
```

`plugin-pack feed` 只接受 `plugin:ID`。发布插件时先上传带版本的 `.rcom-plugin`，最后替换稳定地址上的清单。插件检查只提示有新版；用户通过「插件 → 安装签名包」确认发布者指纹和权限变更后完成升级，升级保留一个回滚点。宿主不会自动下载或执行插件更新包，也不执行插件进程来完成检查。

## 签名与密钥

- 插件签名和清单签名共用发布者的 Ed25519 密钥：`plugin-pack keygen` 生成 PKCS#8 私钥文件并打印公钥，`plugin-pack public` 可从已有私钥读取公钥，`plugin-pack pack` 打包目录，`plugin-pack feed` 生成签名清单。
- 私钥只应保存在仓库外或安全构建环境中，不能提交到源码、公开仓库或 Release。公开示例包使用的内置开发公钥没有随源码分发对应生产私钥。
- 改变宿主构建使用的 `RUSTCOM_PUBLISHER_KEY` 会改变信任的插件发布者；旧客户端仍只信任其编译时的公钥。正式分发前请固定插件密钥并备份。
- 插件签名验证发生在解包之前。安装预览会展示发布者公钥指纹、权限和能力变化，确认后宿主原子安装到个人目录；新插件默认停用，升级保留启用状态和回滚点。

更新中心的「导入插件清单」可选择本地插件签名 JSON，用于离线核对已启用插件版本；本地主程序清单不再使用，主程序只检查 GitHub 最新 Release。
