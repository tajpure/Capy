<p align="center">
  <img src="./assets/logo.png" width="96" alt="Capy" />
</p>

<h1 align="center">Capy</h1>

<p align="center"><strong>Sync the context you see to your AI.</strong></p>
<p align="center">
  <a href="https://github.com/tajpure/capy/releases"><img src="./assets/badges/releases.svg" alt="下载 GitHub 发布版本" /></a>
  <img src="./assets/badges/macos.svg" alt="macOS 14 及以上" />
  <img src="./assets/badges/chip.svg" alt="Apple Silicon" />
  <a href="./LICENSE"><img src="./assets/badges/license.svg" alt="GPL-3.0-only" /></a>
</p>
<p align="center">
  <a href="./README.md">English</a>
</p>

Capy 在 Mac 本地保存前台窗口里的**可见文字**，只记录你允许采集的内容。接入的 Codex、Claude Code、Cursor 等助手可以按需查询聊天、网页和终端里的记录，或直接接着另一个助手做到一半的任务继续改，不用再手动复制或重述背景。

## 使用场景

展开场景，看看助手如何根据一句话找回上下文。动图使用示例数据。

<details open>
<summary><strong>Claude Code 排查分页问题时中断</strong> · 「接着刚才 Claude Code 的工作做。」</summary>

![Codex 通过 Capy 找回 Claude Code 的排查记录和终端里的失败测试，核对代码后修复分页逻辑，验证前两页的偏移量分别为 0 和 10。](./assets/demo-handoff.gif)

</details>

<details>
<summary><strong>微信和飞书里的运费规则</strong> · 「按刚才微信和飞书里的需求改一下。」</summary>

![场景示例：Claude Code 通过 Capy 找回微信和飞书里的需求，将运费规则改为满 99 元包邮，否则收 6 元](./assets/demo-chat-to-claude.gif)

</details>

<details>
<summary><strong>浏览器上传报错和终端测试结果</strong> · 「刚才上传为什么失败了？帮我修一下。」</summary>

![Codex 对照浏览器报错和终端测试，将上传大小判断从小于改为小于等于，再测试 5 MB 和 6 MB 的文件](./assets/demo-debug-codex.gif)

</details>

<details>
<summary><strong>ChatGPT 里敲定的权限方案</strong> · 「按刚才在 ChatGPT 里定的权限方案改。」</summary>

![Codex 找回 ChatGPT 里最终敲定的独立授权方案，改为按客户端 ID 检查权限，验证授权 A 后 B 仍无权访问。](./assets/demo-permissions.gif)

</details>

<details>
<summary><strong>飞书群里的月报通知</strong> · 「查一下昨天定的月报截止时间，写句提醒。」</summary>

![Codex 通过 Capy 查到昨天飞书群里确认的截止时间是周四下午 4 点，并起草了一条月报提醒。](./assets/demo-report.gif)

</details>

<details>
<summary><strong>浏览器里读到的光照实验</strong> · 「刚才那篇文章里，每天光照几小时最好？」</summary>

![Codex 通过 Capy 找回浏览器里读过的示例文章，对比三组幼苗的生长数据，发现每天光照 9 小时的一组长得最快，一周长高 5 厘米。](./assets/demo-article.gif)

</details>

Capy 只向助手提供**已保存的记录**，不会实时共享屏幕，也无法补全未采集的段落或未打开的附件。识别网页版 ChatGPT 对话需要可辨认的页面网址。若有多个可能的任务，助手会先请你确认。

## 安装前先了解记录范围

- **微信聊天也可能被记录。** 默认采集符合规则的前台窗口。可以只允许工作应用，或用 `capy config allow` 调整。允许整个浏览器也可能包含个人标签页。过滤规则只影响新记录。
- **记录在本机加密保存，无遥测。** 默认 Full 模式保存截图 7 天。Balanced 不保存新截图，仍需屏幕录制权限。两种模式的文字默认不按天删除，较早的长文本可能被压缩。
- **已连接的助手可以主动查询历史。** 返回内容可能包含完整会话文字，客户端可能转发给模型服务商。MCP 默认不分享截图。自动召回会尝试过滤不相关的聊天，已授权的客户端仍能通过搜索或指定会话读取历史。
- **随时控制。** 在菜单栏可一键**暂停/恢复 AI 查询**、查看**最近 AI 读取**、**清理最近 5/15 分钟记录**，或按 `⌥⌘S` 随时打开 Shuttle 回放。命令行同样支持 `capy privacy pause`、`capy stop`、`capy audit --details` 与[清理范围预览](./docs/quick-start.zh-CN.md#控制记录和分享)。
- **可以先小范围试用。** 首次配置时可选 **Balanced 模式**（只存文字、不留截图），先放行 2–3 个工作应用。不想用了运行 `capy uninstall --purge`，即可停止采集、断开客户端并删掉本地数据和钥匙串密钥。

## 快速开始

适用于 Apple Silicon Mac，macOS 14 及以上。

```sh
brew install tajpure/tap/capy
capy setup
```

1. 选择保存方式和允许采集的应用，核对后确认启动。按 macOS 提示授予「屏幕录制」和「辅助功能」权限。
2. 用空格勾选 AI 客户端，回车保存；若所选客户端支持 Agent Skill，可按提示确认一并安装。让完成页上的 `CapyCheck` 测试码保持可见，等向导提示已保存。
3. 重启已接入的客户端，打开新对话，问「用 Capy 查一下，刚才安装完成页上 CapyCheck 后面的数字是什么？」核对答案。

终端不在采集范围内时，可把测试行写进允许的应用。Lite 仅支持「文本编辑」。随时按 Esc 跳过测试。已安装的版本若没有测试码，可展开下方手动验证。可选的 [Agent Skill](./skills/capy/SKILL.md) 会在配置向导中提供安装选项，引导助手在你提到其他窗口时主动查找记录。

<details>
<summary>安装脚本</summary>

```sh
curl -fsSL https://raw.githubusercontent.com/tajpure/capy/main/scripts/install.sh | sh
```

安装包包含 `capy` 命令行工具、后台采集和 MCP 服务、菜单栏应用及 Shuttle 回放窗口。安装脚本默认写入 `~/.local/bin`。若终端找不到 `capy`，可先运行 `export PATH="$HOME/.local/bin:$PATH"`。

</details>

<details>
<summary>离线安装包与源码构建</summary>

- **离线安装包**。从 [GitHub Releases](https://github.com/tajpure/capy/releases) 下载文件名以 `-setup.zip` 结尾的安装包，解压后打开 `Capy/Install.command`。安装结束后会自动进入配置向导。
- **源码构建**（需 Rust stable、Xcode Command Line Tools 与 macOS 14+ SDK）：

```sh
cargo build --release --locked --bins
export PATH="$PWD/target/release:$PATH"
bash macos-shuttle/build_shuttle.sh
```

</details>

<details>
<summary>手动验证与故障排查</summary>

`verified` 只表示客户端成功调用过工具。完成页的「Test record returned」表示 Capy 把本次测试码返回给了客户端。最终回答仍需自己核对。

1. 运行 `capy status`，确认后台服务正在运行，并检查采集模式和系统权限。
2. 在「文本编辑」里新建文档，输入 `CapyCheck`，再写一个自己选的测试词。让窗口在前台停留几秒，切回终端运行 `capy search "CapyCheck" --last 15m`，确认结果里有刚才的文档。
3. 在已接入的助手里开启新对话，问「用 Capy 查一下，我刚才在文本编辑里把哪个词写在 CapyCheck 后面？」核对答案，再运行 `capy agents` 查看客户端是否显示 `verified`。用 `capy audit --limit 5` 可查看最近的工具调用。

如果本地能搜到，但助手查不到，运行 `capy doctor`（脚本可用 `capy doctor --json`）。它会检查多套安装、AI 查询是否暂停，并对比已启用客户端与后台服务的程序路径、版本和数据目录。检查不会运行客户端配置中的命令或弹出密码框。CLI 和 MCP 可能拥有不同的钥匙串权限，因此报告会分别列出 CLI 的静默读取结果和 MCP 记录的拒绝时间。该客户端成功调用工具后会清除拒绝记录。

MCP 随 Capy 一起升级。如果客户端指向开发构建或带版本号的 Homebrew 路径，请用准备长期使用的那套 Capy 运行 `capy agents --snippet`，按需传入相同的 `--data-dir` 和 `--config`。对照输出更新客户端的启动命令和参数，保留工具权限。新接入的 Homebrew 客户端会优先使用指向同一程序的稳定 `opt` 链接。升级后重新连接客户端即可加载新版服务。诊断不会改写客户端配置。更多排查方法见[上手指南](./docs/quick-start.zh-CN.md)。

</details>

## 核心特性

- **召回人类视角上下文**。内置 30+ 主流 MCP 客户端一键接入（Claude Code、Codex、Cursor、Antigravity、Gemini CLI、Copilot、OpenCode、Hermes Agent、OpenClaw 等，详见文末列表；其他本地客户端可用 `capy agents --snippet`），为任意 Agent 提供跨窗口上下文按需快速查询能力。
- **溯源与画面回放**。支持按时间、应用与关键词核对原文，并在原生应用 Shuttle 中按时间线回放历史画面。
- **macOS 原生应用**。采用 Rust 和 Apple Vision OCR，在本地运行，无遥测。日常使用时，后台进程预计平均占用 **50 MiB 内存** 和 **7% CPU**。在 5 万条加密记录的[检索基准测试](./docs/security-and-performance.zh-CN.md)中，各类查询的 P50 延迟为 **0.6–3.2 ms**。
- **本地加密存储**。所有数据默认留在本地，采用 SQLCipher（AES-256）加密并由 macOS 钥匙串托管密钥，本地截图同样加密存储。
- **隐私过滤与可控授权**。默认过滤密码管理器等隐私应用、敏感窗口标题与网址，支持自定义黑白名单；MCP 默认不分享图片，随时一键暂停 AI 查询。

<details>
<summary><strong>本地架构与数据流</strong> · AI 助手能读到什么？</summary>

```mermaid
flowchart LR
  subgraph Mac["你的 Mac"]
    A["capyd<br/>采集与过滤"] --> C[("本地加密历史")]
    C --> D["CLI 检索与 Shuttle 回放"]
    C -->|只读 MCP 查询| F["AI 客户端"]
  end
  F -.->|可能转发| G["模型服务商"]
  style Mac fill:#f5f8fb,stroke:#95a9bd,color:#243e54
  classDef local fill:#e5f4ee,stroke:#47846e,color:#164535
  class A,C,D,F local
  style G fill:#fff1e5,stroke:#b26b42,color:#763a18
```

Capy 只查询已保存的记录。Full 模式支持截图回放。在「文本编辑」中，Full 优先保留辅助功能读取的可见文字，用 OCR 补充图片等区域的文字，其他应用仍使用 OCR。Balanced 只保存文字，Lite 仅通过辅助功能读取「文本编辑」的可见文字。MCP 默认不分享截图。

</details>

## 使用说明

### 在 AI 助手中调用

刚看完 [Shuttle 回放指南](./assets/demo-shuttle-guide.png)，切到 Codex 新对话，就忘了怎么逐帧回放。

> 刚才那页有哪些快捷键？

**连「Shuttle」都没输。** Codex 通过 Capy 找回了指南，列出三组快捷键，省去了切回原窗口、找页面和复制原文的步骤。

![Codex CLI 实测截图。提问只说了「刚才那页」，Codex 调用 capy.resume_context，找到 Shuttle 指南并列出空格、方向键和 Shift 加方向键的用法。](./assets/demo-codex-result.png)

<details>
<summary>查看实测时导入的示例指南与配置</summary>

![演示用的 Shuttle 回放指南，列出播放或暂停、逐帧回放和切换会话的快捷键](./assets/demo-shuttle-guide.png)

实测时，独立的 Capy 数据库里只导入了上面这一条指南记录。Codex CLI 已接入 Capy MCP 并安装 [Agent Skill](./skills/capy/SKILL.md)。新对话里只输入了上面那句话。

可用 `codex mcp get capy` 查看连接配置。

</details>

<details>
<summary>安装 Agent Skill（可选）</summary>

`capy setup` 会为已选且支持 Skills 的主流客户端（如 Claude Code、Codex、Cursor、Antigravity、Gemini CLI、OpenCode 等）提供一键安装内置 [Agent Skill](./skills/capy/SKILL.md) 的选项，`capy uninstall` 时也会自动清理。

如果跳过了该步骤，或需要为其他客户端单独安装，可运行：

```sh
npx skills add tajpure/capy
```

也可手动将 [skills/capy/SKILL.md](./skills/capy/SKILL.md) 放入客户端的 Skills 目录，或把规则加入 `CLAUDE.md` / `AGENTS.md`。

</details>

### 交互主界面（`capy`）

不带参数运行 `capy` 打开交互主页，可一站式启停后台采集、管理 AI 客户端授权、检索历史、打开 Shuttle、查看运行状态与调整隐私和采集规则（支持方向键或数字键 `1–9` 快速跳转）：

```sh
capy
```

![Capy 交互主界面](./assets/demo-home.png)

### 接续最近上下文（`capy resume`）

按应用名或主题关键词快速聚合最近相关会话，并自动关联同一任务下的其他窗口记录，配合 `capy read <编号>` 查看完整原文：

```sh
capy resume --from "Google Chrome" Shuttle
```

![Capy 找回 Chrome 中的 Shuttle 指南及相关终端命令](./assets/demo-resume.png)

### 跨应用关键词检索（`capy search`）

按关键词、应用或时间范围检索所有本地记录，直接高亮命中片段、窗口标题与网页 URL：

```sh
capy search "Shuttle"
```

![Capy 在 Chrome 和 Alacritty 中检索 Shuttle 的结果](./assets/demo-search.png)

### Shuttle 时间线回放与溯源（`capy shuttle`）

运行 `capy shuttle` 打开原生时间线回放窗口，按日期、应用色带和关键词拖动浏览历史画面，并在右侧面板直接查看与复制重排后的 OCR 原文：

```sh
capy shuttle
```

![Capy Shuttle 时间线回放与 OCR 面板预览](./assets/shuttle-preview.png)

<details>
<summary><strong>Shuttle 回放演示</strong> · 两天前，预发布环境的超时时间设了多久？</summary>

在 Shuttle 里选中两天前的日期，搜索 `timeout`。拖动时间线，从 `local.toml` 回到 `staging.toml`，对照原画面和右侧 OCR 文本，确认 `timeout_ms = 15000`，也就是 15 秒。

![在 Shuttle 中按日期搜索 timeout，拖动时间线回看 staging.toml，核对预发布环境的 15 秒超时配置](./assets/demo-shuttle-search.gif)

</details>

### 隐私与授权管理（`capy privacy`）

运行 `capy privacy` 查看当前状态。底部的 **Optional actions** 列出可单独执行的操作，**Read-only commands** 只查看信息或预览清理范围。

- **AI 查询**。用 `capy privacy pause` 暂停，`capy privacy resume` 恢复。采集状态保持不变。
- **本地采集**。用 `capy stop` 停止，`capy start` 启动。已有历史和 AI 查询权限保持不变。

![在采集已停止的情况下暂停 AI 查询，页面分别列出恢复查询和启动采集的命令](./assets/demo-privacy.png)

---

<details>
<summary>支持的 MCP 客户端（30+）与 MCP 工具一览</summary>

**内置一键接入**（在 `capy` 主页选择 **Agent access** 勾选；其他本地 stdio 客户端运行 `capy agents --snippet`）：
- **编辑器与扩展**：Cursor、Windsurf、Antigravity、VS Code、VS Code Insiders、Cline / Roo Code、Continue IDE、Zed、JetBrains AI、JetBrains Junie、Amazon Q、Augment Code、Kiro IDE & CLI、Kilo Code
- **命令行与桌面助手**：Claude Code、Claude Desktop、Codex、Gemini CLI、GitHub Copilot CLI、OpenCode、Factory Droid、Cline CLI、Mistral Vibe、Warp、LM Studio、OpenClaw、Hermes Agent、Goose
- **其他开发工具**：Qwen Code、Kimi Code CLI、Qoder、CodeBuddy IDE、iFlow CLI、TRAE / TRAE CN / TRAE SOLO / TRAE SOLO CN

**只读 MCP 工具**

| 工具 | 用途 |
| --- | --- |
| `resume_context` | 默认找回最近的工作。可指定应用或主题，也可用 `target_kind` 找方案、报错、文章或工作群消息 |
| `query_sessions` | 按关键词、应用或时间检索会话，省略关键词可浏览时间线 |
| `read_session` | 按 ID 读取会话原文、时间线或指定帧，支持分页和批量读取（每次最多 5 个会话） |

</details>

<details>
<summary>升级与卸载</summary>

**升级**
- 通过 Homebrew 安装：`brew upgrade capy`
- 通过安装脚本或离线包安装：`capy upgrade`

**卸载**

1. 运行 `capy uninstall --dry-run` 预览变更。运行 `capy uninstall` 停止采集、断开客户端并保留历史。如需同时**永久删除历史、配置和钥匙串密钥**，改用 `capy uninstall --purge`。
2. 若通过 Homebrew 安装，运行 `brew uninstall capy`。若通过脚本或离线包安装，核对卸载提示中的路径，再按提示移除程序文件。默认安装目录为 `~/.local/bin`，请保留该目录中的其他工具。
3. 若安装过 Agent Skill，手动移除客户端 Skills 目录下的 `capy` 文件夹。可在 macOS「隐私与安全性」中撤销授予 Capy 的权限。

</details>

<details>
<summary>常见问题（FAQ）</summary>

- **接入 AI 后，我的屏幕内容会全部发给大模型吗？**<br>
  Capy 在本机采集、识别和索引内容，接入客户端不会自动上传全部历史。已接入的助手可以主动查询，安装 Agent Skill 后，即使没提到 Capy，也可能触发检索。返回内容可包括完整会话文本，客户端可能将其转发给模型服务商。截图默认不分享。运行 `capy privacy pause` 可阻止后续 MCP 查询，本地采集仍会继续。
- **升级后 macOS「屏幕录制」或「辅助功能」权限不生效怎么办？**<br>
  macOS 在程序更新后偶尔需要重新确认授权。前往「系统设置 → 隐私与安全性 → 屏幕录制 / 辅助功能」，取消勾选并重新勾选对应条目，再运行 `capy stop && capy start` 重启后台守护进程。
- **不想保存截图、只保留文字怎么办？**<br>
  运行 `capy mode balanced` 切换为纯文本模式（停止保存新截图）；也可通过配置调整截图保留天数与 `max_storage_gb` 媒体空间上限。
- **后台开着会很耗电或写爆 SSD 吗？**<br>
  Capy 会跳过静止画面，在工作时段外、锁屏或空闲时自动暂停采集与 OCR。CPU 占用随画面变化频率而异。[待机基准测试](./docs/security-and-performance.zh-CN.md)只测量了非工作时段暂停采集和 OCR 时的资源占用。

  开启截图后，存储占用可按 **300 MiB** 粗估，其中数据库约 **30 MiB**，截图约 **270 MiB**。实际占用取决于记录数量和截图保留时长。要减少写入，可运行 `capy mode balanced` 停止保存新截图。Full 模式默认保留最近 7 天的截图。
- **和 Screenpipe、Rewind 等工具有什么区别？**<br>
  Capy 在 Mac 本地运行，无需云端服务，不录音频和视频。[v0.4.8 安装包](https://github.com/tajpure/Capy/releases/tag/v0.4.8)约 **9.7 MB**。Capy 通过只读 MCP 接口让 Claude Code、Codex、Cursor 等编程助手查询前台窗口的文字记录，也支持用 Shuttle 回看本地画面。
- **支持 Intel Mac 吗？**<br>
  目前仅支持 Apple Silicon（M 系列）芯片且系统为 macOS 14 及以上的 Mac。

</details>

## 反馈与贡献

在 [GitHub Issues](https://github.com/tajpure/capy/issues) 提交问题或建议。报告问题时请附上 macOS 版本、`capy --version` 输出、复现步骤和预期结果。分享截图或日志前，请移除私人聊天、密钥和敏感路径。

欢迎提交 [Pull Request](https://github.com/tajpure/capy/pulls)。请说明改动和验证方式。修改 Rust 代码后可运行 `cargo fmt --all -- --check` 和 `cargo test --locked`，原生界面的检查命令见 [CI 配置](./.github/workflows/ci.yml)。

[安全与性能](./docs/security-and-performance.zh-CN.md) · [Agent Skill](./skills/capy/SKILL.md) · [GPL-3.0-only](./LICENSE)
