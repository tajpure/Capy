# Capy 竞品分析与首版付费建议

2026 年 12 月 13 日 · macOS · 免费 CLI 与付费原生 App

## 结论

建议先服务同时使用两种以上 AI 工具、还需要从浏览器、聊天和终端核对事实的 Mac 开发者。用一个具体问题检验 Capy 的价值。

> 昨天 Claude 说改好了，产品同事后来怎么确认的？最后一次测试过了吗？把相关记录找出来，让 Codex 继续。

如果用户只需要搬一段 AI 对话，直接读取会话文件更简单。如果用户只需要查昨天看到的网页，成熟的时间线工具已足够。Capy 值得投入的场景是多个来源各自只掌握了答案的一部分，甚至给出了互相冲突的答案。

**首个付费理由**是用户可以在一个窗口核对原始记录、移除不相关的片段，确认要交给下一款 AI 的内容，随后继续工作。CLI 保留完整检索与任务接续能力。付费意愿尚待验证。

## 竞品地图

以下按用户会用什么替代 Capy 分组。功能与价格取自官方页面或维护者仓库，均为美元标价。未对其他产品做安装、性能或安全实测。

| 替代选项 | 已经能解决的问题 | 对 Capy 的具体含义 |
|---|---|---|
| [Screenpipe](https://screenpi.pe/) · [价格](https://screenpi.pe/pricing) | 跨平台屏幕和音频记录、检索、MCP、工作流发现。有免费档，Personal 年付 250 美元 | 功能覆盖最广。先比一项任务的恢复质量与授权步骤，暂缓团队自动化和云同步 |
| [ScreenContext](https://github.com/ikeikeikeda66/screen-context-agent) | MIT。前台窗口 OCR、加密历史、每客户端授权、分档访问、查询与返回帧审计 | 最值得对照的隐私设计。用户要能查到某个 AI 读过哪些记录 |
| [Backscroll](https://github.com/AnthonyDavidAdams/backscroll) | MIT。macOS 本地 OCR、SQLite 全文检索、MCP，复用现有 AI | “本地 OCR + MCP + 无内置大模型”已有免费实现，首页要展示找回工作结果的过程 |
| [Ambient Context](https://github.com/dragthelake/ambient-context) | MIT。辅助功能接口读取前台文字，保存 Markdown，支持 MCP，不留截图 | 在纯文本任务里，用户有理由选择更少采集。应展示截图能解决的难题，例如恢复一张图表或视觉错误 |
| [Penpal](https://github.com/Longfellow1/penpal) | Apache-2.0。可导入浏览历史、AI 会话和 Git，分类授权，支持 CLI 和可选菜单栏 | 数据源和权限控制都是竞争点。菜单栏加设置页已存在免费替代 |
| [CatchUp](https://github.com/wilbeibi/catchup) · [Claude-Mem](https://github.com/thedotmack/claude-mem) | 前者直接移交本地会话，后者捕获 Agent 活动、压缩并在后续会话注入相关记忆 | 同一开发会话内，原始日志可保留屏幕上没显示的内容。优先接入用户选择的原始日志，OCR 补充外部证据 |
| [L2Cache](https://l2cache.app/) | 面向开发者整合终端、剪贴板、会话交接与 MCP。Pro 常规价 19.99 美元买断，页面另列 9.99 美元促销 | 付费用户和使用时机最接近。重点对比从打开新会话到执行正确下一步要多久 |
| [Retrace](https://retracesteps.com/) · [ScreenMemory](https://jontelang.com/screenmemory/) | 屏幕历史检索和可视化回放。前者 20 美元买断，试用 7 天，后者付费版 29 美元起 | 回放有明确价格参照。Capy 已提供基础 Shuttle，新增付费价值应体现在项目整理和交接效率上 |
| [Dayflow](https://www.dayflow.so/product-details/) · [MineContext](https://github.com/volcengine/MineContext) | Dayflow 免费开源，提供 AI 时间线、MCP 和 CLI，托管分析月付 20 美元。MineContext 开源，提供日报、周报和待办 | 日报适合展示价值。可点击核对每条结论、识别待验证状态，更值得尝试 |
| [Mole](https://github.com/tw93/Mole-App) | 免费开源 CLI，独立付费原生 App，Mac 版 19 美元买断，支持两台 Mac | 商业模式参照。Capy 用户已有对话式 AI 界面，必须证明新 App 比直接向 AI 提问省事 |

## Capy 当前能力与差距

根据本地开发工作区检查，包含尚未进入 v0.1.0 标签的改动。以下不代表用户安装已发布版本即可获得全部功能。

- [接续逻辑](../src/db/handoff.rs)按来源应用和窗口等信息筛选之前的会话，使用主题词、项目标识、文件名匹配其他窗口。[数据库查询](../src/db.rs)最多组合三段主要会话和五段相关记录。
- [MCP 输出](../src/mcp.rs)保留会话 ID、时间、URL 和相关摘录。它给模型提供核对材料，能否正确得出结论仍取决于资料和模型。搜索预算不等同于整次接续的消耗。
- [隐私与演示](../src/cli/onboarding.rs)提供盘点、暂停 MCP 读取和无须录屏的样例。当前开发版中，截图需要配置和本次请求同时允许。暂停 AI 读取与暂停采集是两件事。
- 下一步应提供按客户端和项目限制、查询审计、共享前预览。明确告知用户，本地保存的内容经授权进入第三方 AI 对话后，可能由该客户端发送给云端模型。
- 宣传轻量优势前，需在相同硬件、时长、捕获范围和保留策略下测量 CPU、内存、能耗、每日磁盘增量与每次成功接续的输入量。

## 小样本验证

自带的 `capy demo` 返回 Claude 的包邮条件和终端失败记录，排除了晚餐消息。随后在工作区的临时副本中构造六条内存记录，调用 `resume_from("Claude", "", 1, 10, now)`，只改变文件名末尾的英文句点和正确终端记录的项目标识。

| Claude 文字 | 正确终端标识 | 店铺项目 FAIL | 无关项目同名文件 PASS |
|---|---|---|---|
| `shipping.js.` | 与 Claude 同项目 | 找回 | 排除 |
| `shipping.js.` | 只有应用名 | 遗漏 | 排除 |
| `shipping.js` | 与 Claude 同项目 | 找回 | 误带入 |
| `shipping.js` | 只有应用名 | 找回 | 误带入 |

四组均排除了晚餐消息，也均未关联没有共同关键词或项目标识的“正好 50 美元也符合条件”聊天。后者只能作为用户主动选择的候选材料，单靠同时出现不足以自动分享私人聊天。

这里验证的是已保存记录的检索规则，未覆盖实际录屏、OCR、模型推理或其他产品。四组是刻意构造的边界条件，不能用来估算线上错误率。

**改进顺序**为先处理文件名尾部标点，再降低冲突项目的匹配优先级，将无法判定的资料交给用户点选。对冲突测试结果，界面应标明各自所属项目与时间，提示重新验证。

## 免费与付费边界

| 免费 CLI 和基础 Shuttle | 付费 Capy for Mac 首版 |
|---|---|
| 完整本地采集、检索、MCP、跨 AI 接续和现有回放 | 打开项目即可查看最后进度、冲突记录与待验证项 |
| 加密、授权、审计、暂停、删除与导出 | 在同一窗口并排核对原始画面、聊天、文档和终端输出 |
| 可通过命令选择范围，生成带出处的材料 | 勾选、排除、遮盖，再复制给指定 AI 或生成可编辑日报 |
| 不要求付费账号，不对已有历史设人为次数限制 | 图形化安装，复用原有本地历史，避免二次采集 |

建议先用 14 天完整试用、19.99 美元买断验证付费意愿。试用到期保留 CLI 和原始资料。先让用户调用现有 AI，暂不承诺无限托管推理。价格来自相邻产品对照，尚无 Capy 成交数据。

## 两周验证计划

1. **第 1 至 3 天**　准备 20 个有标准答案的跨应用任务，另设纯会话移交对照组。覆盖跨应用决策变更、同名文件、多项目切换、敏感消息混入。保留原始记录、应出现和必须排除的片段。
2. **第 4 至 7 天**　用同一台 Mac、同一目标模型、相同任务材料，对照手工复制、CatchUp、Screenpipe 和 Capy CLI。分别测试纯会话与跨应用任务。记录获取正确下一步的时间、关键材料遗漏、误引其他项目、非必要信息披露和输入量。缺失支持的场景单列。
3. **第 8 至 14 天**　邀请 10 至 20 名同时用两款 AI 的开发者，交替体验 CLI 与 App 原型，平衡使用顺序。只收集自愿反馈和计数，避免上传原始屏幕内容。向试用者提供真实价格选项，分别统计试用、购买和退款。

建议决策门槛为跨应用任务中至少 16/20 次找对下一步、预置敏感干扰项零误传，且 App 相比 CLI 缩短至少 30% 的中位核对时间。按每种方案各跑 20 个跨应用案例计算，纯会话对照单列。这些数字是内部试验目标。若 CLI 已足够好且付费意愿低，优先改进 App 的核对与分享操作，保留免费版能力。

<details>
<summary>附录 · 复现上述四组模拟检索的 Rust 程序</summary>

基于 2026-12-13 开发工作区。在独立副本中保存为 `src/bin/probe.rs`，运行 `cargo run --locked --bin probe`。程序使用合成记录和内存数据库。

```rust
use capy::db::{CapyDb, NewSession};

fn main() -> anyhow::Result<()> {
    for punctuation in [".", ""] {
        for anchor_kind in ["project:store", "app:terminal"] {
            println!("punct={punctuation:?} store_anchor={anchor_kind}");
            let mut db = CapyDb::in_memory(std::path::Path::new(":memory:"))?;
            let now = chrono::Local::now().timestamp();
            let records = [
                (200, "Claude", "Checkout", "project:store",
                 "Free shipping threshold in shipping.js. Check the boundary."),
                (165, "Terminal", "Store test", anchor_kind,
                 "shipping.js FAIL for $50"),
                (140, "Messages", "Product", "chat:store",
                 "Confirmed: exactly $50 qualifies too."),
                (100, "Terminal", "Unrelated sandbox", "project:sandbox",
                 "shipping.js PASS: unrelated sandbox"),
                (70, "Messages", "Dinner", "chat:family", "Meet at 7pm."),
                (40, "Codex", "New chat", "app:codex", "Continue from Claude."),
            ];
            for (age, app, title, anchor, text) in records {
                let record = NewSession {
                    source_type: "screen".into(),
                    app_bundle_id: format!("sample.{app}"),
                    app_name: app.into(),
                    window_title: Some(title.into()),
                    url: None,
                    context_anchor: Some(anchor.into()),
                    content: text.replace("js.", &format!("js{punctuation}")),
                    token_estimate: 20,
                    started_at: now - age,
                    ended_at: now - age + 10,
                };
                db.insert_session_with_frames(&record, &[])?;
            }
            let bundle = db.resume_from("Claude", "", 1, 10, now)?;
            println!("{}", capy::mcp::format_resume_bundle_markdown(&bundle));
        }
    }
    Ok(())
}
```

</details>
