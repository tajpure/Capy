# Capy CLI 用户认可度评估

2026-12-13 · 评估对象为本地开发版，基于 `8c6a720` 及当前未提交的工作区改动。未访谈 Capy 用户，也未获得安装、留存或付费数据。

**建议小范围试用，暂缓大规模推广。** 第一批用户应是经常在 Claude Code、Codex 等工具之间切换，且需要回看终端、浏览器或工作群才能决定下一步的 Mac 开发者。最有说服力的演示是让用户看到一次原本会做错的决定如何被纠正。

> Claude 说包邮逻辑改好了。切到 Codex 时，Capy 找回了店铺项目里刚刚失败的 50 美元边界测试。另一个项目的同名测试通过了，不能用它来结案。

## 用户为什么会换掉现有做法

| 典型任务 | 现有做法 | 采用 Capy 的条件 |
| --- | --- | --- |
| 在另一款 AI 继续同一段对话 | 复制摘要、写交接文件、从本地会话恢复 | 单靠这一点很难说服用户授予录屏权限 |
| 决定散落在聊天、网页和终端 | 逐个翻窗口，复制并解释先后关系 | 一次找回缺失的决定或失败日志，能核对来源，用时更短 |
| 同时维护多个项目 | 按仓库检查代码和测试 | 项目不明确时单列待核对记录，避免把其他项目的结果当作依据 |
| 在有敏感信息的设备上工作 | 限定工作应用或拒绝常驻采集 | 能预先限定应用与时长，看清哪些内容会交给 AI。受设备政策限制的用户应排除在首轮试用之外 |

有[开发者描述跨助手切换时采用书面交接](https://news.ycombinator.com/item?id=50729096)，[CatchUp](https://github.com/wilbeibi/catchup) 也已能直接读取本机会话并移交。[Screenpipe 发布讨论](https://news.ycombinator.com/item?id=49024620)中有人追问 AI 可查询的历史范围，也有人因持续采集的资源开销停用。这些个案有助于设计访谈，无法估计 Capy 的市场规模或留存率。

## 三个会影响采用的实测发现

**1. 公开入口需要在推广前验收。** 本次匿名请求 [README 安装脚本](https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh)、[npm 最新版](https://registry.npmjs.org/capy-cli/latest) 和 [Homebrew 指向的安装包](https://github.com/tajpure/Capy/releases/download/v0.1.0/capy-v0.1.0-aarch64-apple-darwin.tar.gz) 均返回 HTTP 404。[Formula](https://raw.githubusercontent.com/tajpure/homebrew-tap/main/Formula/capy.rb) 可以读取，但仍指引用户执行开发版帮助中已没有的 `capy init`。这只说明本次未能匿名获取，不能推断仓库是否私有或是否已有内测用户。发布前在无开发者凭据的 Mac 上按 README 走通一条路径，并确认安装后能执行 `capy setup --preview`。

**2. 同一个新用户可能看到两种截图默认值。** 在临时空 HOME 中运行 `capy setup --preview`，提示仅存文字。接着运行 `capy resume --from Claude`，查询无结果，再预览就变为截图保留 7 天。查询本身没有启动采集。[命令初始化](../src/cli/mod.rs)会创建配置，[向导](../src/cli/onboarding.rs)只在配置和数据库都不存在时建议纯文本。建议查询空库时直接提示先运行向导，首次启动采集时明确选择保存范围，保留老用户设置。在授权前说明文字默认长期保留，授权客户端可将结果交给模型服务商。

**3. 关键风险是项目归属不明时混入错误证据。** 在隔离环境运行了首次使用测试、边界测试和[接续质量评测](handoff-quality.zh-CN.md)。随后在临时副本中保留同样的应用名、模拟 bundle ID、标题、URL、正文、时间和计分规则，模拟所有窗口都缺失文档路径，使用[采集端的默认规则](../src/daemon.rs#L308)重新生成上下文标识。

| 同一组 20 个合成任务 | 原始预填标识 | 无文档路径，自动推断 |
| --- | ---: | ---: |
| 证据完整且无误带 | 20/20 | 14/20 |
| 关键证据 | 45/45 | 41/45 |
| 其中来自其他记录的证据 | 24/24 | 20/24 |
| 混入无关记录的任务 | 0/20 | 2/20 |
| 混入预设私人记录的任务 | 0/20 | 0/20 |

`checkout` 和 `unlabelled-project` 混入了沙盒结果。`earlier-repro`、`same-keyword-private`、`git-repo` 和 `explicit-window` 各漏掉一条证据。窗口元数据不足时，建议区分已确认项目与仅文件名匹配的结果，突出冲突并允许用户选择。真实设备上应测量文档路径和项目标识的实际可用率。

这是对元数据缺失的敏感性测试，未经过现场录屏、OCR 或接收端模型。14/20 不能解释为真实成功率，0/20 也不能证明不会泄露私人信息。演示里的下一步来自[示例记录](../src/cli/onboarding.rs)，尚未验证模型能否自行选对下一步。

## 两周内如何判断用户是否认可

招募 12 位每周至少三次跨 AI 切换的 Apple Silicon Mac 开发者，包含经常并行维护多个仓库的用户。只收集自愿提交的耗时、成功与否、误带和停用原因，保留拒绝授权者在分母中。以下是试验决策门槛，非行业基准。

1. **首次使用**。至少 9/12 人无需作者指导，从安装到在新助手中正确引用一条刚产生的真实测试记录，全程不超过 10 分钟。单独记录安装失败、拒绝授权和查询为空。演示不计入。
2. **任务收益**。每人用现有方法和 Capy 交替完成难度相近的跨窗口任务，平衡先后顺序。由不知分组的评审检查下一步和证据。正确率不低于原方法，双方都做对的配对任务中位节时至少 30%，计入筛选和核对耗时。另设纯对话交接组。预设敏感内容一旦误传，暂停扩大试用。
3. **主动复用**。第二周停止提醒，至少 6/12 人在两个不同工作日主动用 Capy 完成接续。仅后台常驻、执行演示或查看状态不计。未复用者区分没有发生切换、恢复不准、授权顾虑和手工更快。

若首次使用达标但复用不足，先核对真实任务频率与相对节时，再决定是否继续扩展功能。若主要价值集中在跨窗口任务，将首页演示和新手引导聚焦到这一场景。单次试验只支持下一轮投入决策。

<details>
<summary>复现无文档路径的对照试验</summary>

在临时副本的 [tests/handoff_quality.rs](../tests/handoff_quality.rs) 中，找到 evaluate 函数，在补入私人干扰记录之后、创建 rows 之前插入以下代码。对照组保持原文件。两组均运行 `cargo test --locked --test handoff_quality -- --nocapture`。变体触发现有回归断言，查看断言前的计分。

```rust
let rules = capy::config::CapyConfig::default().anchors;
for Session(_, _, app, title, anchor, _, url) in &mut task.sessions {
    let ctx = capy::bridge::ContextSnapshot {
        app_name: app.clone(), app_bundle_id: format!("sample.{app}"),
        window_title: Some(title.clone()), url: url.clone(), document_path: None,
        is_locked: false, idle_seconds: 0.0, is_incognito: false,
        is_fullscreen: false, window_bounds: None,
    };
    *anchor = capy::privacy::extract_context_anchor_with_rules(&ctx, &rules).unwrap();
}
```

</details>
