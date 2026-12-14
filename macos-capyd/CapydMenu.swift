import AppKit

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
    private let permissionAction = NSMenuItem()
    private var reminder = PermissionReminder()
    private var permissionAlert: NSAlert?
    private let captureAction = NSMenuItem()
    private let restartAction = NSMenuItem()
    private let quitAction = NSMenuItem()
    private var captureStatus: CaptureStatus?
    private enum Operation { case start, stop, restart, quit }
    private var pending: Operation?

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
        let timer = Timer(timeInterval: 3, repeats: true) { [weak self] _ in self?.updateCapture() }
        timer.tolerance = 0.5
        RunLoop.main.add(timer, forMode: .common)
    }

    func makeMenu() -> NSMenu {
        let menu = NSMenu()
        menu.delegate = self
        menu.autoenablesItems = false
        let details = NSMenu(title: label("Status Details", "状态详情"))
        details.autoenablesItems = false
        for item in [activity, savedTime] {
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
        captureAction.action = #selector(changeCapture)
        menu.addItem(captureAction)
        restartAction.title = label("Restart Capture", "重启采集")
        restartAction.image = symbol("arrow.clockwise")
        restartAction.action = #selector(restartCapture)
        menu.addItem(restartAction)
        menu.addItem(.separator())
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
        statusItem?.button?.toolTip = [service.title, activity.title, savedTime.title].joined(separator: "\n")
        statusItem?.button?.setAccessibilityLabel(service.title + " " + activity.title)
    }

    func display(_ status: CaptureStatus) {
        switch pending {
        case .start: service.title = label("Starting…", "启动中…")
        case .stop, .quit: service.title = label("Stopping…", "停止中…")
        case .restart: service.title = label("Restarting…", "重启中…")
        case nil: service.title = status.serviceTitle
        }
        service.image = symbol(status.kind == .problem ? "exclamationmark.triangle" :
            status.kind == .stopped ? "circle" : status.kind == .starting ? "hourglass" : "checkmark.circle")
        activity.title = status.title
        savedTime.title = status.savedTitle
        permissionAction.title = status.missingPermission?.settingsTitle ?? ""
        permissionAction.isHidden = status.missingPermission == nil
        captureAction.title = status.hasOwner ? label("Stop Capture", "停止采集") : label("Start Capture", "开始采集")
        captureAction.image = symbol(status.hasOwner ? "stop.fill" : "play.fill")
        captureAction.isEnabled = pending == nil && status.kind != .starting
        restartAction.isEnabled = captureAction.isEnabled && status.hasOwner
        quitAction.isEnabled = captureAction.isEnabled
    }

    @objc private func changeCapture() {
        guard let status = captureStatus else { return }
        perform(status.hasOwner ? .stop : .start)
    }

    @objc private func restartCapture() { perform(.restart) }
    @objc private func quitCapy() { perform(.quit) }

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
