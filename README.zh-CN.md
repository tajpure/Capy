<p align="center">
  <img src="./assets/logo.png" width="96" alt="Capy" />
</p>

<h1 align="center">Capy</h1>

<p align="center"><strong>把你看到的上下文，同步给你的 AI。</strong></p>
<p align="center">
  <a href="./README.md">English</a>
</p>

Capy 在 Mac 本地打通你跨窗口看过的聊天、网页与终端等应用内容，将人类视角的工作上下文按需同步给任意 AI 助手：

- 微信、飞书聊完需求，切到 Claude Code 直接让它接着改，不用反复复制粘贴
- 浏览器查完报错、终端跑完测试，让 Codex 自己去翻刚才的上下文线索
- 忘了几天前在哪个窗口看过的配置或参数，在 Shuttle 里一搜直接回放画面

![Capy Shuttle 时间线回放与 OCR 面板预览](./assets/shuttle-preview.png)

## 核心特性

- **召回人类视角上下文**。内置 30+ 主流 MCP 客户端一键接入（Claude Code、Codex、Cursor、Antigravity、Gemini CLI、Copilot、OpenCode、Hermes Agent、OpenClaw 等，详见文末列表；其他本地客户端可用 `capy agents --snippet`），为任意 Agent 提供跨窗口上下文按需快速查询能力。
- **溯源与画面回放**。支持按时间、应用与关键词核对原文，并在原生应用 Shuttle 中按时间线回放历史画面。
- **原生轻量**。Rust + Apple Vision OCR 原生构建，完整发布包仅约 **4.3 MB**，纯本地运行、零云端遥测；待机内存约 **9 MiB**、5 万条加密库检索 P50 约 **0.6–3.2 ms**，配合变化检测、工作时段、Full / Balanced / Lite 模式与容量上限控制开销（详见[安全与性能](./docs/security-and-performance.zh-CN.md)）。
- **本地加密存储**。所有数据默认留在本地，采用 SQLCipher（AES-256）加密并由 macOS 钥匙串托管密钥，本地截图同样加密存储。
- **隐私过滤与可控授权**。默认过滤密码管理器等隐私应用、敏感窗口标题与网址，支持自定义黑白名单；MCP 默认不分享图片，随时一键暂停 AI 查询。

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

<details>
<summary>离线安装包与源码构建</summary>

- **离线安装包**：解压后打开 `Capy/Install.command`（默认安装到 `~/.local/bin`）。
- **源码构建**（需 Rust stable、Xcode Command Line Tools 与 macOS 14+ SDK）：

```sh
cargo build --release --locked --bins
export PATH="$PWD/target/release:$PATH"
bash macos-shuttle/build_shuttle.sh
```

</details>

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

![Codex 中的 Capy MCP 配置和查找 Chrome 中 Shuttle 指南的提问示例](./assets/demo-ai-assistant.png)

**推荐搭配 Agent Skill**（[skills/capy/SKILL.md](./skills/capy/SKILL.md)）：安装后，Agent 会在你提到跨窗口线索时主动触发 Capy、按两阶段策略检索，并在改动代码前核对本地真实文件：

```sh
npx skills add tajpure/Capy
```

也可手动将 [skills/capy/SKILL.md](./skills/capy/SKILL.md) 放入客户端的 Skills 目录，或把规则加入 `CLAUDE.md` / `AGENTS.md`。

#### 交互主界面（`capy`）

不带参数运行 `capy` 打开交互主页，可一站式启停后台采集、管理 AI 客户端授权、检索历史、打开 Shuttle、查看运行状态与调整隐私和采集规则（支持方向键或数字键 `1–9` 快速跳转）：

```sh
capy
```

![Capy 交互主界面](./assets/demo-home.png)

#### 接续最近上下文（`capy resume`）

按应用名或主题关键词快速聚合最近相关会话，并自动关联同一任务下的其他窗口记录，配合 `capy read <编号>` 查看完整原文：

```sh
capy resume --from "Google Chrome" Shuttle
```

![Capy 找回 Chrome 中的 Shuttle 指南及相关终端命令](./assets/demo-resume.png)

#### 跨应用关键词检索（`capy search`）

按关键词、应用或时间范围检索所有本地记录，直接高亮命中片段、窗口标题与网页 URL：

```sh
capy search "Shuttle"
```

![Capy 在 Chrome 和 Alacritty 中检索 Shuttle 的结果](./assets/demo-search.png)

#### Shuttle 时间线回放与溯源（`capy shuttle`）

运行 `capy shuttle` 打开原生时间线回放窗口（见顶部预览），按日期、应用色带和关键词拖动浏览历史画面，并在右侧面板直接查看与复制重排后的 OCR 原文：

```sh
capy shuttle
```

#### 隐私与授权管理（`capy privacy`）

随时检查当前授权客户端、采集模式与过滤规则；运行 `capy privacy pause` 立即暂停所有 AI 查询（`capy privacy resume` 恢复，`capy stop` 停止本地采集）：

```sh
capy privacy pause
```

![capy privacy pause 演示](./assets/demo-privacy.png)

---

<details>
<summary>支持的 MCP 客户端（30+）与 MCP 工具一览</summary>

**内置一键接入**（在 `capy` 主页选择 **Agent access** 勾选；其他本地 stdio 客户端运行 `capy agents --snippet`）：
- **编辑器与扩展**：Cursor、Windsurf、Antigravity、VS Code、VS Code Insiders、Cline / Roo Code、Continue IDE、Zed、JetBrains AI、JetBrains Junie、Amazon Q、Augment Code、Kiro IDE & CLI、Kilo Code
- **命令行与桌面助手**：Claude Code、Claude Desktop、Codex、Gemini CLI、GitHub Copilot CLI、OpenCode、Factory Droid、Cline CLI、Mistral Vibe、Warp、LM Studio、OpenClaw、Hermes Agent、Goose
- **其他开发工具**：Qwen Code、Kimi Code CLI、Qoder、CodeBuddy IDE、iFlow CLI、TRAE / TRAE CN / TRAE SOLO / TRAE SOLO CN

**只读 MCP 工具**：
- `resume_context`：按来源应用或主题接续跨窗口任务
- `search_memory`：按关键词、应用和时间范围检索原文片段
- `get_timeline_overview`：按日期查看时间线活动目录
- `read_session_detail`：按 `session_id` 读取完整原文（支持分段读取；图片分享默认关闭）

</details>

[安全与性能](./docs/security-and-performance.zh-CN.md) · [Agent Skill](./skills/capy/SKILL.md) · [GPL-3.0-only](./LICENSE)
