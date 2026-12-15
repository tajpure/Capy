import Foundation
import Darwin

/// Reads only the daemon lock, aggregate heartbeat, pause marker and local
/// MCP audit receipts. Opening the menu must never flush a session, start
/// capture or ask Keychain for the database key.
struct CaptureStatus: Equatable {
    enum Kind { case running, sleeping, stopped, problem, starting }
    struct AuditSummary: Equatable {
        let client: String
        let tool: String
        let ok: Bool
        let timestamp: Date
        let sessionId: Int64?
        let sourceApp: String?
        let returnedCount: Int

        func title(now: Date = Date()) -> String {
            let age = max(0, Int(now.timeIntervalSince(timestamp)))
            let when: String
            if age < 60 {
                when = CaptureStatus.label("\(age)s ago", "\(age) 秒前")
            } else if age < 3600 {
                when = CaptureStatus.label("\(age / 60)m ago", "\(age / 60) 分钟前")
            } else if age < 86400 {
                when = CaptureStatus.label("\(age / 3600)h ago", "\(age / 3600) 小时前")
            } else {
                when = timestamp.formatted(date: .abbreviated, time: .shortened)
            }
            if !ok {
                return "\(client) · \(CaptureStatus.label("blocked", "已拦截")) · \(when)"
            }
            if let sid = sessionId {
                let source = sourceApp.map { "\($0) #\(sid)" } ?? "#\(sid)"
                let extra = returnedCount > 1 ? " (+\(returnedCount - 1))" : ""
                return "\(client) · \(source)\(extra) · \(when)"
            }
            return "\(client) · \(tool) · \(when)"
        }
    }

    struct Overview: Equatable, Decodable {
        let capture_mode: String
        let schedule_enabled: Bool
        let schedule_weekdays_only: Bool
        let schedule_start: String
        let schedule_end: String
        let today_sessions: Int64
        let today_chars: Int64?
        let today_tokens: Int64
        let total_sessions: Int64
        let db_total_bytes: UInt64
        let visual_cache_bytes: UInt64
        let total_storage_bytes: UInt64
        let phys_footprint_bytes: UInt64?
        let rss_bytes: UInt64?
        let cpu_percent_avg: Double?
        let uptime_secs: UInt64?
    }

    struct McpStatus: Equatable, Decodable {
        let last_connected_at: Int64?
        let last_verified_client: String?
        let last_verified_tool: String?
    }

    let kind: Kind
    let title: String
    let savedAt: Date?
    let hasOwner: Bool
    let missingPermission: MissingPermission?
    let aiAccessPaused: Bool
    let recentActivity: [AuditSummary]
    let overview: Overview?
    let mcpStatus: McpStatus?

    enum MissingPermission {
        case screen, accessibility, both, unknown

        var title: String {
            switch self {
            case .screen: return label("Screen Recording permission needed", "需要屏幕录制权限")
            case .accessibility: return label("Accessibility permission needed", "需要辅助功能权限")
            case .both: return label("Screen Recording and Accessibility needed", "需要屏幕录制和辅助功能权限")
            case .unknown: return label("Check Screen Recording and Accessibility", "请检查屏幕录制和辅助功能权限")
            }
        }

        var settingsTitle: String {
            switch self {
            case .screen, .both: return label("Open Screen Recording Settings…", "打开屏幕录制设置…")
            case .accessibility: return label("Open Accessibility Settings…", "打开辅助功能设置…")
            case .unknown: return label("Open Privacy & Security…", "打开隐私与安全性…")
            }
        }

        var settingsPane: String {
            switch self {
            case .screen, .both: return "Privacy_ScreenCapture"
            case .accessibility: return "Privacy_Accessibility"
            case .unknown: return "Privacy"
            }
        }
    }

    private static let chinese = Locale.preferredLanguages.first?.hasPrefix("zh") == true
    static func label(_ english: String, _ simplifiedChinese: String) -> String {
        chinese ? simplifiedChinese : english
    }

    // The service remains up while capture waits for eligible content.
    var serviceTitle: String {
        if missingPermission != nil { return Self.label("Waiting for permission", "等待授权") }
        switch kind {
        case .running, .sleeping: return Self.label("Running", "运行中")
        case .starting: return Self.label("Starting…", "启动中…")
        case .stopped: return Self.label("Stopped", "已停止")
        case .problem: return Self.label("Needs Attention", "异常")
        }
    }

    var savedTitle: String {
        guard let savedAt else { return Self.label("No recent save reported", "暂无保存记录") }
        let date: Date.FormatStyle.DateStyle = Calendar.current.isDateInToday(savedAt) ? .omitted : .abbreviated
        return Self.label("Last saved ", "最近保存 ") + savedAt.formatted(date: date, time: .standard)
    }

    var aiAccessTitle: String {
        aiAccessPaused
            ? Self.label("AI Queries: Paused", "AI 查询：已暂停")
            : Self.label("AI Queries: Allowed", "AI 查询：允许")
    }

    var captureModeTitle: String {
        guard let mode = overview?.capture_mode, !mode.isEmpty else {
            return Self.label("Mode: —", "采集模式：—")
        }
        return Self.label("Mode: \(mode)", "采集模式：\(mode)")
    }

    var permissionsTitle: String {
        let screenOk: Bool
        let axOk: Bool
        if let missing = missingPermission {
            switch missing {
            case .screen: (screenOk, axOk) = (false, true)
            case .accessibility: (screenOk, axOk) = (true, false)
            case .both, .unknown: (screenOk, axOk) = (false, false)
            }
        } else if kind == .running || kind == .sleeping {
            (screenOk, axOk) = (true, true)
        } else {
            return Self.label("Permissions: —", "权限：—")
        }
        let sMark = screenOk ? "✓" : "!"
        let aMark = axOk ? "✓" : "!"
        return Self.label(
            "Permissions: Screen \(sMark) · Accessibility \(aMark)",
            "权限：屏幕录制 \(sMark) · 辅助功能 \(aMark)"
        )
    }

    var aiClientsTitle: String {
        if let client = mcpStatus?.last_verified_client, !client.isEmpty {
            let tool = (mcpStatus?.last_verified_tool).flatMap { $0.isEmpty ? nil : " · \($0)" } ?? ""
            return Self.label("AI Clients: Verified (\(client)\(tool))", "AI 客户端：已验证（\(client)\(tool)）")
        }
        if mcpStatus?.last_connected_at != nil {
            return Self.label("AI Clients: Connected · awaiting query", "AI 客户端：已连接 · 等待首次查询")
        }
        return Self.label("AI Clients: Not verified yet", "AI 客户端：尚未验证")
    }

    var todayTitle: String {
        guard let ov = overview else {
            return Self.label("Today: —", "今日：—")
        }
        let s = Self.formatInt(ov.today_sessions)
        if let chars = ov.today_chars {
            let c = Self.formatInt(chars)
            return Self.label("Today: \(s) sessions · \(c) chars", "今日：\(s) 条会话 · \(c) 字")
        }
        return Self.label("Today: \(s) sessions", "今日：\(s) 条会话")
    }

    var scheduleTitle: String {
        guard let ov = overview else {
            return Self.label("Schedule: —", "采集时段：—")
        }
        if ov.schedule_enabled {
            let days = ov.schedule_weekdays_only
                ? Self.label("Mon–Fri", "周一至周五")
                : Self.label("Daily", "每天")
            return Self.label(
                "Schedule: \(days) \(ov.schedule_start)–\(ov.schedule_end)",
                "采集时段：\(days) \(ov.schedule_start)–\(ov.schedule_end)"
            )
        }
        return Self.label("Schedule: 24/7", "采集时段：全天（24/7）")
    }

    var resourcesTitle: String {
        guard hasOwner else {
            return Self.label("Resources: Idle (0% CPU · 0 B RAM)", "资源：未运行（0% CPU · 0 B 内存）")
        }
        guard let ov = overview else {
            return Self.label("Resources: —", "资源：—")
        }
        var parts: [String] = []
        if let mem = ov.phys_footprint_bytes ?? ov.rss_bytes {
            parts.append("\(Self.formatBytes(mem)) \(Self.label("RAM", "内存"))")
        }
        if let cpu = ov.cpu_percent_avg {
            parts.append(String(format: "%.2f%% CPU", cpu))
        }
        if parts.isEmpty {
            return Self.label("Resources: —", "资源：—")
        }
        return Self.label("Resources: ", "资源：") + parts.joined(separator: " · ")
    }

    var storageTitle: String {
        guard let ov = overview else {
            return Self.label("Storage: —", "存储：—")
        }
        let total = Self.formatBytes(ov.total_storage_bytes)
        let db = Self.formatBytes(ov.db_total_bytes)
        let visual = Self.formatBytes(ov.visual_cache_bytes)
        return Self.label(
            "Storage: \(total) (DB \(db) · Visual \(visual))",
            "存储：\(total)（索引 \(db) · 截图 \(visual)）"
        )
    }

    static func formatBytes(_ bytes: UInt64) -> String {
        let units = ["B", "KiB", "MiB", "GiB", "TiB"]
        var value = Double(bytes)
        var idx = 0
        while value >= 1024.0 && idx < units.count - 1 {
            value /= 1024.0
            idx += 1
        }
        if idx == 0 { return "\(bytes) B" }
        return String(format: value >= 100 ? "%.0f %@" : "%.1f %@", value, units[idx])
    }

    static func formatInt(_ n: Int64) -> String {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.usesGroupingSeparator = true
        formatter.groupingSeparator = ","
        return formatter.string(from: NSNumber(value: n)) ?? "\(n)"
    }

    private struct AuditLine: Decodable {
        struct Returned: Decodable {
            let session_id: Int64
            let app: String
        }
        let ts: TimeInterval
        let client: String
        let tool: String
        let ok: Bool
        let returned: [Returned]?
    }

    private static func isAiAccessPaused(_ directory: URL) -> Bool {
        let path = directory.appendingPathComponent("capy.mcp-paused").path
        var info = stat()
        return lstat(path, &info) == 0
    }

    private static func readRecentAudit(_ directory: URL, limit: Int = 5) -> [AuditSummary] {
        let url = directory.appendingPathComponent("capy.mcp-audit.jsonl")
        guard let data = try? Data(contentsOf: url),
              let raw = String(data: data, encoding: .utf8) else {
            return []
        }
        let decoder = JSONDecoder()
        var summaries: [AuditSummary] = []
        for line in raw.split(separator: "\n", omittingEmptySubsequences: true).reversed() {
            guard let bytes = line.data(using: .utf8),
                  let entry = try? decoder.decode(AuditLine.self, from: bytes) else {
                continue
            }
            let first = entry.returned?.first
            let appName = first?.app.trimmingCharacters(in: .whitespacesAndNewlines)
            summaries.append(AuditSummary(
                client: entry.client,
                tool: entry.tool,
                ok: entry.ok,
                timestamp: Date(timeIntervalSince1970: entry.ts),
                sessionId: first?.session_id,
                sourceApp: (appName?.isEmpty == false) ? appName : nil,
                returnedCount: entry.returned?.count ?? 0
            ))
            if summaries.count >= limit { break }
        }
        return summaries
    }

    private struct Snapshot: Decodable {
        let pid: Int32
        let state: String
        struct Permissions: Decodable {
            let screen_capture: Bool
            let accessibility: Bool
        }
        let permissions: Permissions?

        var missingPermission: MissingPermission {
            guard let permissions else { return .unknown }
            switch (permissions.screen_capture, permissions.accessibility) {
            case (false, true): return .screen
            case (true, false): return .accessibility
            case (false, false): return .both
            case (true, true): return .unknown
            }
        }
        let updated_at: TimeInterval
        let last_saved_at: TimeInterval?
        let overview: Overview?
    }

    private static func readMcpStatus(_ directory: URL) -> McpStatus? {
        let url = directory.appendingPathComponent("capy.mcp-status.json")
        guard let data = try? Data(contentsOf: url) else { return nil }
        return try? JSONDecoder().decode(McpStatus.self, from: data)
    }

    private static func owner(_ directory: URL) -> Int32? {
        let fd = open(directory.appendingPathComponent("capyd.pid").path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
              flock(fd, LOCK_SH | LOCK_NB) == -1, errno == EWOULDBLOCK else { return nil }
        var bytes = [UInt8](repeating: 0, count: 32)
        let count = Darwin.read(fd, &bytes, bytes.count)
        guard count > 0, let pid = Int32(String(decoding: bytes.prefix(count), as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)), pid > 0 else { return nil }
        return pid
    }

    static func read(directory: URL, now: Date = Date()) -> CaptureStatus {
        let pid = owner(directory)
        let aiPaused = isAiAccessPaused(directory)
        let recent = readRecentAudit(directory)
        let mcp = readMcpStatus(directory)
        let url = directory.appendingPathComponent("capyd-status.json")
        let snapshot = (try? Data(contentsOf: url)).flatMap { try? JSONDecoder().decode(Snapshot.self, from: $0) }
        func status(_ kind: Kind, _ title: String, missingPermission: MissingPermission? = nil) -> CaptureStatus {
            let saved = snapshot?.last_saved_at.map { Date(timeIntervalSince1970: $0) }
            return CaptureStatus(kind: kind, title: title, savedAt: saved, hasOwner: pid != nil,
                                 missingPermission: missingPermission,
                                 aiAccessPaused: aiPaused, recentActivity: recent,
                                 overview: snapshot?.overview, mcpStatus: mcp)
        }
        guard let s = snapshot, pid == nil || pid == s.pid else {
            // Older capyd releases hold the same PID lock but have no heartbeat.
            if pid != nil { return status(.running, label("Running · No capture details", "运行中 · 暂无采集详情")) }
            return FileManager.default.fileExists(atPath: url.path)
                ? status(.problem, label("Cannot read capture status", "无法读取采集状态")) : status(.stopped, label("Stopped", "已停止"))
        }
        let age = now.timeIntervalSince1970 - s.updated_at
        if s.state == "stopped" { return status(.stopped, label("Stopped", "已停止")) }
        if s.state == "startup_failed" { return status(.problem, label("Could not start capture", "启动失败")) }
        if s.state == "starting", age < 30, s.pid > 0, kill(s.pid, 0) == 0 {
            return status(.starting, label("Starting capture…", "启动中…"))
        }
        if s.state == "save_failed" { return status(.problem, label("Could not save history", "保存记录失败")) }
        guard pid != nil else { return status(.problem, label("Capture stopped unexpectedly", "采集意外停止")) }
        guard age < 35, age >= -5 else { return status(.problem, label("Capture is not responding", "采集无响应")) }
        func sleeping(_ reason: String, _ chineseReason: String) -> CaptureStatus {
            return status(.sleeping, chinese ? "休眠中 · \(chineseReason)" : "Sleeping · \(reason)")
        }
        switch s.state {
        case "recording": return status(.running, label("Recording", "正在采集"))
        case "idle": return sleeping("Idle", "暂时无操作")
        case "locked": return sleeping("Screen locked", "屏幕已锁定")
        case "outside_schedule": return sleeping("Outside schedule", "非采集时段")
        case "privacy": return sleeping("Privacy filter", "隐私过滤")
        case "waiting_for_window": return sleeping("Waiting for an eligible window", "等待可采集的窗口")
        case "waiting_for_text": return sleeping("Waiting for accessible text", "等待可读取的文字")
        case "no_text": return sleeping("No text recognized · Retrying", "未识别到文字，正在重试")
        case "video": return sleeping("Video or rapid motion", "视频播放或画面变化过快")
        case "permission_denied":
            return status(.problem, s.missingPermission.title, missingPermission: s.missingPermission)
        case "capture_failed": return status(.problem, label("Capture failed · Retrying", "采集失败 · 正在重试"))
        default: return status(.problem, label("Capture status unavailable", "无法获取采集状态"))
        }
    }
}
