import AppKit
#if !MENU_TESTS
import Carbon.HIToolbox
#endif

private let label = CaptureStatus.label

// Leave time for the system prompt. A transient stale heartbeat or another
// error must not rearm the reminder while access is still missing.
struct PermissionReminder {
    private var since: Date?
    private var shown = false

    mutating func shouldShow(_ status: CaptureStatus, now: Date = Date()) -> Bool {
        guard status.missingPermission != nil else {
            since = nil
            if status.kind == .running || status.kind == .stopped { shown = false }
            return false
        }
        if since == nil { since = now }
        guard !shown, let since, now.timeIntervalSince(since) >= 6 else { return false }
        shown = true
        return true
    }
}

/// Only explicit menu actions run the CLI. Refreshing status never opens history.
#if !MENU_TESTS
@main
#endif
final class CapydMenu: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private let environment = ProcessInfo.processInfo.environment
    private lazy var dataDirectory = environment["CAPY_DATA_DIR"].map { URL(fileURLWithPath: $0) }
        ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".local/share/capy")
    private var statusItem: NSStatusItem!
    private let service = NSMenuItem()
    private let activity = NSMenuItem()
    private let savedTime = NSMenuItem()
    private let aiAccessStatus = NSMenuItem()
    private let captureModeItem = NSMenuItem()
    private let permissionsItem = NSMenuItem()
    private let aiClientsItem = NSMenuItem()
    private let todayItem = NSMenuItem()
    private let scheduleItem = NSMenuItem()
    private let resourcesItem = NSMenuItem()
    private let storageItem = NSMenuItem()
    private let permissionAction = NSMenuItem()
    private var reminder = PermissionReminder()
    private var permissionAlert: NSAlert?
    private let shuttleAction = NSMenuItem()
    private let recentAiMenuItem = NSMenuItem()
    private let recentAiSubmenu = NSMenu()
    private let aiPrivacyAction = NSMenuItem()
    private let cleanRecentItem = NSMenuItem()
    private let clean5mAction = NSMenuItem()
    private let clean15mAction = NSMenuItem()
    private let captureAction = NSMenuItem()
    private let restartAction = NSMenuItem()
    private let aboutAction = NSMenuItem()
    private let quitAction = NSMenuItem()
    private var captureStatus: CaptureStatus?
    private enum Operation { case start, stop, restart, quit }
    private var pending: Operation?
    private var privacyPending = false
    #if !MENU_TESTS
    private var shuttleHotKeyRef: EventHotKeyRef?
    private var hotKeyHandlerRef: EventHandlerRef?
    #endif

    static func main() {
        let app = NSApplication.shared
        let delegate = CapydMenu()
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem.button?.imagePosition = .imageOnly
        statusItem.menu = makeMenu()
        updateCapture()
        #if !MENU_TESTS
        registerShuttleHotKey()
        #endif
        let timer = Timer(timeInterval: 3, repeats: true) { [weak self] _ in self?.updateCapture() }
        timer.tolerance = 0.5
        RunLoop.main.add(timer, forMode: .common)
    }

    func applicationWillTerminate(_ notification: Notification) {
        #if !MENU_TESTS
        if let ref = shuttleHotKeyRef { UnregisterEventHotKey(ref) }
        if let handler = hotKeyHandlerRef { RemoveEventHandler(handler) }
        #endif
    }

    func makeMenu() -> NSMenu {
        let menu = NSMenu()
        menu.delegate = self
        menu.autoenablesItems = false
        let details = NSMenu(title: label("Status Details", "状态详情"))
        details.autoenablesItems = false
        for item in [activity, savedTime, aiAccessStatus] {
            item.isEnabled = false
            details.addItem(item)
        }
        details.addItem(.separator())
        for item in [captureModeItem, permissionsItem, aiClientsItem, todayItem, scheduleItem] {
            item.isEnabled = false
            details.addItem(item)
        }
        details.addItem(.separator())
        for item in [resourcesItem, storageItem] {
            item.isEnabled = false
            details.addItem(item)
        }
        service.isEnabled = true
        service.submenu = details
        service.toolTip = details.title
        menu.addItem(service)
        permissionAction.image = symbol("gearshape")
        permissionAction.action = #selector(openPermissionSettings)
        permissionAction.isHidden = true
        menu.addItem(permissionAction)
        menu.addItem(.separator())

        shuttleAction.title = label("Open Shuttle", "打开 Shuttle")
        shuttleAction.image = symbol("clock.arrow.circlepath")
        shuttleAction.action = #selector(openShuttle)
        shuttleAction.keyEquivalent = "s"
        shuttleAction.keyEquivalentModifierMask = [.command, .option]
        shuttleAction.isEnabled = true
        menu.addItem(shuttleAction)

        recentAiSubmenu.autoenablesItems = false
        recentAiMenuItem.title = label("Recent AI Activity", "最近 AI 读取")
        recentAiMenuItem.image = symbol("eye")
        recentAiMenuItem.isEnabled = true
        recentAiMenuItem.submenu = recentAiSubmenu
        menu.addItem(recentAiMenuItem)

        menu.addItem(.separator())

        aiPrivacyAction.action = #selector(toggleAiAccess)
        aiPrivacyAction.isEnabled = true
        menu.addItem(aiPrivacyAction)

        let cleanMenu = NSMenu(title: label("Clean Recent History", "清理最近记录"))
        cleanMenu.autoenablesItems = false
        clean5mAction.title = label("Last 5 Minutes…", "最近 5 分钟…")
        clean5mAction.action = #selector(cleanLast5Minutes)
        clean5mAction.target = self
        clean5mAction.isEnabled = true
        clean15mAction.title = label("Last 15 Minutes…", "最近 15 分钟…")
        clean15mAction.action = #selector(cleanLast15Minutes)
        clean15mAction.target = self
        clean15mAction.isEnabled = true
        cleanMenu.addItem(clean5mAction)
        cleanMenu.addItem(clean15mAction)
        cleanRecentItem.title = label("Clean Recent History", "清理最近记录")
        cleanRecentItem.image = symbol("trash")
        cleanRecentItem.isEnabled = true
        cleanRecentItem.submenu = cleanMenu
        menu.addItem(cleanRecentItem)

        menu.addItem(.separator())
        captureAction.action = #selector(changeCapture)
        menu.addItem(captureAction)
        restartAction.title = label("Restart Capture", "重启采集")
        restartAction.image = symbol("arrow.clockwise")
        restartAction.action = #selector(restartCapture)
        menu.addItem(restartAction)
        menu.addItem(.separator())
        aboutAction.title = label("About Capy", "关于 Capy")
        aboutAction.image = symbol("info.circle")
        aboutAction.action = #selector(showAbout)
        aboutAction.isEnabled = true
        menu.addItem(aboutAction)
        quitAction.title = label("Quit", "退出")
        quitAction.toolTip = label("Stop capture and close the menu bar icon", "停止采集并关闭菜单栏图标")
        quitAction.action = #selector(quitCapy)
        quitAction.keyEquivalent = "q"
        quitAction.image = symbol("power")
        menu.addItem(quitAction)
        for item in menu.items where item.action != nil { item.target = self }
        return menu
    }

    private func symbol(_ name: String) -> NSImage? {
        NSImage(systemSymbolName: name, accessibilityDescription: nil)
    }

    private func setDetailTitle(
        _ item: NSMenuItem,
        _ text: String,
        valueColor: NSColor = .labelColor,
        semibold: Bool = false
    ) {
        item.title = text
        let baseFont = NSFont.menuFont(ofSize: 0)
        let valueFont = semibold
            ? NSFont.systemFont(ofSize: baseFont.pointSize, weight: .semibold)
            : baseFont
        let attributed = NSMutableAttributedString(
            string: text,
            attributes: [.font: valueFont, .foregroundColor: valueColor]
        )
        if let range = text.range(of: "：") ?? text.range(of: ": ") {
            attributed.setAttributes(
                [.font: baseFont, .foregroundColor: NSColor.secondaryLabelColor],
                range: NSRange(text.startIndex..<range.upperBound, in: text)
            )
        }
        // AppKit dims attributedTitle on disabled menu items; a non-interactive
        // label view preserves crisp primary/secondary text without hover highlight.
        let labelView = NSTextField(labelWithAttributedString: attributed)
        labelView.lineBreakMode = .byTruncatingTail
        labelView.sizeToFit()
        let padX: CGFloat = 14
        let padY: CGFloat = 3
        let size = labelView.fittingSize
        let container = NSView(frame: NSRect(
            x: 0,
            y: 0,
            width: ceil(size.width) + padX * 2,
            height: ceil(size.height) + padY * 2
        ))
        container.autoresizingMask = [.width]
        labelView.frame = NSRect(
            x: padX,
            y: padY,
            width: ceil(size.width),
            height: ceil(size.height)
        )
        labelView.autoresizingMask = [.width]
        container.addSubview(labelView)
        item.view = container
    }

    func menuWillOpen(_ menu: NSMenu) { updateCapture() }

    private func updateCapture() {
        let status = CaptureStatus.read(directory: dataDirectory)
        if status.kind != captureStatus?.kind {
            statusItem?.button?.image = CaptureMenuIcon.image(for: status.kind)
        }
        let changed = captureStatus?.missingPermission != status.missingPermission
        captureStatus = status
        display(status)
        let refreshAlert = changed && permissionAlert != nil && status.missingPermission != nil
        if changed { dismissPermissionAlert() }
        if pending == nil && (refreshAlert || reminder.shouldShow(status)) { showPermissionAlert(status) }
        statusItem?.button?.toolTip = [service.title, activity.title, savedTime.title, aiAccessStatus.title].joined(separator: "\n")
        statusItem?.button?.setAccessibilityLabel(service.title + " " + activity.title)
    }

    func display(_ status: CaptureStatus, now: Date = Date()) {
        switch pending {
        case .start: service.title = label("Starting…", "启动中…")
        case .stop, .quit: service.title = label("Stopping…", "停止中…")
        case .restart: service.title = label("Restarting…", "重启中…")
        case nil: service.title = status.serviceTitle
        }
        service.image = symbol(status.kind == .problem ? "exclamationmark.triangle" :
            status.kind == .stopped ? "circle" : status.kind == .starting ? "hourglass" : "checkmark.circle")
        setDetailTitle(
            activity,
            status.title,
            valueColor: status.kind == .problem ? .systemOrange : .labelColor,
            semibold: true
        )
        setDetailTitle(savedTime, status.savedTitle)
        setDetailTitle(
            aiAccessStatus,
            status.aiAccessTitle,
            valueColor: status.aiAccessPaused ? .systemOrange : .labelColor
        )
        setDetailTitle(captureModeItem, status.captureModeTitle)
        setDetailTitle(permissionsItem, status.permissionsTitle)
        setDetailTitle(aiClientsItem, status.aiClientsTitle)
        setDetailTitle(todayItem, status.todayTitle)
        setDetailTitle(scheduleItem, status.scheduleTitle)
        setDetailTitle(resourcesItem, status.resourcesTitle)
        setDetailTitle(storageItem, status.storageTitle)
        permissionAction.title = status.missingPermission?.settingsTitle ?? ""
        permissionAction.isHidden = status.missingPermission == nil
        aiPrivacyAction.title = status.aiAccessPaused
            ? label("Resume AI Queries", "恢复 AI 查询")
            : label("Pause AI Queries", "暂停 AI 查询")
        aiPrivacyAction.image = symbol(status.aiAccessPaused ? "lock.open" : "hand.raised")
        aiPrivacyAction.isEnabled = !privacyPending
        rebuildRecentAiMenu(status.recentActivity, now: now)
        captureAction.title = status.hasOwner ? label("Stop Capture", "停止采集") : label("Start Capture", "开始采集")
        captureAction.image = symbol(status.hasOwner ? "stop.fill" : "play.fill")
        captureAction.isEnabled = pending == nil && status.kind != .starting
        restartAction.isEnabled = captureAction.isEnabled && status.hasOwner
        quitAction.isEnabled = captureAction.isEnabled
    }

    private func rebuildRecentAiMenu(_ entries: [CaptureStatus.AuditSummary], now: Date) {
        recentAiSubmenu.removeAllItems()
        if entries.isEmpty {
            let empty = NSMenuItem(title: label("No recent AI queries", "暂无 AI 读取记录"), action: nil, keyEquivalent: "")
            empty.isEnabled = false
            recentAiSubmenu.addItem(empty)
            return
        }
        for entry in entries {
            let item = NSMenuItem(title: entry.title(now: now), action: nil, keyEquivalent: "")
            if let sid = entry.sessionId, entry.ok {
                item.action = #selector(openAuditSession(_:))
                item.target = self
                item.representedObject = NSNumber(value: sid)
                item.isEnabled = true
                item.toolTip = label("Open session #\(sid) in Shuttle", "在 Shuttle 中查看会话 #\(sid)")
            } else if entry.ok {
                item.action = #selector(openShuttle)
                item.target = self
                item.isEnabled = true
                item.toolTip = label("No specific session ID recorded; click to open Shuttle", "该次查询未记录具体会话 ID，点击打开 Shuttle")
            } else {
                item.isEnabled = false
            }
            recentAiSubmenu.addItem(item)
        }
    }

    #if !MENU_TESTS
    private func registerShuttleHotKey() {
        var eventSpec = EventTypeSpec(
            eventClass: OSType(kEventClassKeyboard),
            eventKind: UInt32(kEventHotKeyPressed)
        )
        let selfPtr = UnsafeMutableRawPointer(Unmanaged.passUnretained(self).toOpaque())
        let status = InstallEventHandler(
            GetApplicationEventTarget(),
            { _, _, userData in
                guard let userData else { return noErr }
                let menu = Unmanaged<CapydMenu>.fromOpaque(userData).takeUnretainedValue()
                DispatchQueue.main.async { menu.openShuttle() }
                return noErr
            },
            1,
            &eventSpec,
            selfPtr,
            &hotKeyHandlerRef
        )
        guard status == noErr else { return }
        let hotKeyID = EventHotKeyID(signature: OSType(0x43415059), id: 1) // 'CAPY'
        RegisterEventHotKey(
            UInt32(kVK_ANSI_S),
            UInt32(optionKey | cmdKey),
            hotKeyID,
            GetApplicationEventTarget(),
            0,
            &shuttleHotKeyRef
        )
    }
    #endif

    @objc private func openShuttle() {
        run(["shuttle"]) { [weak self] success in
            if !success {
                self?.showError(label("Could not open Shuttle. Run `capy shuttle` in Terminal to inspect.", "无法打开 Shuttle，请在终端运行 capy shuttle 查看详情。"))
            }
        }
    }

    @objc private func openAuditSession(_ sender: NSMenuItem) {
        guard let num = sender.representedObject as? NSNumber else { return }
        let sid = num.int64Value
        run(["shuttle", "--session", String(sid)]) { [weak self] success in
            if !success {
                self?.showError(label("Could not open session #\(sid) in Shuttle.", "无法在 Shuttle 中打开会话 #\(sid)。"))
            }
        }
    }

    @objc private func toggleAiAccess() {
        guard !privacyPending else { return }
        let currentlyPaused = captureStatus?.aiAccessPaused ?? false
        let subcommand = currentlyPaused ? "resume" : "pause"
        privacyPending = true
        updateCapture()
        run(["privacy", subcommand]) { [weak self] success in
            guard let self else { return }
            self.privacyPending = false
            self.updateCapture()
            if !success {
                self.showError(currentlyPaused
                    ? label("Could not resume AI queries. Run `capy privacy resume` in Terminal.", "恢复 AI 查询失败，请在终端运行 capy privacy resume。")
                    : label("Could not pause AI queries. Run `capy privacy pause` in Terminal.", "暂停 AI 查询失败，请在终端运行 capy privacy pause。"))
            }
        }
    }

    @objc private func cleanLast5Minutes() { confirmAndClean(window: "5m", chineseLabel: "最近 5 分钟", englishLabel: "last 5 minutes") }
    @objc private func cleanLast15Minutes() { confirmAndClean(window: "15m", chineseLabel: "最近 15 分钟", englishLabel: "last 15 minutes") }

    private func confirmAndClean(window: String, chineseLabel: String, englishLabel: String) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = label("Delete history from the \(englishLabel)?", "删除\(chineseLabel)的记录？")
        alert.informativeText = label(
            "This permanently removes captured text and screenshots from the \(englishLabel). Already-sent model responses cannot be recalled.",
            "这将永久删除\(chineseLabel)内已保存的文字与截图。此前已发送给模型的回答无法撤回。"
        )
        alert.addButton(withTitle: label("Delete", "删除"))
        alert.addButton(withTitle: label("Cancel", "取消"))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        run(["clean", "--last", window, "--yes"]) { [weak self] success in
            self?.updateCapture()
            if !success {
                self?.showError(label("Could not clean recent history. Run `capy clean --last \(window) --dry-run` in Terminal.", "清理最近记录失败，请在终端运行 capy clean --last \(window) --dry-run 查看详情。"))
            }
        }
    }

    @objc private func changeCapture() {
        guard let status = captureStatus else { return }
        perform(status.hasOwner ? .stop : .start)
    }

    @objc private func restartCapture() { perform(.restart) }
    @objc private func quitCapy() { perform(.quit) }

    @objc private func showAbout() {
        NSApp.activate(ignoringOtherApps: true)
        let version = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)
            .map { " v\($0)" } ?? ""
        let alert = NSAlert()
        alert.alertStyle = .informational
        if let appIcon = NSApp.applicationIconImage {
            alert.icon = appIcon
        }
        alert.messageText = "Capy\(version)"
        alert.informativeText = label(
            "Saves visible foreground work locally on your Mac so connected AI assistants can pick up recent cross-window context on demand.\n\nLocal AES-256 encryption · No telemetry · Press ⌥⌘S to open Shuttle",
            "在 Mac 本地保存前台可见的工作内容，供已授权的 AI 助手按需找回跨窗口上下文。\n\n纯本地 AES-256 加密 · 无遥测 · 按 ⌥⌘S 随时打开 Shuttle"
        )
        alert.addButton(withTitle: label("OK", "好"))
        alert.addButton(withTitle: label("Open GitHub", "打开 GitHub"))
        if alert.runModal() == .alertSecondButtonReturn,
           let url = URL(string: "https://github.com/tajpure/capy") {
            NSWorkspace.shared.open(url)
        }
    }

    @objc private func dismissPermissionAlert() {
        permissionAlert?.window.orderOut(nil)
        permissionAlert = nil
    }

    @objc private func openPermissionSettings() {
        dismissPermissionAlert()
        guard let permission = captureStatus?.missingPermission else { return }
        guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(permission.settingsPane)"),
              NSWorkspace.shared.open(url) else {
            showError(label("Open System Settings → Privacy & Security.", "请打开系统设置 → 隐私与安全性。")
                      + "\n" + permission.title)
            return
        }
    }

    private func showPermissionAlert(_ status: CaptureStatus) {
        let alert = NSAlert()
        alert.messageText = status.title
        alert.informativeText = label(
            "Enable Capy in System Settings → Privacy & Security. If access is already enabled, restart capture from this menu. Capy will retry automatically.",
            "请在系统设置 → 隐私与安全性中为 Capy 开启权限。若开关已打开，请在此菜单中选择“重启采集”。Capy 会自动重试。")
        let settings = alert.addButton(withTitle: label("Open Settings", "打开设置"))
        settings.target = self
        settings.action = #selector(openPermissionSettings)
        let later = alert.addButton(withTitle: label("Later", "稍后"))
        later.target = self
        later.action = #selector(dismissPermissionAlert)
        // Keep polling so a grant can dismiss this window without a click.
        permissionAlert = alert
        alert.layout()
        alert.window.center()
        alert.window.orderFrontRegardless()
    }

    private func perform(_ operation: Operation) {
        guard pending == nil else { return }
        updateCapture()
        guard let status = captureStatus, status.kind != .starting else { return }
        if !status.hasOwner && operation == .quit {
            NSApp.terminate(nil)
            return
        }
        // Never invert the user's command if the daemon changed since the menu opened.
        guard status.hasOwner == (operation != .start) else { return }
        pending = operation
        updateCapture()
        runControl(starting: operation == .start)
    }

    private func runControl(starting: Bool) {
        run([starting ? "start" : "stop"]) { [weak self] success in
            guard let self, let operation = self.pending else { return }
            let status = CaptureStatus.read(directory: self.dataDirectory)
            let succeeded = success && status.hasOwner == starting
            if succeeded && operation == .restart && !starting {
                self.runControl(starting: true)
                return
            }
            self.pending = nil
            self.updateCapture()
            if !succeeded {
                self.showError(starting
                    ? label("Could not start capture. Check capy status in Terminal.", "启动采集失败，请运行 capy status 查看详情。")
                    : label("Could not stop capture. Check your background service.", "未能停止采集，请检查后台服务设置。"))
            } else if operation == .quit {
                NSApp.terminate(nil)
            }
        }
    }

    private func resolveCapyBinary() -> String {
        let fm = FileManager.default
        let bundleParent = Bundle.main.bundleURL.deletingLastPathComponent()
        let candidates: [String] = [
            environment["CAPY_BIN"],
            bundleParent.appendingPathComponent("capy").path,
            bundleParent.deletingLastPathComponent().appendingPathComponent("bin/capy").path,
            NSHomeDirectory() + "/.local/bin/capy",
            "/opt/homebrew/bin/capy",
            "/usr/local/bin/capy",
        ].compactMap { $0 }
        for path in candidates where fm.isExecutableFile(atPath: path) {
            return path
        }
        return bundleParent.appendingPathComponent("capy").path
    }

    private func run(_ arguments: [String], completion: @escaping (Bool) -> Void) {
        let bin = resolveCapyBinary()
        let task = Process()
        task.executableURL = URL(fileURLWithPath: bin)
        task.arguments = ["--data-dir", dataDirectory.path] + arguments
        task.standardInput = FileHandle.nullDevice
        task.standardError = FileHandle.nullDevice
        task.standardOutput = FileHandle.nullDevice
        DispatchQueue.global(qos: .userInitiated).async {
            do {
                try task.run()
                task.waitUntilExit()
                DispatchQueue.main.async { completion(task.terminationStatus == 0) }
            } catch {
                DispatchQueue.main.async { completion(false) }
            }
        }
    }

    private func showError(_ message: String) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = message
        alert.runModal()
    }
}
