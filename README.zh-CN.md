<p align="center">
  <img src="./assets/logo.png" width="128" height="128" alt="Capy Logo" />
</p>

<h1 align="center">Capy — Mac 的工作行车记录仪</h1>

<p align="center">
  <strong>纯本地循环记录，画面 7 天自动销毁，随时喂给任何 AI。</strong><br/>
  纯本地离线运行，永久沉淀高密度纯文本工作记忆，通过标准 MCP 随时接入 Claude / Codex / Antigravity / Cursor。
</p>

<p align="center">
  <a href="./README.md">English</a> | <strong>简体中文</strong>
</p>

---

## 为什么需要 Capy？

你的 AI 助手（Claude、Cursor、Antigravity 等）虽然读得懂代码库，却完全不知道你在 IDE 之外干了什么：微信/Slack 里确认的需求与报价、浏览器里查过的报错与文档、终端里的临时调试记录，全都散落在各个应用里。

- **跨应用上下文断层**：每次向 AI 提问都要手动截屏、复制聊天记录、反复复述背景；多线程切换或被打断后，人自己也很难快速接回刚才的思路。
- **传统录屏工具不敢用**：全天候录屏数据高度敏感，云端上传或闭源黑盒带来极强隐私焦虑，永久保留视频/截图既占磁盘又怕泄露。
- **噪音爆炸、吃资源、烧 Token**：原始 OCR 充斥着静态 UI 和滚动重复文本，直接喂给 AI 会瞬间撑爆上下文窗口；若靠后台 LLM 清洗又会持续产生 API 费用。
- **生态割裂**：很多记忆工具把数据锁死在自己的独立搜索框里，无法融入你每天高频使用的 AI 工作流。

Capy 将屏幕历史从“沉重、高危的录屏文件”转化为**轻量、纯本地、可控、所有 AI 都能通过 MCP 直接调用的个人工作记忆**。

---

## 核心特性 (Phase 1 MVP)

- **零云端与零网络保证**：核心 Rust 二进制程序（`capy` 与 `capyd`）包含 **零 HTTP / 网络依赖**。所有屏幕 OCR 与记忆索引 100% 在你的 Mac 本地离线运行。
- **0 后台 LLM / 0 额外 API 费用**：采用 Apple Silicon 硬件加速的 `ScreenCaptureKit` + `Vision` OCR，配合确定性 **L1–L4 清洗流水线**（约 20 倍噪音压缩，常驻内存 < 40 MB）。
- **行车记录仪式循环存储**：
  - **7 天内**：保留轻量压缩的视觉帧快照（`.heic`）以及经 `zstd` 压缩的 OCR 坐标框数据（存储于 `frames`）。
  - **7 天后**：自动物理删除过期的视觉/音频文件，同时将提纯后的文本、时间戳、URL 与上下文锚点永久保存在 SQLite + FTS5 中（`< 100 MB/年`）。
- **极致隐私熔断机制**：
  - 当检测到 **1Password、Bitwarden、Apple 密码、钥匙串访问**、浏览器 **无痕 / 隐私** 窗口、**银行 / 支付类 URL** 处于活跃状态，或屏幕锁定时，在捕获任何像素之前自动暂停录制。
- **两阶段流控 MCP Server**：
  - 通过 `search_memory`（< 2k tokens）、`get_timeline_overview`、`read_session_detail` 和 `resume_context`（跨应用多线程 **上下文恢复**）精准按需取数，避免撑爆上下文窗口。

---

## 安装（macOS Apple Silicon）

### 一键安装（推荐）

```bash
curl -fsSL https://raw.githubusercontent.com/tajpure/Capy/main/scripts/install.sh | sh
```

### Homebrew

```bash
brew tap tajpure/tap
brew install capy
```

### npm

```bash
npm install -g capy-cli
```

### 从源码编译

```bash
cargo build --release
```

## 快速开始

```bash
# 1. 自动发现 Claude Code、Claude Desktop、Codex、Antigravity 与 Cursor 并配置 MCP
capy init

# 2. 启动后台行车记录仪守护进程（`capyd`）
capy start --request-permissions

# 3. 查看常驻内存、系统权限状态以及今日清洗后的 Token 统计
capy status
```

## CLI 命令参考

```bash
# 守护进程生命周期
capy start                      # 启动后台 capyd 守护进程
capy stop                       # 落盘缓冲会话并优雅停止 capyd
capy status [--json]            # 查看守护进程 PID、RSS 内存、权限与缓存统计

# 记忆检索与上下文恢复
capy search "报价" --last 7d --app WeChat [--json]
capy timeline [--date 2026-12-11] [--json]
capy read <session_id> [--json]
capy resume "网关重构" --window 10m [--json]

# 配置图片过期天数与监控时间段（热生效，无需重启 capyd）
capy config                     # 查看当前图片保留天数与监控时间段配置
capy config set --retention-days 3 --schedule on --start 09:00 --end 18:30 --weekdays-only true
capy config set --retention-days 0   # 切换为纯文本模式（不保存图片）
capy config set --schedule off       # 关闭时间段限制（恢复全天候监控）

# 隐私保护与阅后即焚
capy burn --last 15m            # 物理擦除最近 15 分钟的文本与视觉快照

# 主动触发的会议标记与纪要拼接（绝不后台静默录音）
capy rec start "项目评审"
capy rec stop --note "[对方] 周二前确认合同条款 / [我] 同步更新排期表"

# 标准 stdio MCP Server（由 Claude / Codex / Antigravity / Cursor 自动拉起）
capy mcp

# 原生 macOS SwiftUI 时间穿梭器（7 天 HEIC 画面回溯 + OCR 点击复制）
bash macos-shuttle/build_shuttle.sh
capy shuttle
```

## 配置文件（`~/.config/capy/config.toml`）

首次运行（`capy init` 或 `capy start`）时自动生成：
- `retention_days = 7`（设为 `0` 可开启纯文本模式，不保存任何视觉快照）
- `capture_interval_ms = 3000`（L1 自适应退避会在高噪窗口下自动拉长至 9–12 秒）
- `ocr_level = "accurate"`（支持中英混合识别；纯英文超低 CPU 场景可设为 `"fast"`）
- `allow_apps`、`deny_apps`、`deny_window_titles`、`deny_url_keywords`
- `[work_schedule]`（`enabled`、`weekdays_only`、`start_time = "09:00"`、`end_time = "18:00"`）

## 开源协议

基于 [GNU General Public License v3.0 (GPL-3.0-only)](./LICENSE) 协议开源。
