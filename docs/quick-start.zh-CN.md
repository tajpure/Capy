# Capy 上手指南

适用于 Apple Silicon Mac，macOS 14 或更高版本。将离线安装包解压，打开 `Capy/Install.command`。程序装在 `~/.local/bin`，已有同名程序时会询问是否替换。安装不会修改 shell 配置。如果终端找不到 `capy`，可以直接运行 `~/.local/bin/capy`。

## 开始使用

运行 `capy setup`。全新安装可以先选模式，再选择沿用过滤规则或只记录指定应用。空选会取消设置。确认启动后，根据提示授予屏幕录制和辅助功能权限。只想预览时用 `capy setup --preview`。已有安装沿用原配置。无法确认目标窗口时，采集器会跳过该窗口。

Full 默认在本地保留 7 天截图。Balanced 仍需屏幕录制权限，但不保存新截图。文字默认不按天过期，14 天后的长文本可能被压缩。通过 `capy privacy --json` 核对实际设置。允许微信或整个浏览器可能记录私人内容。使用 `capy config allow` 可调整采集范围。

按空格勾选允许查询的客户端，回车确认。没有选择客户端时可仅在本地使用。保留完成页直到测试码保存成功，然后重启客户端，在新对话中问「用 Capy 查一下，刚才安装完成页上 CapyCheck 后面的数字是什么？」若终端不在允许范围内，可在已允许的应用里输入整行测试码。Lite 请使用「文本编辑」。不想测试可以按 Esc。

`capy agents` 中的 `verified` 只说明工具调用成功。向导显示「Test record returned」时，核对助手是否回答了相同的数字。若查不到，请检查 `capy status` 和 `capy doctor`。`capy audit --details --limit 5` 可以核对最近返回的会话 ID、来源应用、内容类型和附图数量。旧日志可能缺少这些字段。审计无法证明模型最终采用了哪些内容。

运行 `capy mode` 可以快速选择 Full、Balanced 或 Lite，按回车应用，按 Esc 取消。也可以在向导前运行 `capy mode lite`，仅通过辅助功能尝试读取 TextEdit 可见文本，不采集其他应用，也不回退截图。开发者跨应用接续可试用 `capy config set --mode balanced --event-capture on`。切换至 Lite 或 Balanced 不改变旧图片的清理期限。运行 `capy mode full` 恢复截图回放，原截图保留期为 0 天时将设为 7 天。

## 在新对话中继续

在 Claude 里处理任务，等内容显示几秒后切换窗口。在已经授权的 Codex 里说「用 Capy 接着 Claude 刚才的任务做，先核对当前文件和测试结果」。

也可以在终端查看上一次工作，或加上文件名缩小范围。

```sh
capy resume --from Claude
capy resume --from "Claude Code" shipping.js
```

Capy 根据已保存的屏幕文字、应用、网址和窗口标题查找线索。它无法读取未显示的对话或模型内部状态。浏览器需要可识别的网址，终端运行的 Claude Code 需要可识别的标题。识别不到时可以改用 `capy resume shipping.js`。关联结果可能有误，请先核对来源再执行操作。

## 在 Shuttle 中阅读识别结果

运行 `capy shuttle`。拖动时间轴或逐帧回放后，右侧的 **当前画面** 会按识别框位置整理这一屏的文字。搜索或选择列表中的记录后，默认显示 **整段记录**。没有可用的画面文字时，也会自动显示整段记录。

点列表按钮在正文下方展开记录列表，边读边切换。点 **··· → 查看会话原文** 核对已保存的文字，点 **返回排版视图** 继续阅读。

搜索词会在排版视图里高亮。右键可复制一个段落，顶部复制按钮复制当前视图文字。查看整段记录或会话原文时，点星光图标可复制原文和来源。栏位、换行和代码缩进不一定能还原，关键数值请对照原文或画面。排版不改变历史记录或 MCP 返回值。

## 控制记录和分享

运行 `capy` 后，在首页选择 **Agent access**。用空格勾选助手，按回车保存。完成初始化后，可在 **Privacy** 中按 P 暂停 AI 查询，按 R 恢复，按 I 查看本地保存了多少数据。

| 命令 | 效果 |
| --- | --- |
| `capy privacy` | 查看保存时长、过滤规则数量、已识别的客户端配置和 MCP 状态 |
| `capy privacy inventory` | 只读统计记录数量、日期范围和媒体占用，不显示正文 |
| `capy privacy pause` | 让使用本版本和同一数据目录的 MCP 服务拒绝后续查询，本地采集继续 |
| `capy privacy resume` | 恢复 MCP 查询 |
| `capy stop` | 保存当前片段并停止后台采集，已有历史仍可查询 |
| `capy` | 在 Agent access 中取消勾选 Codex，保存并重启客户端 |
| `capy clean --last 15m --dry-run` | 预览要删除的记录，确认范围后去掉 `--dry-run` 执行 |

客户端配置列表不代表读取日志。授权的客户端可以将查询结果发送给模型服务商，暂停或删除本地记录无法撤回此前已发送的内容。MCP 默认只返回文字。要附带图片，本地必须开启 `capy config set --mcp-screenshots on`，并且客户端单次请求明确传入 `include_screenshots: true`。本地未保存图片时无图可发。
