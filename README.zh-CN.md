<p align="center">
  <img src="./assets/logo.png" width="96" alt="Capy" />
</p>

<h1 align="center">Capy</h1>

<p align="center"><strong>把你看到的上下文，同步给你的 AI。</strong></p>
<p align="center">
  <a href="./README.md">English</a> ·
  <a href="./assets/Capy-Demo.mp4">观看演示</a> ·
  <a href="./docs/product-guide.zh-CN.md">产品说明</a>
</p>

Capy 在 Mac 本地打通你跨窗口看过的聊天、网页与终端等等各类应用内容，将人类视角的工作上下文按需同步给任意 AI 助手。

- **跨助手接续**。在 [Agent access](./docs/product-guide.zh-CN.md#支持的-mcp-客户端) 中连接 Claude Code、Codex、Cursor、Antigravity、Gemini CLI、Copilot、OpenCode、Hermes Agent、OpenClaw 等助手；其他本地 MCP 客户端可用 `capy agents --snippet` 获取配置。
- **溯源与回放**。按时间、应用和关键词找回原文，并在 Shuttle 中按时间线回放保存的画面。
- **原生轻量**。基于 Rust 与 Apple Vision OCR 原生构建，无需云端服务，安装包仅约 4.3 MB。实测（Apple M1）下，后台守护进程在待机/非工作时段平均 CPU 约 0.02%、内存 RSS 约 9.1 MiB（单次 MCP 查询进程约 11 MiB）；5 万条加密文本记录主库约 47 MiB，配合变化检测、工作时段、Full / Balanced / Lite 模式及 `max_storage_gb` 媒体容量上限，可按需控制磁盘与后台开销。
- **本地加密与可控授权**。数据库使用 SQLCipher 加密并由 macOS 钥匙串托管密钥，本地截图同样加密存储。新安装默认 Full 模式、截图保留 7 天，MCP 默认不分享图片；支持限定采集范围，随时暂停 AI 查询。

## 开始使用

适用于 Apple Silicon Mac，macOS 14 及以上。

### 1. 安装

```sh
brew install tajpure/tap/capy
# 或使用 npm：
npm install -g capy-cli
# 或使用安装脚本：
curl -fsSL https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh | sh
```

也支持离线安装包与源码构建，详见[安装与升级](./docs/product-guide.zh-CN.md#安装与升级)。

### 2. 初次配置

```sh
capy setup
```

按引导完成以下三步：
1. **确认采集模式与保存范围**。新安装默认 Full 模式（截图本地保留 7 天）；若只想保存文字，可在首次设置前运行 `capy mode balanced`，或用 `capy mode` 切换 Full / Balanced / Lite。只想预览不改动时，运行 `capy setup --preview`。
2. **授予系统权限并启动采集**。按 macOS 提示开启「屏幕录制」与「辅助功能」权限。
3. **勾选要接入的 AI 助手**。用空格选择客户端、回车保存，然后重启对应客户端并开启新对话。已连接的客户端可能将查询结果发送给模型服务商。

### 3. 简要使用

- **在 AI 助手中调用**：在已授权的助手里直接要求它通过 Capy 查找刚才的聊天、网页或终端线索，无需手动复制粘贴。
- **在终端中使用**：

```sh
capy                                      # 打开交互主页（检索、授权与隐私管理）
capy resume wechat                        # 按应用或关键词接续最近上下文
capy search "关键词"                       # 按关键词搜索历史记录
capy shuttle                              # 打开 Shuttle 时间线回放界面
capy privacy pause                        # 临时暂停 AI 查询（capy stop 停止采集）
```

- **在 Shuttle 中回放与溯源**：运行 `capy shuttle` 按时间、应用和关键词回放历史画面，并在右侧直接复制重排后的 OCR 原文。

![Capy Shuttle 时间线回放与 OCR 面板预览](./assets/shuttle-preview.png)

[产品说明](./docs/product-guide.zh-CN.md) · [隐私与授权](./docs/product-guide.zh-CN.md#隐私与授权) · [MCP 接口](./docs/product-guide.zh-CN.md#mcp-接口) · [GPL-3.0-only](./LICENSE)
