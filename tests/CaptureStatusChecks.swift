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
        precondition(menu.items.map(\.isSeparatorItem) == [false, false, true, false, false, true, false])
        precondition(items.count == 4 && items[0].submenu?.items.count == 2)
        precondition(items[2].title == label("Restart Capture", "重启采集"))
        precondition(items[3].title == label("Quit", "退出"))
        precondition(items[3].keyEquivalent == "q" && items.allSatisfy { $0.keyEquivalent != "," })
        precondition(items.allSatisfy { !$0.title.contains("Shuttle") })
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let pidFile = root.appendingPathComponent("capyd.pid")
        let file = root.appendingPathComponent("capyd-status.json")
        let now = Date()
        func read() -> CaptureStatus { CaptureStatus.read(directory: root, now: now) }
        func write(_ state: String, age: Int = 0, permissions: [String: Bool]? = nil) throws {
            var snapshot: [String: Any] = [
                "state": state, "pid": getpid(),
                "updated_at": now.timeIntervalSince1970 - Double(age),
                "last_saved_at": 123
            ]
            snapshot["permissions"] = permissions
            let data = try JSONSerialization.data(withJSONObject: snapshot)
            try data.write(to: file, options: .atomic)
        }
        precondition(read().kind == .stopped && read().title == CaptureStatus.label("Stopped", "已停止"))
        controller.display(read())
        precondition(items[0].title == label("Stopped", "已停止"))
        precondition(items[1].title == label("Start Capture", "开始采集") && !items[2].isEnabled)
        try write("starting")
        controller.display(read())
        precondition(items[0].title == label("Starting…", "启动中…"))
        precondition(!items[1].isEnabled && !items[2].isEnabled)
        precondition(read().kind == .starting)
        try write("startup_failed")
        precondition(read().kind == .problem)
        try String(getpid()).write(to: pidFile, atomically: true, encoding: .utf8)
        let fd = open(pidFile.path, O_WRONLY)
        precondition(fd >= 0 && flock(fd, LOCK_EX | LOCK_NB) == 0)
        defer { close(fd) }
        try write("recording")
        precondition(read().kind == .running && read().hasOwner && read().savedAt != nil)
        controller.display(read())
        precondition(items[0].title == label("Running", "运行中"))
        precondition(items[1].title == label("Stop Capture", "停止采集") && items[2].isEnabled)
        precondition(items[0].submenu?.items[0].title == label("Recording", "正在采集"))
        let sleepPrefix = CaptureStatus.label("Sleeping · ", "休眠中 · ")
        var sleepTitles = Set<String>()
        for state in ["idle", "locked", "outside_schedule", "privacy", "video", "waiting_for_window", "waiting_for_text", "no_text"] {
            try write(state)
            let status = read()
            controller.display(status)
            precondition(items[0].title == label("Running", "运行中"))
            precondition(items[0].submenu?.items.map(\.title) == [status.title, status.savedTitle])
            precondition(items[1].isEnabled && items[2].isEnabled && items[3].isEnabled)
            precondition(status.kind == .sleeping && status.title.hasPrefix(sleepPrefix))
            precondition(sleepTitles.insert(status.title).inserted, "Each sleep reason should be distinct")
        }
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
