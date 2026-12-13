# Capy 采集优化实施记录

2026-12-13 · 本地开发版 · Apple M1 · macOS 14.6 · 与[原方案](capture-optimization.zh-CN.md)对照

## 本次结果

| 问题 | 结果 | 适用范围 |
| --- | --- | --- |
| 刚显示的内容多久可以查到 | Release 下约 **5.21 秒**首次命中 | 独立守护进程、模拟文字、临时加密库、常驻 MCP 客户端，每 200 ms 查询。采样间隔故意设为 60 秒，证明提交不依赖下一次采样。这是一次计时 |
| 同一窗口静止或连续更新 | 两种情况下第 6 秒检查时均已提交，后续追加保留同一会话 ID | 模拟时钟按 3 秒推进。相同条件下旧逻辑分别到第 21 秒、第 309 秒才出现第一条记录 |
| 深浅主题下的单行变化 | 两种主题均发现 PASS → FAIL，单采样点闪动未触发 | 1600×1000 合成画面，16 pt 字体变化占灰度样本约 0.011% 和 0.014%。另用 24 pt 合成画面调用实际 Vision，四组均识别出正确状态 |
| 跨 AI 工作接续 | 原有合成任务 **20/20**。缺少文档路径时从 14/20 提升至 **18/20** | 两组均无预设私人记录或无关记录混入。仍漏掉较早的复现步骤和缺少项目线索的发票错误。固定测试集用于调试，不能据此估计真实准确率 |
| 切窗压力测试 | 2,500 轮中 2,000 轮允许，500 轮被拦截。允许轮次 P50 / P95 / P99 为 2.017 / 5.278 / 17.658 ms | 合成文字框和真实加密写入，未计入截图和 Vision。单轮差异不作为提速承诺 |
| 工作时段外 | 开发期间的一次 121.2 秒短测中，capyd 平均 CPU 约 0.021%，RSS P95 约 9.1 MiB | 专用临时库、工作时段检查强制暂停。最近一份 116.2 秒诊断快照中，39 次检查均被拦截，等待返回 77 次，完整窗口查询和截图均为 0。CPU 按单核 100% 计算 |

**验证边界**　Release 下 75 项 Rust 测试通过，包含显式启用的压力测试。独立 Swift 合成画面测试和 Shuttle 构建通过。Clippy 全目标普通检查通过，仍有告警，未达到 CI 的零告警要求。本轮没有在个人桌面上启动新采集，没有改动已安装程序、运行中守护进程、个人配置或历史。

暂停短测无法证明正常办公、编程或整机耗电达标。还需在专用测试账户验证 TextEdit 可见范围、通知覆盖、主副屏遮挡及 macOS 15+ 的 ScreenCaptureKit 路径。待测还包括每场景至少 100 次的真实 MCP 命中率与延迟、持续写入量、8 小时电量和两周主动复用。

## 使用与回退

以下命令供使用本次构建时选择。运行中的旧进程需要由新版重新启动才能使用新能力。若已运行新版，配置热加载生效。

```sh
capy config show --json
capy config set --mode balanced --event-capture on --checkpoint-secs 5
capy setup --preview
capy config set --capture-diagnostics on
capy status --json
capy config set --capture-diagnostics off
```

| 模式 | 采集策略 | 权限及限制 |
| --- | --- | --- |
| legacy | 使用 Vision OCR，按现有图片期限决定是否保存截图 | 未指定采集模式的旧配置沿用此策略 |
| lite | 仅辅助功能。试点范围为 TextEdit 前台可见文字。无法确认范围、其他应用或缺少权限时跳过 | 需要辅助功能权限，无截图兜底，不适合作为通用跨窗口采集模式 |
| balanced | TextEdit 先尝试辅助功能。其他允许的窗口或未提供可用文字时，按权限尝试 Vision OCR | 不保存新截图。敏感控件与不明边界直接跳过 |
| full | 新安装默认使用。通过 OCR 识别文字，保留截图和坐标用于回放，截图默认保留 7 天 | 需要录屏权限及正数图片保留期。若原配置是纯文本，需要明确选择保存期限 |

模式和保留期相互独立。切换到 lite 或 balanced 只停止新图片保存，旧图片仍按原策略清理。若此前是 legacy 且允许存图，切回 legacy 将重新启用存图。可按需分别关闭下列功能，避免无意改变原有保存范围。

```sh
capy config set --event-capture off     # 仅按定时策略采样
capy config set --checkpoint-secs 0    # 恢复原会话缓冲时机
capy config set --mode legacy          # 按原有图片保留设置使用 OCR
```

## 关键实现

- [调度和控制](../src/daemon.rs)采用可唤醒等待，维护请求通过原有锁协议协调，CLI 刷新通过[请求编号和应答](../src/daemon/control.rs)确认。超时提示仅可见已提交记录。工作时段、锁屏和空闲检查提前执行。
- [增量提交](../src/pipeline.rs)默认从首次待写入开始计 5 秒，允许 1–300 秒或设 0 关闭。后续更新不重置期限。写入同一会话及新增帧，同时更新全文和短词索引，保留跨批次去重。MCP 继续只读。同步采集耗时和数据库等待可能推迟提交。
- [Swift 采集](../swift-bridge/CapyMacOS.swift)限定到目标窗口并复核前台身份。跨屏、遮挡或无法核验时可能漏采。灰度差分增加局部变化检查，签名通过二进制回调传给 Rust。辅助功能文字不生成虚构坐标。
- 事件辅助默认关闭。开启后，切窗信号约 400 ms、编辑信号约 700 ms 后检查，合并连续通知，同时保留定时采样。默认设置下，持续变化的普通窗口约 4 秒复查，已注册变化通知且可见文字稳定时可延至 10 秒。事件可用性因应用而异。
- [诊断](../src/daemon/metrics.rs)默认只在内存中累计。开启后约 10 秒刷新一次本地 `capture-metrics.json`，`status --json` 通过 `capture_metrics` 提供同一进程的快照。阶段计时单位为微秒，直方图按 1、5、20、100、500 ms 分桶。窗口含浏览器查询，采集含截图、差分、识别和编码，各层不可直接相加。诊断不记录正文、标题、URL、路径或按键。关闭后新版进程移除诊断快照。
- [关联检索](../src/db/handoff.rs)结合终端标题、技术标识符和错误日志，降低同名文件的沙盒干扰。缺少项目证据时 MCP 提醒先核实项目。启发式判断可能误判，执行前仍需确认工作目录和最新测试。

## 复测

```sh
CAPY_DB_KEY="$(openssl rand -hex 32)" CAPY_REQUIRE_HANDOFF_TARGETS=1 \
  cargo test --release --locked --offline -- --include-ignored --test-threads=1 --nocapture

swiftc -swift-version 5 -target arm64-apple-macosx14.0 -parse-as-library \
  swift-bridge/CapyMacOS.swift tests/CaptureDiff.swift -o target/capture-diff
target/capture-diff

cargo build --release --locked --example capture_cost
target/release/examples/capture_cost "$HOME/.local/share/capy/capyd.pid" 600
```

最后一个命令仅统计指定运行中进程的累计 CPU 时间差和内存，在自定义数据目录下应改用对应的 PID 文件。它不会开启采集。对比时固定设备、显示器、供电状态、模式和负载，区分工作时段外、用户空闲、静态阅读和连续变化。每组预热两分钟，正式测量至少十分钟，交替运行三轮。
