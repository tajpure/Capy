<p align="center">
  <img src="./assets/logo.png" width="96" alt="Capy" />
</p>

<h1 align="center">Capy</h1>

<p align="center"><strong>把你看到的上下文，同步给你的 AI。</strong></p>
<p align="center">
  <a href="./README.md">English</a>
</p>

Capy 在 Mac 本地打通你跨窗口看过的聊天、网页与终端等等各类应用内容，将人类视角的工作上下文按需同步给任意 AI 助手。

## 核心特性

- **召回人类视角上下文**。为 Agent 提供人类视角的上下文按需快速查询能力。
- **溯源与回放**。按时间、应用和关键词找回原文，并在 Shuttle 中按时间线回放保存的画面。
- **原生轻量**。基于 Rust 与 Apple Vision OCR 原生构建，体量小巧且无需云端服务；支持变化检测、工作时段、Full / Balanced / Lite 模式与媒体容量上限，保持低后台与磁盘开销。
- **本地加密与可控授权**。数据库使用 SQLCipher 加密并由 macOS 钥匙串托管密钥，本地截图同样加密存储。新安装默认 Full 模式、截图保留 7 天，MCP 默认不分享图片；支持限定采集范围，随时暂停 AI 查询。

## 开始使用

适用于 Apple Silicon Mac，macOS 14 及以上。

### 1. 安装

**方式一：Homebrew**

```sh
brew install tajpure/tap/capy
```

**方式二：安装脚本**

```sh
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

#### 在 AI 助手中调用

在已授权的 AI 客户端（如 Claude Code、Codex、Cursor 等）中，直接让助手通过 Capy 拉取刚才的聊天、网页或终端线索，无需手动复制粘贴即可跨应用继续当前任务：

![在 AI 助手中调用 Capy MCP](./assets/demo-ai-assistant.png)

#### 交互主界面（`capy`）

不带参数运行 `capy` 打开交互主页，可一站式启停后台采集、管理 AI 客户端授权、检索历史、打开 Shuttle、查看运行状态与调整隐私和采集规则（支持方向键或数字键 `1–9` 快速跳转）：

```sh
capy
```

![Capy 交互主界面](./assets/demo-home.png)

#### 接续最近上下文（`capy resume`）

按应用名或主题关键词快速聚合最近相关会话，并自动关联同一任务下的其他窗口记录，配合 `capy read <编号>` 查看完整原文：

```sh
capy resume Claude
```

![capy resume 演示](./assets/demo-resume.png)

#### 跨应用关键词检索（`capy search`）

按关键词、应用或时间范围检索所有本地记录，直接高亮命中片段、窗口标题与网页 URL：

```sh
capy search "shipping"
```

![capy search 演示](./assets/demo-search.png)

#### Shuttle 时间线回放与溯源（`capy shuttle`）

运行 `capy shuttle` 打开原生时间线回放窗口，按日期、应用色带和关键词拖动浏览历史画面，并在右侧面板直接查看与复制重排后的 OCR 原文：

```sh
capy shuttle
```

![Capy Shuttle 时间线回放与 OCR 面板预览](./assets/shuttle-preview.png)

#### 隐私与授权管理（`capy privacy`）

随时检查当前授权客户端、采集模式与过滤规则；运行 `capy privacy pause` 立即暂停所有 AI 查询（`capy privacy resume` 恢复，`capy stop` 停止本地采集）：

```sh
capy privacy pause
```

![capy privacy pause 演示](./assets/demo-privacy.png)

---

[产品说明](./docs/product-guide.zh-CN.md) · [安全与性能](./docs/security-and-performance.zh-CN.md) · [隐私与授权](./docs/product-guide.zh-CN.md#隐私与授权) · [MCP 接口](./docs/product-guide.zh-CN.md#mcp-接口) · [GPL-3.0-only](./LICENSE)
