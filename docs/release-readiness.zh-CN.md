# Capy 发布评估 · 2026-12-13

**当前定位为开发者 Alpha。可以邀约演示和受控验收，暂缓开放下载和公开推广。** 评估的是本机 `8c6a720` 加未提交改动。Git 标签 `v0.1.0` 指向原提交，无法代表本次测试的内容。以下是本地验收和匿名访问结果，未发布任何版本。

| 交付场景 | 判断 | 理由 |
| --- | --- | --- |
| 产品演示、内部试用 | 可以 | 本地重新打包后可运行免录屏演示，用临时库完成检索和分享控制测试 |
| 邀请外部开发者在日常设备常驻 | 有条件，先修首用默认值并验证真实采集边界 | 目前更适合专用测试账户、限定应用、明确文字保留期的试验 |
| 面向公众的开发者 Beta | 暂缓 | 公开安装入口不可用，候选版本和 CI 尚未就绪，缺少新机授权及升级验收 |
| 面向普通用户的稳定版 | 暂缓 | 缺少跨系统真机、长期资源消耗、真实任务准确性与复用数据 |

> **评估后更新**　新安装现默认使用 Full 模式，截图在本地保留 7 天。下文的纯文本验收条件适用于显式选择 Balanced 的情况。[首用命令测试](../tests/first_run.rs)和[模拟采集测试](../tests/capture_policy.rs)已通过。格式检查和严格 Clippy 也已在本地通过。以下保留评估时的结果，发布前仍需对正式候选包完成验收。

## 已有证据

- **产品闭环**。Apple M1、macOS 14.6。在隔离源码副本运行 [打包脚本](../scripts/package-release.sh)，解压新生成的 setup ZIP，在临时 HOME 下通过 shell 非交互运行 Install.command。校验、安装、版本查询、`demo`、`setup --preview` 均成功。npm 本地打包预览包含两个二进制和 Shuttle。未模拟浏览器下载隔离标记、Finder 双击、真实钥匙串授权或 GUI 回放。
- **核心质量**。本轮在隔离副本用临时数据库密钥重跑 75 项 Release 测试，包含显式启用的压力用例，全部通过，与[上次回归](capture-results.zh-CN.md)一致。合成跨助手接续在项目标识完整时 20/20，缺少文档路径时从 14/20 提升至 18/20，达到[原方案](capture-optimization.zh-CN.md)的测试集目标。仍有两例漏证据。此前[加密库压力测试](stress-after-2026-12-13.zh-CN.md)覆盖多客户端、持续读写和中断恢复。以上结果无法推算真实用户成功率。
- **分享控制**。在临时 HOME 用合成记录、测试密钥、模拟 Codex 配置和同一个常驻 MCP 子进程实测。`revoke codex` 移除配置后已有连接仍查到 1 条，执行 `privacy pause` 后新请求被拒绝。与[上手指南](quick-start.zh-CN.md)一致。建议在撤销结果中直接提示“立即停止全部 MCP 读取请执行 capy privacy pause，单客户端移除需重启该客户端”。这项测试没有启动真实 Codex。
- **实测边界**。两次模拟文字到 MCP 首次命中分别用时 5.21 秒和 5.02 秒。0.021% CPU 来自工作时段外强制暂停短测。不能用这两个数字承诺持续 OCR 的耗电或真实查询 P95。

## 公开发布前的阻断项

### 1. 统一新用户的保存选择

在空 HOME 用刚安装的二进制可复现。全程未开始录屏。

| 操作 | 显示或持久化的图片策略 |
| --- | --- |
| 首次执行 `capy setup --preview` | 建议不保存 |
| 同一环境执行 `capy privacy` | 显示 7 天 |
| 执行 `capy config allow add TextEdit` 后再次预览 | 已配置为 7 天 |
| 另一空环境只执行 `capy config set --event-capture on` 后预览 | 同样为 7 天 |

[向导](../src/cli/onboarding.rs)只在配置和数据库均不存在时建议零天。[配置默认值](../src/config.rs)是 7 天，[直接启动](../src/cli/daemon.rs)会创建配置。[npm 说明](../npm/capy-cli/README.md)和[本地配方](../contrib/Formula/capy.rb)仍把用户引向直接启动。之前已修复空库只读查询创建配置的问题，本次发现的是写入其他偏好时仍会连带选择存图。

**通过条件**　新安装的向导、直接启动、后台服务、先配白名单再启动都默认不存图，或先明确征得存图选择。正常模式下用合成窗口确认实际图片写入数为零。已有用户的保留期与历史不变。引导显式说明文字默认无过期时间，纯文本仍可能含敏感内容，客户端可把查询结果传给模型服务。

### 2. 让候选版本能重建、能通过检查

- 本地清单版本仍为 0.1.0。新依赖的 [语言资源](../assets/locales/zh-CN.toml)、守护进程模块和 CI 配置等尚未纳入 Git。应整理独立候选提交，用新版本号，在空目录从该提交重建并验证。禁止用旧标签代指新构建。
- 按 [CI 配置](../.github/workflows/ci.yml)重跑，Rust 1.100.1 的格式检查在 23 个文件发现差异，严格 Clippy 退出 101，库与库测试分别报告 17、19 项错误，两者有重叠。常规测试通过不代表 CI 通过。
- [发布工作流](../.github/workflows/release.yml#L88)两个步骤直接在条件中引用 secrets，与 [GitHub Actions 官方说明](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets)冲突。建议用环境变量判断并在无发布权限下演练。现有 Release 会跳过上传，但后续配方仍可能取本次重建包的哈希。应从同一份已发布资产生成配方，重跑时核对哈希，禁止同版本出现不同内容。

**通过条件**　候选提交可独立编译，格式、严格 Clippy、Rust 测试、Swift 合成画面和 Shuttle 构建全部通过。用同一归档完成安装、升级、恢复测试，验证旧库可读、许可和客户端配置状态可解释。

### 3. 打通一条可信、可匿名使用的安装路径

2026-12-13 用不携带开发者凭据的 HTTP GET 跟随重定向复核。404 仅表示本环境匿名获取失败，无法判断资源是否私有。

| 入口 | 结果 |
| --- | --- |
| [README 安装脚本](https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh) | 404 |
| [GitHub 最新发布](https://github.com/tajpure/Capy/releases/latest) | 404 |
| [Homebrew 指向的归档](https://github.com/tajpure/Capy/releases/download/v0.1.0/capy-v0.1.0-aarch64-apple-darwin.tar.gz) | 404 |
| [npm latest](https://registry.npmjs.org/capy-cli/latest) | 404 |
| [Homebrew 配方](https://raw.githubusercontent.com/tajpure/homebrew-tap/main/Formula/capy.rb) | 200，仍提示旧命令 capy init，未安装 Shuttle |

本次默认打包的 capy、capyd、Shuttle 都是 ad hoc 签名，未设置 Team ID。打包脚本支持指定签名身份，仓库发布流程未见接入 Developer ID 和公证。建议按 [Apple 分发说明](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)完成下载版签名和公证，在无开发者凭据的新账户从浏览器下载验收。当前结果无法断言每种安装方式都会被拦截。

**通过条件**　首发只承诺一条实测可用的官方路径。让一名新用户完成下载、校验、安装、设置预览、授权、真实跨助手检索、停止、撤销和卸载。其余渠道验证通过后再写入 README。离线包应包含上手指南所链接的模式说明。

## 从内测走向公开 Beta

以下为建议的内部决策标准，沿用[原性能计划](capture-optimization.zh-CN.md)和[用户试验设计](cli-adoption-assessment.zh-CN.md)，不代表已有用户数据。

1. **先验收采集边界**。在 macOS 14 和 15+ 专用账户验证实际两条截图路径。覆盖拒绝及撤回权限、浏览器隐私窗口、密码管理器、锁屏、遮挡、跨屏、快速切窗。检查正文、截图、日志及 MCP，预设敏感标记误入任何一处即暂停试用。未验证的系统或模式收窄支持声明。
2. **再验收日常负载**。空闲、阅读、编程三组平均 CPU 目标分别低于 0.5%、3%、5%（单核计），同负载 8 小时额外耗电低于 5 个百分点。同窗静止、连续更新、切窗各测至少 100 次，真实标记至 MCP 首次命中 P95 不超过 10 秒，命中率至少 99%。记录丢失或误带的案例。
3. **最后验证用户价值**。招募 12 位经常跨助手工作的 Mac 开发者。至少 9 人能在 10 分钟内无指导完成一次真实接续，第二周至少 6 人在两个工作日主动复用。与手工交接对照，正确率不降，双方都正确时中位节时至少 30%。这一组结果用于决定是否扩大推广。

建议冻结新增功能。下一版聚焦一个可核对的承诺——用户切到另一个助手后，可以找回正确项目里刚失败的测试，查到原始证据，并随时控制后续分享。
