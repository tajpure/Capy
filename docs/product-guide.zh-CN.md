# Capy 产品说明

[返回首页](../README.zh-CN.md) · [English](./product-guide.md) · [离线上手指南](./quick-start.zh-CN.md)

[安装与升级](#安装与升级) · [首次使用](#首次使用) · [找回工作](#找回工作) · [隐私与授权](#隐私与授权) · [采集设置](#采集设置) · [Shuttle 阅读器](#shuttle-阅读器) · [MCP 接口](#mcp-接口) · [备份与清理](#备份与清理) · [排查问题](#排查问题)

## 安装与升级

适用于 Apple Silicon Mac，macOS 14 或更高版本。按手头的安装材料选择一种方式。

- **离线安装包**。解压后打开 `Capy/Install.command`。默认安装到 `~/.local/bin`。如果终端找不到命令，可以运行 `~/.local/bin/capy`，或将此目录加入 `PATH`。
- **本地发布包**。将压缩包与对应的 `.sha256` 校验文件放在一起，在仓库根目录运行 `sh scripts/install.sh --offline ./capy.tar.gz`，替换为实际文件名。要安装后进入引导，在 `--offline` 前加 `--setup`。可用 `CAPY_INSTALL_DIR` 指定安装目录。
- **从源码构建**。准备 Rust stable、Xcode 命令行工具和 macOS 14 或更高版本的 SDK。在仓库根目录执行下面的命令。最后一步需要 Python 3，只使用 CLI 时可以跳过。

```sh
cargo build --release --locked --bins
export PATH="$PWD/target/release:$PATH"
bash macos-shuttle/build_shuttle.sh
```

当对应版本已发布时，也可选用 `brew install tajpure/tap/capy`、`npm install -g capy-cli` 或下方安装脚本。脚本支持用 `CAPY_VERSION` 指定版本。

```sh
curl -fsSL https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh | sh
```

**升级前**先用旧版 `capy stop` 停止采集。若由其他服务管理器启动，请通过原管理器停止。替换程序后运行 `capy privacy` 核对原有策略，再运行 `capy start`。路径变化时重新授权客户端并重启它。

## 首次使用

1. 运行 `capy setup --preview` 预览设置。新安装默认使用 Full 模式，截图在本地保留 7 天，文字默认不过期。若只想保存文字，可在启动采集前运行 `capy mode balanced`。旧安装沿用原有策略。若只想采集指定应用，先设置[允许列表](#限制采集范围)。
2. 运行 `capy setup`，确认是否启动采集。Vision OCR 需要 macOS 屏幕录制权限，即使不保存图片也需要。辅助功能权限用于读取支持的应用文本，也有助于识别窗口和网址。
3. 用空格勾选允许查询的助手，回车确认。可以不选，仅在本地使用。重启选中的客户端并打开新对话。

在交互式终端直接运行 `capy` 打开主页。选择 Resume，输入应用名或任务关键词。完整应用名和包标识符优先按来源匹配。输入 `@wechat` 限定微信，输入 `?wechat` 按主题查找。用方向键选择、回车确认、Esc 返回。随时可重新运行 `capy setup`。

## 找回工作

在 Claude 中查看任务，再切到终端运行测试。等内容保存后，在已授权的 Codex 新对话中说「用 Capy 接着 Claude 刚才的任务做，先核对文件名和最后一次失败的测试」。

| 目的 | 示例 |
| --- | --- |
| 查看微信最近保存的活动 | `capy resume wechat` 或 `capy resume 微信` |
| 查找其他窗口里提到 WeChat 的任务 | `capy resume --topic wechat` |
| 接着某个助手的任务做 | `capy resume --from Claude` |
| 限定来源、主题和时间范围 | `capy resume --from "Claude Code" shipping.js --window 10m --lookback-days 14` |
| 只知道文件名或项目名 | `capy resume shipping.js` |
| 按关键词搜索文字 | `capy search "shipping.js" --last 7d --app Terminal --limit 20 --json` |
| 按本地日期浏览，按会话编号读原文 | `capy timeline --date 2026-12-13`，再运行 `capy read 42`，换成实际日期和编号 |

结果标明匹配的是应用、正文、标题、网址还是上下文。终端会高亮命中的词，按会话编号运行 `capy read 42` 可查看全文。

按应用接续时，终端会根据已保存的文字坐标区分侧栏和正文。同一窗口内的不同标题会分别预览，每个标题取最近可读的画面。没有坐标或分栏不明确时，显示去掉连续重复行的原文摘录。这些是屏幕文字，可能包含识别错误。用 `capy read <编号>` 查看原记录，`--json` 和 MCP 仍返回原来的数据。

接续默认回看 14 天，关联前后 10 分钟的线索。按应用接续且未指定时间窗口时，同一项目还可向前追溯最多 30 分钟。

首页的 **Search** 会搜索全部已保存的历史，最多显示 100 条结果。命令行 `capy search` 默认查最近 7 天，最多返回 20 条。用 `--last all` 查全部历史，`--app` 可填应用名或包标识符。

按应用接续时，如果项目归属不明，且请求后同名文件的终端记录给出相反结果，Capy 会保留双方编号并提示核对，不选取其中一条作为结论。运行 `capy read <编号>` 查看原文。CLI JSON 的 `conflicts` 列出文件名和候选编号。MCP 还会返回 `structuredContent.status = "ambiguous"`、`requires_confirmation = true` 和空的 `recommended_session`。确认项目之前，请勿据此判断测试是否通过。

Capy 只能查到已保存的内容。浏览器中的助手依赖可识别的网址，终端中的助手依赖窗口标题。找不到来源时改用文件名搜索。OCR 和跨窗口关联都可能出错，执行操作前请核对当前文件、原文和测试结果。

## 隐私与授权

运行 `capy`，在首页选择 **Agent access** 助手列表。用空格切换授权，按回车保存，按 Esc 放弃更改。

完成初始化后，打开 **Privacy**，按 P 暂停 AI 查询、R 恢复查询，或按 I 查看本地记录数量、占用空间和采集规则。暂停查询不会停止屏幕采集或删除历史。

历史数据库使用 SQLCipher 加密，密钥默认保存在 macOS 钥匙串中。保存的截图也在本地加密。**授权的客户端可能将查询结果发送给模型服务商。** 暂停访问、撤销授权或删除记录都无法收回已发送的内容。

**MCP 服务由 `capyd` 提供。** 启动 `capyd`（如 `capy start`）时即获取本地数据库与钥匙串访问权限，后续 AI 客户端通过 `capyd mcp` 直接复用同一二进制权限，无需额外解锁。升级或更换二进制后，重启 `capyd` 与对应客户端即可。客户端自己的工具审批设置保持不变。

| 你想做什么 | 命令与影响 |
| --- | --- |
| 查看实际策略 | `capy privacy --json` 查看保留期限、过滤规则和 MCP 状态。`capy privacy inventory` 统计记录范围和媒体占用，不展示正文 |
| 查看已配置的客户端 | `capy agents --json` 显示检测结果和配置状态，无法据此判断谁读过历史 |
| 更新授权 | 运行 `capy` 在首页选择 **Agent access** 统一勾选或取消助手配置，更改后重启对应客户端 |
| 临时禁止 AI 查询 | `capy privacy pause` 拒绝使用当前版本和同一数据目录的 MCP 服务后续查询，本地采集继续。`capy privacy resume` 恢复查询 |
| 停止采集 | `capy stop` 保存当前片段并停止后台进程，历史仍可查询。用 `capy start` 恢复采集。若 Capy 已在运行，命令会显示当前进程号并正常退出。 |

### 支持的 MCP 客户端

Agent access 优先显示已配置、已检测到的客户端。按 ↑/↓ 移动，按 Page Up/Down 翻页。按 **a** 批量切换已检测到的客户端，未检测到的仍可用空格单独勾选。Capy 根据本地文件和应用判断安装情况，不会主动测试连接。使用自定义配置目录时，保存前请用 `capy agents` 核对 macOS 用户配置路径。

| 类别 | 内置配置 |
| --- | --- |
| 编辑器和扩展 | Cursor、Windsurf、Antigravity、VS Code、VS Code Insiders、VS Code 下的 Cline 和 Roo Code、Continue IDE、Zed、JetBrains AI、JetBrains Junie、Amazon Q、Augment Code、Kiro IDE 与 CLI、Kilo Code |
| 命令行和桌面助手 | Claude Code、Claude Desktop、Codex、Gemini CLI、GitHub Copilot CLI、OpenCode、Factory Droid、Cline CLI、Mistral Vibe、Warp、LM Studio、OpenClaw、Hermes Agent、Goose |
| 其他开发工具 | Qwen Code、Kimi Code CLI、Qoder、CodeBuddy IDE、iFlow CLI、TRAE、TRAE CN、TRAE SOLO、TRAE SOLO CN |

使用 [VS Code 的 Copilot 模式](https://code.visualstudio.com/docs/agents/reference/mcp-configuration) 时，选择 **GitHub Copilot CLI** 即可写入 Copilot 共享用户配置。**VS Code** 和 **VS Code Insiders** 两项分别对应编辑器自己的 `mcp.json`。[Kiro IDE 和 CLI](https://kiro.dev/docs/mcp/configuration/) 共用一项配置。

**其他客户端**可运行 `capy agents --snippet`，只打印本地 stdio 配置，不写文件。将 `capy` 条目合并到客户端的 `mcpServers` 中，或在客户端的 MCP 设置里分别填入命令和参数。手动接入的客户端也要在原处移除。只接受远程 URL 的客户端无法直接启动此本地服务。重启客户端后可在工具列表中检查是否出现 `resume_context`。

### 限制采集范围

允许列表为空时，排除规则之外的应用均可能被采集。设置非空列表后，仅采集其中允许且未被排除的应用。敏感窗口过滤可能遗漏内容，处理机密资料前可用 `capy stop` 停止采集。

| 范围 | 查看和修改 |
| --- | --- |
| 指定应用 | `capy config allow list`、`capy config allow add Cursor Terminal`、`capy config allow remove Terminal`。`capy config allow clear` 清空列表，会放宽范围 |
| 排除应用、标题或网址 | `capy config deny list`、`capy config deny add --kind title '*机密*'`、`capy config deny remove --kind title '*机密*'` |
| 管理排除规则 | `capy config deny clear` 清空规则，`capy config deny reset` 恢复默认规则。不指定 `--kind` 时，这两个操作会影响所有类别 |

`--kind` 可选 `app`（添加或移除规则时的默认值）、`title`、`url`。应用名、包标识符和标题支持 `*`、`?`，网址按关键词匹配。用 `capy config set` 批量设置时，`--allow-apps-json`、`--deny-apps-json`、`--deny-titles-json`、`--deny-urls-json` 会用传入的 JSON 字符串数组**替换**对应列表。

多个 Capy 命令同时增删规则时，会依次读取最新配置再保存。交互菜单或编辑器打开期间，若其他命令已经改过配置，保存会提示冲突。重新打开后核对变更，再应用自己的修改。

## 采集设置

运行 `capy mode`，或在 `capy config` 中选择 **Capture Mode**。按 ↑/↓ 选择模式，回车应用，Esc 取消。运行 `capy mode --json` 只查看当前策略。快捷切换至 Full 时，已有的正数截图保留期不变，原来为 0 天时改为 7 天。MCP 分享设置保持不变。

运行 `capy config show --json` 查看配置，或用 `capy config edit` 调用 `$VISUAL` 或 `$EDITOR` 编辑。配置通过校验后，运行中的采集器可加载更改。`config.toml` 顶层的 `capture_mode` 可设为 `"full"`（完整，新安装默认）、`"balanced"`（平衡）或 `"lite"`（轻量）。缺少该字段的旧配置继续使用 `"legacy"`。

| 模式 | 适用场景 | 命令 |
| --- | --- | --- |
| Lite | 仅尝试通过辅助功能读取前台 TextEdit 可见文字，跳过其他应用，不回退到截图 | `capy mode lite` |
| Balanced | 优先读取 TextEdit 文字，其他允许的窗口可用 Vision OCR，不保存新截图 | `capy mode balanced` |
| Full | 在 Shuttle 回放画面，需要图片有效保留天数大于零 | `capy mode full` |
| Legacy | 使用原有 OCR 流程，是否保存图片取决于保留设置 | `capy config set --mode legacy` |

切换到 Balanced 或 Lite 会保留旧图片原有清理期限。**缩短保留期限可能删除已有媒体。** 在非 Full 模式下，将 `--retention-days` 设为 `0` 前，先检查并移除单独设置的正数 `image_days`。

### 按应用解析画面

Capy 在隐私检查通过后复用本次 Vision OCR 的文字和坐标。Full 和使用 OCR 的 Balanced 都可提取线索，Lite 不会为此截图。规则只作用于新采集的记录，不改写旧记录。切换项目或会话标签时，即使窗口标题相同，也会分段保存。

| 规则 | 内置应用示例 | 使用的线索 |
| --- | --- | --- |
| `assistant` | Codex、Claude、ChatGPT | 主区域顶部的明确标签，如 `Project: capy`、`工作区：商城`。忽略侧栏和下方正文中的同类标签 |
| `editor` | Cursor、VS Code | 窗口顶部的工作区标签或 `main.rs — capy — Cursor` 等标题。已有 Git 或窗口项目标识优先 |
| `terminal` | 终端、iTerm2、Warp、Ghostty | 左下角的目录提示符、滚到左上方的明确测试命令、pytest 的 `rootdir:` 和 Vitest 启动行。只取目录末段，不访问识别出的路径 |
| `browser` | Safari、Chrome、Arc 等 | 依据实际网址识别 GitHub 的所有者与仓库。仅在 HTTPS 的 ChatGPT、Claude 站点读取页面上部的明确项目标签 |
| `chat` | 微信、钉钉、飞书、Slack | 窗口标题为空或仅为应用名时，按分栏位置找当前群或频道，如“商城研发群”或 `#release`。不会把消息内容当成项目名，也不会据此放宽聊天关联限制 |

通过 `capy config edit` 在配置文件中添加以下表，可按应用覆盖规则。键须与应用名或包标识符完全一致，优先使用包标识符。

```toml
[anchors.ocr_profiles]
"com.apple.Terminal" = "terminal"
"My Code Editor" = "editor"
"Slack" = "off"
```

`off` 仅停用该应用的专用 OCR 解析。要禁止采集，请使用应用排除规则。

#### 微信和钉钉的分栏解析

在 `~/.config/capy/config.toml` 中修改已有表，缺少的表可直接添加。未设置的字段沿用各应用默认值。可用 `capy config show --json` 查看生效规则。

```toml
[anchors.wechat]
enabled = true
apps = ["com.tencent.xinWeChat", "微信", "WeChat"]
sidebar_labels = ["搜索", "Search"]
header_x = [0.18, 0.58]
header_max_y = 0.12
body_right = 1.0
ignore_lines = []

[anchors.dingtalk]
enabled = true
apps = ["com.alibaba.DingTalkMac", "com.alibaba.DingTalk", "com.laiwang.DingTalk", "钉钉", "DingTalk"]
sidebar_labels = ["搜索", "Search", "消息", "Messages"]
header_x = [0.18, 0.58]
header_max_y = 0.12
body_right = 1.0
ignore_lines = ["已读", "未读", "全部已读"]
```

- `apps` 精确匹配包标识符或应用名，忽略英文大小写。包标识符优先。`[anchors.ocr_profiles]` 中的 `off` 优先于分栏开关。
- 坐标以窗口左上角为原点，宽、高分别为 1。`header_x` 是标题起点的横向范围，`header_max_y` 是标题和侧栏控件的纵向上限。实际分界跟随标题位置。若钉钉右侧详情栏占窗口的 20%，可将 `body_right` 设为 `0.8`。关闭详情栏后应恢复为 `1.0`，以免漏掉右侧消息。
- `sidebar_labels` 匹配左上角控件的文字前缀。`ignore_lines` 只过滤整行匹配的文字。若要保留单独回复的“已读”，设置 `ignore_lines = []`。
- 能确认侧栏、标题和正文时，新增会话只索引当前标题和正文。分栏不明确时保留常规 OCR 结果。群人数变化不影响标题。原始帧及截图按采集模式和保留策略保存，仍可能包含侧栏。分栏规则不能用作隐私屏蔽。
- 不改写历史索引。MCP 的 `view=session` 也会尝试清理最多 12 帧、坐标完整且 OCR 文本合计不超过 512 KiB 的旧会话。可用 `view=raw` 查看入库原文，或用 `view=frame` 核对保留的整帧文字。

#### 其他应用的识别线索

深色高对比度画面在精确识别前会转换为浅底灰度图，原截图不变。按应用接续时，如果来源和终端的 OCR 项目标签一致，终端测试结果里的 `•` 可能被识别为文件扩展名前的点。此时仅在摘录中采用来源明确写出的文件名。可用 `capy read <编号>` 核对保存的原文。

运行 `capy resume --from Claude --json` 可检查 `context_anchor`。例如 `ocr-project:capy` 表示从画面推断的名称。不同名称可排除候选，名称相同仍需文件或任务等证据。同名目录、子目录、不同分支和 OCR 误读仍可能影响匹配。无法识别或同一画面出现多个不同项目标签时，保留原有应用、网址等信息。

### 调整采集频率和时段

以下各项接在 `capy config set` 后，按需使用。锁屏、超出时段、无法确认窗口或窗口受遮挡时，采集器可能跳过采样。

采集器会忽略系统鼠标指针。窗口边缘被已核实的菜单栏或 Dock 遮住时，截图只保留能确认可见的矩形区域。如果剩余区域仍然跨屏、被其他窗口遮挡或无法准确裁剪，Capy 会跳过这次采样。轻量模式不裁剪辅助功能文本。

切换桌面、全屏翻页或首次未识别到文字时，Capy 会提前重试一次。连续更新的普通文字按配置间隔采样，持续的全屏大幅变化才会触发降频。菜单栏显示「未识别到文字」时，静止的空白画面会在约 30 秒后再次尝试识别。两次采样之间短暂出现的内容仍可能漏掉。

| 选项示例 | 作用 |
| --- | --- |
| `--schedule on --start 09:00 --end 18:30 --weekdays-only true` | 仅工作日指定时段采集，支持跨夜。`--schedule off` 关闭时段限制 |
| `--capture-interval-ms 3000 --idle-threshold-secs 180` | 周期采样间隔至少 2000 毫秒。空闲达到阈值后保存当前片段并暂停 OCR |
| `--ocr-level accurate` | 涉及中文时选 accurate。仅英文可试 fast |
| `--min-frame-diff-ratio 0.025 --fullscreen-video-diff-ratio 0.60` | 跳过变化很小的画面和全屏高动态画面。两个阈值范围均为 0 到 1 |
| `--event-capture on --checkpoint-secs 5` | 合并应用和辅助功能事件，保留周期采样。待保存文字按指定间隔提交，范围为 1 到 300 秒，0 使用原有缓冲策略 |
| `--capture-diagnostics on` | 在 `capy status --json` 的 `capture_metrics` 查看本地汇总耗时。事件采集与诊断默认关闭 |

### 文件与保留策略

配置默认位于 `~/.config/capy/config.toml`，数据位于 `~/.local/share/capy`，数据库为 `capy.db`。全局参数 `--config`、`--data-dir` 优先于环境变量 `CAPY_CONFIG_PATH`、`CAPY_DATA_DIR`。自定义路径时请让 CLI、采集器和 MCP 使用同一套路径。

- `retention_days` 控制媒体保留天数。`[retention]` 下的 `image_days` 未填写时继承它，`0` 表示不保留截图。`text_days = 0` 表示文字不过期。
- `[retention]` 下的 `max_storage_gb` 只限制媒体占用，`log_days` 控制轮转日志清理，设为 `0` 关闭相应限制。
- `[work_schedule]` 设置 `enabled`、`start_time`、`end_time` 和 `weekdays_only`。`[search]` 下的 `synonym_groups` 定义同义词，`[anchors]` 的 `ide_apps`、`meeting_apps`、`im_apps` 定义应用分组。
- 可在配置目录的 `locales/*.toml` 中追加 `deny_apps`、`deny_window_titles`、`deny_url_keywords`、应用分组和同义词。参见[中文示例](../assets/locales/zh-CN.toml)。

## 采集菜单栏

启动 `capyd` 后，点击菜单栏的水豚图标即可管理采集服务。菜单首行显示服务状态，展开可查看当前采集状态、休眠原因和最近保存时间。服务运行时，采集可能因闲置、隐私过滤或暂时没有可采集的窗口而休眠。

水豚露出双爪表示启动中，头顶小橘子表示运行中，闭眼实心表示休眠中，闭眼轮廓表示已停止。出现感叹号时，展开首行查看异常原因。

用 `capy start` 或菜单栏开始、重启采集时，缺少屏幕录制权限的采集器会向 macOS 请求一次授权。轻量模式不申请录屏权限。若权限持续缺失，菜单栏会提醒一次。点击 **打开屏幕录制设置**，为系统提示的应用授权。Capy 会自动重试。如果 macOS 要求重新打开应用，请按系统提示操作，再重启采集。

- **停止采集** 保留菜单栏图标，点击 **开始采集** 可恢复。
- **重启采集** 先停止再启动采集，服务已停止时不可用。
- **退出** 停止采集并关闭菜单栏图标。运行 `capy start` 可重新启动。

菜单栏组件独立于 Shuttle。无图形界面的环境可以设置 `CAPY_NO_MENU_BAR=1` 禁止自动启动菜单栏。

## Shuttle 阅读器

运行 `capy shuttle`，按日期、应用或关键词找到记录。窗口默认不置顶，点击右上角的图钉可切换置顶状态。右侧面板有两种阅读范围。

| 阅读范围 | 什么时候用 |
| --- | --- |
| **当前画面** | 拖动时间轴或逐帧回放后，查看当前屏幕的文字。Shuttle 按识别框坐标整理行和段落，尝试分开侧栏与正文 |
| **整段记录** | 搜索或从记录列表跳转后，连续阅读整段会话。标题、正文、列表和代码分块显示。当前画面没有可用的识别文字时，自动显示整段记录 |

点列表按钮，在正文下方展开记录列表，按时间切换记录。点 **··· → 查看会话原文** 核对已保存的文字，点 **返回排版视图** 继续阅读。原文入库时可能已去重。

搜索词会在排版视图中高亮。右键复制段落，顶部复制按钮复制当前视图文字。查看整段记录或会话原文时，点星光图标可一起复制原文和来源。排版不会改写历史。多栏、缩进和数字请对照原文或画面核实。

用左右键逐帧移动，按住 Shift 跳转会话，空格播放或暂停。可选 0.5×、1×、2×、4×。⌘R 刷新，⌘+、⌘−、⌘0 调整或重置缩放。Esc 退出缩放或关闭窗口，⌘Q 退出阅读器。

[查看 OCR 阅读效果对比](./shuttle-ocr-reading.png)

## MCP 接口

可通过 `capy grant` 配置客户端。手动接入时，使用 `capy` 的绝对路径作为可执行文件，参数为 `["mcp"]`。`capy mcp` 通过标准输入输出通信。工具只查询已保存的记录，当前片段可能尚未写入。

| 工具 | 参数和用途 |
| --- | --- |
| `resume_context` | `source_app` 和 `topic` 至少给一个。可指定 `lookback_days` 和 `window_minutes`，默认同 CLI 接续 |
| `search_memory` | 必填 `query`，支持中文短词。可选 `app_name`、`time_range`、`limit`。默认查最近 7 天，返回 10 条摘要，最多 30 条 |
| `get_timeline_overview` | `date` 默认为本地今天。传 `view: "timeline"` 可获取未合并的逐会话时间线 |
| `read_session_detail` | 必填 `session_id`。省略 `view` 时返回兼容旧客户端的原文报告。指定视图时见下表 |

例如，先通过搜索取得会话编号，再将以下参数传给 `read_session_detail`。把 `42` 替换为实际编号。

```json
{"session_id": 42, "view": "session"}
```

| `view` | 返回内容 |
| --- | --- |
| `session` | 排版后的 `blocks`。每块包含 `text` 和 `style`，类型为 `heading`、`prose`、`list` 或 `code` |
| `raw` | 已保存的会话原文 `text`，保留入库后的形式 |
| `timeline` | `frames` 列出帧编号、时间和 `has_ocr_boxes`，不附正文或图片 |
| `frame` | 可传 `frame_id`，默认选最近一帧有识别框的画面。可能包含会话去重时省略的界面文字。缺少识别框时改用 `session` |

指定视图时，优先读 `structuredContent`。兼容客户端可解析 `content[0].text` 中的同一份 JSON，取一份即可。按帧查看时，先从 `timeline` 选择 `has_ocr_boxes` 为真的帧，再将它的 `frame_id` 传给 `frame` 视图。

**MCP 默认不分享图片。** 仅当已保存截图、本地允许且本次请求明确传入 `include_screenshots: true` 时，详情工具才可附图。`frame` 仅附该帧，`timeline` 始终不附图。

```sh
capy config set --mcp-screenshots on --mcp-max-screenshots 3 --mcp-screenshot-max-dim 1280 --mcp-screenshot-quality 75
```

图片上限为 0 到 10 张，最大边长设为 0 保留原尺寸，JPEG 质量范围为 10 到 100。用 `capy config set --mcp-screenshots off` 关闭分享。

## 备份与清理

### 备份和恢复

```sh
capy backup --output ./history.capybak
capy backup --verify ./history.capybak
capy import ./history.capybak --dry-run
```

完整备份包含会话、媒体、主题和配置，不包含数据库密钥。默认加密，也可显式指定 `--encrypt`。按提示输入密码，或通过 `CAPY_BACKUP_PASSWORD` 提供。请妥善保管密码。`--plaintext` 会生成未加密的归档，其中可能包含解密后的截图。

预览后运行 `capy restore ./history.capybak --merge` 执行恢复。`capy restore` 是 `capy import` 的别名，默认合并并去重。`--allow-duplicates` 允许重复，`--skip-images` 跳过图片。仅完整备份支持 `--restore-config`，它会覆盖当前配置，包括隐私设置。

将已验证的完整备份恢复到没有会话的库时，默认保留原会话编号，便于继续使用旧引用。向已有会话的库合并、允许重复或导入普通 JSONL 时，请通过搜索核对目标编号。

在 `[backup]` 中配置绝对路径 `directory` 和 `interval_hours` 可以定期备份。间隔为 0 时关闭。需在采集器的运行环境提供 `CAPY_BACKUP_PASSWORD`。

### 导出与删除

- `capy export --format json --output ./history.json` 导出文字。`json`、`jsonl` 和相应导出目录可再次导入。`markdown` 适合阅读。`--with-images` 会额外导出解密后的图片，请保护导出目录。
- 可按 `--date`、`--since`、`--until`（不含结束时间）、`--last`、`--app`、`--query` 筛选导出内容。
- **先预览删除范围**。例如 `capy clean --older-than 30d --dry-run`。也可用 `--before`、`--date`、`--last`、`--app`、`--query` 或 `--id 12,15` 筛选。`--media-only` 仅清媒体，`--all` 清全部历史。确认范围后才去掉 `--dry-run`，非交互执行需 `--yes`。
- **`capy burn --last 15m` 无需确认就会删除记录。** 它按会话结束时间匹配并删除对应会话和媒体。删除不会清除已有备份或保证物理擦除。

## 排查问题

| 现象 | 检查步骤 |
| --- | --- |
| 没有新记录 | `capy status` 检查采集状态与权限。用 `capy start --request-permissions` 请求录屏权限。检查时段、过滤规则和模式。需要查看前台输出时先停止后台进程，再运行 `capy start --foreground` |
| 已连接的助手查不到内容 | 先用 `capy search` 检查已保存记录，再查看 `capy privacy`、`capy agents` 和客户端中配置的程序路径。切换窗口或停止采集可让当前片段保存 |
| 只有文字，没有画面 | 检查采集模式和图片保留天数。开启图片保存只影响后续画面，无法补回过去的截图 |
| 资源使用偏高 | 查看 `capy status --json`，开启采集诊断，按需限制应用和时段或延长采样间隔 |

进一步阅读 [采集测试与回退](./capture-results.zh-CN.md) · [接续质量评估](./handoff-quality.zh-CN.md) · [压力测试记录](./stress-after-2026-12-13.zh-CN.md)
