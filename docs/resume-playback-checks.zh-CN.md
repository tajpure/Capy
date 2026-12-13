# 跨 AI 接续和 Shuttle 回放验证

2026-12-13，Apple Silicon Mac，当前开发工作区。使用合成屏幕、临时加密数据库和本地 CLI。没有修改正在运行的采集器、客户端配置或历史。

## 接续

- 当前 Codex 已配置的旧版 MCP 进程在读取 macOS 钥匙串时等待，300 秒后客户端超时。未能确认本机历史命中。开发版首次打开数据库最多等 3 秒，超时会提示检查授权。重试会复用等待中的操作。授权仍由系统处理，暂停共享期间禁止查询。
- [长日志回归](../tests/mcp_startup.rs)用加密库分别启动真实的 CLI 和标准输入输出 MCP。修复前，支付关键词位于长对话中段，截取末尾时丢失了文件名和相关的终端失败行。修复后返回命中附近的正文和末尾状态，保留出处，排除私人消息与相似文件名。只为终端技术记录扩大关联摘录范围，聊天仍沿用原来的限制。
- [Vision 验证](../tests/vision_handoff.py)识别浅色和深色的合成屏幕，分别把较早的 PASS 和较新的 FAIL 作为 Claude 与终端的文字写入加密库。两次都通过 MCP 找回了有序的两条材料，没有带入私人消息和接收方对话。应用和时间由测试指定，未覆盖真实录屏权限、窗口识别和模型决策。
- [固定接续样例](handoff-quality.zh-CN.md)完整命中 20/20。移除文档路径并重新推导项目标识后为 18/20。缺少证据的两组为 earlier-repro 和 same-keyword-private。没有足够的共同信息时，不因时间相近就自动附带笔记或另一项目的终端记录。

## 时间线

[回放测试](../tests/ShuttleChecks.swift)通过 CLI 导入 120 张宽 1440 像素、高度各异的 JPEG，用实际加密读取管道和 ImageIO 解码。定位到第 110 个画面后按高度验证画面身份，同时检查右侧会话。三次独立运行的结果如下，单位为毫秒。

| 指标 | 修改前 | 修改后 |
|---|---|---|
| 110 次连续定位的主线程耗时 | 10.3 / 10.5 / 10.3 | 0.8 / 0.8 / 0.8 |
| 松手到正确图像进入视图状态 | 630.8 / 625.2 / 627.0 | 11.5 / 11.2 / 11.2 |

测试使用纯色 JPEG，主要衡量排队延迟。使用 2 毫秒的轮询间隔，未测显示器实际呈现帧率、真实 HEIC 内容或长时间运行的能耗。额外检查覆盖连续拖动、反向定位、4 倍速按序播放、末尾停止、从头再播、中断、快速搜索、空记录和 1 万个位置的坐标映射。

时间线按保存的记录点均分。1 倍速目标为每秒 4 个点，解码慢时等待当前画面。空格播放或暂停，方向键逐帧，Shift 加方向键跨会话。拖动或播放期间显示短摘录，松手或暂停后恢复完整 OCR。未保留截图的历史只能阅读文字。

## 复现

在项目根目录运行。以下验证不需要访问个人历史。

```sh
cargo build --locked --bin capy
cargo test --locked --test mcp_startup --test handoff_boundaries
CAPY_REQUIRE_HANDOFF_TARGETS=1 cargo test --locked --test handoff_quality -- --nocapture
swiftc -swift-version 5 -target arm64-apple-macosx14.0 -parse-as-library swift-bridge/CapyMacOS.swift tests/CaptureDiff.swift -o target/capture-diff
python3 tests/vision_handoff.py target/capture-diff target/debug/capy
bash macos-shuttle/build_shuttle.sh --test-reading
bash macos-shuttle/build_shuttle.sh --test-playback
```
