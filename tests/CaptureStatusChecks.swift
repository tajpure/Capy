import AppKit
import Darwin

@main
struct CaptureStatusChecks {
    private static func checkMenuIcons() {
        let kinds: [CaptureStatus.Kind] = [.starting, .running, .sleeping, .stopped, .problem]
        for scale in [1, 2] {
            var masks = Set<Data>()
            let side = 18 * scale
            for kind in kinds {
                let icon = CaptureMenuIcon.image(for: kind)
                precondition(icon.isTemplate, "Every menu icon should follow the menu bar tint")
                precondition(icon.size == NSSize(width: 18, height: 18))
                let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side,
                    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                    colorSpaceName: .deviceRGB, bytesPerRow: side * 4, bitsPerPixel: 32)!
                let context = NSGraphicsContext(bitmapImageRep: bitmap)!
                NSGraphicsContext.saveGraphicsState()
                NSGraphicsContext.current = context
                context.cgContext.scaleBy(x: CGFloat(scale), y: CGFloat(scale))
                icon.draw(at: .zero, from: .zero, operation: .sourceOver, fraction: 1)
                NSGraphicsContext.restoreGraphicsState()
                if kind == .running {
                    let fruit = bitmap.colorAt(x: 9 * scale, y: 3 * scale)!.usingColorSpace(.sRGB)!
                    precondition(fruit.alphaComponent > 0.95 &&
                                 abs(fruit.redComponent - fruit.greenComponent) < 0.01 &&
                                 abs(fruit.greenComponent - fruit.blueComponent) < 0.01,
                                 "The fruit should remain visible and monochrome")
                }
                let mask = Data((0..<(side * side)).map { bitmap.bitmapData![4 * $0 + 3] })
                if kind == .sleeping {
                    precondition(mask.prefix(2 * scale * side).allSatisfy { $0 == 0 },
                                 "The sleeping capybara should have no marks above its head")
                }
                precondition(mask.contains(0) && mask.contains(255), "Empty or solid icon for \(kind)")
                precondition(masks.insert(mask).inserted, "Duplicate icon for \(kind)")
            }
        }
    }

    static func main() throws {
        checkMenuIcons()
        let controller = CapydMenu()
        let menu = controller.makeMenu()
        let label = CaptureStatus.label
        let items = menu.items.filter { !$0.isSeparatorItem && !$0.isHidden }
        let settings = menu.items[1]
        precondition(settings.isHidden && settings.action != nil && settings.target === controller)
        precondition(menu.items.map(\.isSeparatorItem) == [
            false, false, true,
            false, false, true,
            false, false, true,
            false, false, true,
            false, false
        ])
        precondition(items.count == 9 && items[0].submenu?.items.count == 12)
        precondition(items[1].title == label("Open Shuttle", "打开 Shuttle"))
        precondition(items[1].keyEquivalent == "s" && items[1].keyEquivalentModifierMask == [.command, .option])
        precondition(items[2].title == label("Recent AI Activity", "最近 AI 读取"))
        precondition(items[4].title == label("Clean Recent History", "清理最近记录"))
        precondition(items[4].submenu?.items.count == 2)
        precondition(items[6].title == label("Restart Capture", "重启采集"))
        precondition(items[7].title == label("About Capy", "关于 Capy") && items[7].isEnabled)
        precondition(items[8].title == label("Quit", "退出"))
        precondition(items[8].keyEquivalent == "q" && items.allSatisfy { $0.keyEquivalent != "," })
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let pidFile = root.appendingPathComponent("capyd.pid")
        let file = root.appendingPathComponent("capyd-status.json")
        let now = Date()
        func read() -> CaptureStatus { CaptureStatus.read(directory: root, now: now) }
        func write(_ state: String, age: Int = 0, permissions: [String: Bool]? = nil, overview: [String: Any]? = nil) throws {
            var snapshot: [String: Any] = [
                "state": state, "pid": getpid(),
                "updated_at": now.timeIntervalSince1970 - Double(age),
                "last_saved_at": 123
            ]
            snapshot["permissions"] = permissions
            snapshot["overview"] = overview
            let data = try JSONSerialization.data(withJSONObject: snapshot)
            try data.write(to: file, options: .atomic)
        }
        precondition(read().kind == .stopped && read().title == CaptureStatus.label("Stopped", "已停止"))
        controller.display(read(), now: now)
        precondition(items[0].title == label("Stopped", "已停止"))
        precondition(items[3].title == label("Pause AI Queries", "暂停 AI 查询"))
        precondition(items[5].title == label("Start Capture", "开始采集") && !items[6].isEnabled)
        try write("starting")
        controller.display(read(), now: now)
        precondition(items[0].title == label("Starting…", "启动中…"))
        precondition(!items[5].isEnabled && !items[6].isEnabled)
        precondition(read().kind == .starting)
        try write("startup_failed")
        precondition(read().kind == .problem)
        try String(getpid()).write(to: pidFile, atomically: true, encoding: .utf8)
        let fd = open(pidFile.path, O_WRONLY)
        precondition(fd >= 0 && flock(fd, LOCK_EX | LOCK_NB) == 0)
        defer { close(fd) }
        try write("recording")
        precondition(read().kind == .running && read().hasOwner && read().savedAt != nil)
        controller.display(read(), now: now)
        precondition(items[0].title == label("Running", "运行中"))
        precondition(items[5].title == label("Stop Capture", "停止采集") && items[6].isEnabled)
        precondition(items[0].submenu?.items[0].title == label("Recording", "正在采集"))
        let sleepPrefix = CaptureStatus.label("Sleeping · ", "休眠中 · ")
        var sleepTitles = Set<String>()
        for state in ["idle", "locked", "outside_schedule", "privacy", "video", "waiting_for_window", "waiting_for_text", "no_text"] {
            try write(state)
            let status = read()
            controller.display(status, now: now)
            precondition(items[0].title == label("Running", "运行中"))
            let detailTitles = (items[0].submenu?.items ?? []).filter { !$0.isSeparatorItem }.map(\.title)
            precondition(detailTitles == [
                status.title, status.savedTitle, status.aiAccessTitle,
                status.captureModeTitle, status.permissionsTitle, status.aiClientsTitle,
                status.todayTitle, status.scheduleTitle, status.resourcesTitle, status.storageTitle,
            ])
            precondition(items[5].isEnabled && items[6].isEnabled && items[7].isEnabled && items[8].isEnabled)
            precondition(status.kind == .sleeping && status.title.hasPrefix(sleepPrefix))
            precondition(sleepTitles.insert(status.title).inserted, "Each sleep reason should be distinct")
        }
        // Check AI pause marker and recent MCP audit receipts (no DB or Keychain touched).
        let pauseFile = root.appendingPathComponent("capy.mcp-paused")
        let auditFile = root.appendingPathComponent("capy.mcp-audit.jsonl")
        try Data().write(to: pauseFile)
        let auditLine = """
        {"ts":\(Int(now.timeIntervalSince1970) - 12),"client":"Codex","tool":"resume_context","ok":true,"returned":[{"session_id":42,"app":"Google Chrome","kind":"primary"}]}
        {"ts":\(Int(now.timeIntervalSince1970) - 4),"client":"Cursor","tool":"query_sessions","ok":false,"returned":[]}
        """
        try auditLine.write(to: auditFile, atomically: true, encoding: .utf8)
        let pausedStatus = read()
        precondition(pausedStatus.aiAccessPaused)
        precondition(pausedStatus.recentActivity.count == 2)
        precondition(pausedStatus.recentActivity[0].client == "Cursor" && !pausedStatus.recentActivity[0].ok)
        precondition(pausedStatus.recentActivity[1].client == "Codex" && pausedStatus.recentActivity[1].sessionId == 42)
        controller.display(pausedStatus, now: now)
        precondition(items[3].title == label("Resume AI Queries", "恢复 AI 查询"))
        precondition(items[0].submenu?.items[2].title == label("AI Queries: Paused", "AI 查询：已暂停"))
        let recentItems = items[2].submenu?.items ?? []
        precondition(recentItems.count == 2 && !recentItems[0].isEnabled && recentItems[1].isEnabled)
        precondition(recentItems[1].title.contains("Codex") && recentItems[1].title.contains("#42"))
        try FileManager.default.removeItem(at: pauseFile)
        try FileManager.default.removeItem(at: auditFile)
        // Check capy status overview & MCP verification status rendering.
        let mcpStatusFile = root.appendingPathComponent("capy.mcp-status.json")
        let mcpJson = #"{"last_connected_at":1700000000,"last_verified_client":"Codex","last_verified_tool":"read_session"}"#
        try mcpJson.write(to: mcpStatusFile, atomically: true, encoding: .utf8)
        try write("recording", overview: [
            "capture_mode": "Full",
            "schedule_enabled": true,
            "schedule_weekdays_only": true,
            "schedule_start": "09:00",
            "schedule_end": "18:00",
            "today_sessions": 12,
            "today_chars": 8500,
            "today_tokens": 3400,
            "total_sessions": 50,
            "db_total_bytes": 1_048_576,
            "visual_cache_bytes": 2_097_152,
            "total_storage_bytes": 3_145_728,
            "phys_footprint_bytes": 9_437_184,
            "rss_bytes": 9_437_184,
            "cpu_percent_avg": 0.15,
            "uptime_secs": 3600,
        ])
        let richStatus = read()
        controller.display(richStatus, now: now)
        precondition(richStatus.captureModeTitle.contains("Full"))
        precondition(richStatus.permissionsTitle.contains("✓"))
        precondition(richStatus.aiClientsTitle.contains("Codex") && richStatus.aiClientsTitle.contains("read_session"))
        precondition(richStatus.todayTitle.contains("12") && richStatus.todayTitle.contains("8,500"))
        precondition(richStatus.scheduleTitle.contains("09:00–18:00"))
        precondition(richStatus.resourcesTitle.contains("9.0 MiB") && richStatus.resourcesTitle.contains("0.15% CPU"))
        precondition(richStatus.storageTitle.contains("3.0 MiB") && richStatus.storageTitle.contains("1.0 MiB") && richStatus.storageTitle.contains("2.0 MiB"))
        try FileManager.default.removeItem(at: mcpStatusFile)
        for state in ["save_failed", "capture_failed"] {
            try write(state)
            controller.display(read())
            precondition(settings.isHidden)
            precondition(items[0].title == label("Needs Attention", "异常"))
            precondition(read().kind == .problem)
        }
        let cases: [(Bool, Bool, CaptureStatus.MissingPermission, String)] = [
            (false, false, .both, "Privacy_ScreenCapture"),
            (false, true, .screen, "Privacy_ScreenCapture"),
            (true, false, .accessibility, "Privacy_Accessibility"),
            (true, true, .unknown, "Privacy")
        ]
        for (screen, ax, missing, pane) in cases {
            try write("permission_denied", permissions: ["screen_capture": screen, "accessibility": ax])
            let status = read()
            controller.display(status)
            precondition(status.missingPermission == missing && status.title == missing.title)
            precondition(items[0].title == label("Waiting for permission", "等待授权"))
            precondition(!settings.isHidden && settings.title == missing.settingsTitle)
            precondition(status.missingPermission?.settingsPane == pane)
            if missing == .accessibility {
                precondition(status.title == label("Accessibility permission needed", "需要辅助功能权限"))
                precondition(settings.title == label("Open Accessibility Settings…", "打开辅助功能设置…"))
            }
        }
        var reminder = PermissionReminder()
        try write("permission_denied")
        let denied = read()
        precondition(denied.missingPermission == .unknown, "Old daemons do not identify the missing permission")
        precondition(!reminder.shouldShow(denied, now: now))
        precondition(reminder.shouldShow(denied, now: now.addingTimeInterval(6)))
        precondition(!reminder.shouldShow(denied, now: now.addingTimeInterval(60)))
        try write("permission_denied", age: 40)
        precondition(read().missingPermission == nil)
        precondition(!reminder.shouldShow(read(), now: now.addingTimeInterval(61)))
        precondition(!reminder.shouldShow(denied, now: now.addingTimeInterval(65)))
        precondition(!reminder.shouldShow(denied, now: now.addingTimeInterval(75)))
        try write("recording")
        controller.display(read())
        precondition(settings.isHidden && !reminder.shouldShow(read(), now: now.addingTimeInterval(80)))
        precondition(!reminder.shouldShow(denied, now: now.addingTimeInterval(81)))
        precondition(reminder.shouldShow(denied, now: now.addingTimeInterval(88)))
        try write("recording", age: 40)
        precondition(read().kind == .problem)
        try write("recording")
        precondition(flock(fd, LOCK_UN) == 0)
        precondition(read().kind == .problem && !read().hasOwner)
        try write("stopped")
        precondition(read().kind == .stopped)
        print("Capture status checks passed")
    }
}
