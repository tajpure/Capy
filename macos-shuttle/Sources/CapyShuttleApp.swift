import SwiftUI
import AppKit

// MARK: - Frosted Glass Background (Ultra-Minimal Spotlight Vibrancy)

struct VisualEffectBackdrop: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .hudWindow
        view.blendingMode = .behindWindow
        view.state = .active
        return view
    }

    func updateNSView(_ nsView: NSVisualEffectView, context: Context) {}
}

// MARK: - Root Time Shuttle View (Ultra-Minimalist)

struct ShuttleRootView: View {
    @ObservedObject var store: ShuttleStore
    let onToggleFloating: (Bool) -> Void
    @State private var showInspector: Bool = true

    var body: some View {
        ZStack(alignment: .bottom) {
            VisualEffectBackdrop()
                .ignoresSafeArea()

            VStack(spacing: 0) {
                // Ultra-minimal top bar (No logo, no app name — pure search + essential controls)
                HStack(spacing: 10) {
                    // Minimal Search Field
                    HStack(spacing: 6) {
                        Image(systemName: "magnifyingglass")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundColor(.secondary.opacity(0.7))
                        TextField("搜索…", text: $store.searchQuery)
                            .textFieldStyle(.plain)
                            .font(.system(size: 12))
                            .onSubmit {
                                store.applySearch()
                            }
                        if !store.searchQuery.isEmpty {
                            Button(action: {
                                store.searchQuery = ""
                                store.applySearch()
                            }) {
                                Image(systemName: "xmark.circle.fill")
                                    .font(.system(size: 11))
                                    .foregroundColor(.secondary.opacity(0.7))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(Color.primary.opacity(0.055))
                    .cornerRadius(7)
                    .frame(maxWidth: 320)
                    .padding(.leading, 68) // Space for macOS traffic lights

                    Spacer()

                    if !store.availableDates.isEmpty {
                        Picker("", selection: Binding(
                            get: { store.selectedDate },
                            set: { store.selectDate($0) }
                        )) {
                            ForEach(store.availableDates, id: \.self) { d in
                                Text(d).tag(d)
                            }
                        }
                        .labelsHidden()
                        .controlSize(.small)
                        .frame(width: 114)
                    }

                    Button(action: {
                        withAnimation(.easeOut(duration: 0.16)) {
                            showInspector.toggle()
                        }
                    }) {
                        Image(systemName: "sidebar.right")
                            .font(.system(size: 12))
                            .foregroundColor(showInspector ? .primary : .secondary.opacity(0.7))
                    }
                    .buttonStyle(.borderless)
                    .help(showInspector ? "隐藏侧栏" : "显示 OCR 侧栏")

                    Button(action: {
                        store.isFloatingAlwaysOnTop.toggle()
                        onToggleFloating(store.isFloatingAlwaysOnTop)
                    }) {
                        Image(systemName: store.isFloatingAlwaysOnTop ? "pin.fill" : "pin")
                            .font(.system(size: 11))
                            .foregroundColor(store.isFloatingAlwaysOnTop ? .accentColor : .secondary.opacity(0.7))
                    }
                    .buttonStyle(.borderless)
                    .help(store.isFloatingAlwaysOnTop ? "取消置顶" : "窗口置顶")

                    Button(action: {
                        store.reload(flushDaemon: true, jumpToLatest: true)
                        store.showToast("已同步")
                    }) {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 11))
                            .foregroundColor(.secondary)
                    }
                    .buttonStyle(.borderless)
                    .help("同步最新记录 (⌘R)")

                    Button(action: {
                        store.showSettings = true
                    }) {
                        Image(systemName: "gearshape")
                            .font(.system(size: 11.5))
                            .foregroundColor(.secondary)
                    }
                    .buttonStyle(.borderless)
                    .help("偏好设置 (⌘,)")
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)

                Divider().opacity(0.45)

                // Pure Minimalist Time Shuttle Scrubber
                TimelineRibbonView(store: store)

                Divider().opacity(0.45)

                // Main Content: Full-bleed Visual Frame + Optional Minimalist Inspector
                if showInspector {
                    HSplitView {
                        FrameViewerView(store: store)
                            .frame(minWidth: 560, maxWidth: .infinity, maxHeight: .infinity)

                        InspectorPanelView(store: store)
                            .frame(minWidth: 300, idealWidth: 340, maxWidth: 400, maxHeight: .infinity)
                    }
                } else {
                    FrameViewerView(store: store)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }

            // Minimal Toast
            if let msg = store.toastMessage {
                Text(msg)
                    .font(.system(size: 11, weight: .medium))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(.ultraThickMaterial)
                    .cornerRadius(14)
                    .shadow(color: .black.opacity(0.2), radius: 6, y: 3)
                    .padding(.bottom, 16)
                    .transition(.opacity)
            }
        }
        .frame(minWidth: 860, minHeight: 580)
        .sheet(isPresented: $store.showSettings) {
            SettingsSheetView { msg in
                store.showToast(msg)
            }
        }
    }
}

// MARK: - AppDelegate

final class ShuttleAppDelegate: NSObject, NSApplicationDelegate {
    private var window: NSWindow!
    private var statusItem: NSStatusItem!
    private let store = ShuttleStore()
    private var keyMonitor: Any?

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)

        let contentView = ShuttleRootView(store: store) { [weak self] floating in
            self?.window?.level = floating ? .floating : .normal
        }

        let hosting = NSHostingController(rootView: contentView)
        let win = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1160, height: 720),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        win.titleVisibility = .hidden
        win.titlebarAppearsTransparent = true
        win.isMovableByWindowBackground = false
        win.backgroundColor = .clear
        win.isOpaque = false
        win.level = .floating
        win.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        win.contentViewController = hosting
        win.center()
        win.makeKeyAndOrderFront(nil)
        self.window = win

        setupMenuBarItem()
        setupKeyboardShortcuts()

        NSApp.activate(ignoringOtherApps: true)
    }

    private func setupMenuBarItem() {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        if let btn = statusItem.button {
            btn.image = Self.makeCapyMenuBarIcon()
        }
        let menu = NSMenu()
        menu.addItem(NSMenuItem(title: "打开 / 置前", action: #selector(showAndRefresh), keyEquivalent: ""))
        menu.addItem(NSMenuItem(title: "同步最新记忆 (⌘R)", action: #selector(refreshOnly), keyEquivalent: "r"))
        menu.addItem(NSMenuItem(title: "偏好设置… (⌘,)", action: #selector(openSettings), keyEquivalent: ","))
        menu.addItem(NSMenuItem.separator())
        menu.addItem(NSMenuItem(title: "退出", action: #selector(quitApp), keyEquivalent: "q"))
        statusItem.menu = menu
    }

    private static func makeCapyMenuBarIcon(size: CGFloat = 18) -> NSImage {
        let image = NSImage(size: NSSize(width: size, height: size), flipped: true) { rect in
            guard let ctx = NSGraphicsContext.current?.cgContext else { return false }
            let s = rect.width / 100.0
            ctx.saveGState()
            ctx.scaleBy(x: s, y: s)

            ctx.setFillColor(NSColor.white.cgColor)
            ctx.setStrokeColor(NSColor.white.cgColor)

            // 1. Capybara head silhouette
            let head = CGMutablePath()
            head.move(to: CGPoint(x: 50, y: 31))
            head.addCurve(to: CGPoint(x: 70, y: 36), control1: CGPoint(x: 59, y: 31), control2: CGPoint(x: 66, y: 33))
            // Right ear
            head.addCurve(to: CGPoint(x: 86, y: 32), control1: CGPoint(x: 74, y: 24), control2: CGPoint(x: 84, y: 24))
            head.addCurve(to: CGPoint(x: 81, y: 47), control1: CGPoint(x: 89, y: 39), control2: CGPoint(x: 86, y: 45))
            // Right cheek to chin
            head.addCurve(to: CGPoint(x: 92, y: 74), control1: CGPoint(x: 86, y: 56), control2: CGPoint(x: 92, y: 64))
            head.addCurve(to: CGPoint(x: 50, y: 95), control1: CGPoint(x: 92, y: 89), control2: CGPoint(x: 74, y: 95))
            // Left cheek from chin
            head.addCurve(to: CGPoint(x: 8, y: 74), control1: CGPoint(x: 26, y: 95), control2: CGPoint(x: 8, y: 89))
            head.addCurve(to: CGPoint(x: 19, y: 47), control1: CGPoint(x: 8, y: 64), control2: CGPoint(x: 14, y: 56))
            // Left ear
            head.addCurve(to: CGPoint(x: 14, y: 32), control1: CGPoint(x: 14, y: 45), control2: CGPoint(x: 11, y: 39))
            head.addCurve(to: CGPoint(x: 30, y: 36), control1: CGPoint(x: 16, y: 24), control2: CGPoint(x: 26, y: 24))
            head.addCurve(to: CGPoint(x: 50, y: 31), control1: CGPoint(x: 34, y: 33), control2: CGPoint(x: 41, y: 31))
            head.closeSubpath()

            ctx.addPath(head)
            ctx.fillPath()

            // 2. Signature orange / yuzu on top with crisp negative-space separation
            ctx.setBlendMode(.clear)
            ctx.fillEllipse(in: CGRect(x: 35.5, y: 11.5, width: 29, height: 24))
            ctx.setBlendMode(.normal)
            ctx.fillEllipse(in: CGRect(x: 38.5, y: 14, width: 23, height: 19))

            // Leaf on top of orange
            let leaf = CGMutablePath()
            leaf.move(to: CGPoint(x: 50, y: 13))
            leaf.addQuadCurve(to: CGPoint(x: 61, y: 5.5), control: CGPoint(x: 52, y: 5.5))
            leaf.addQuadCurve(to: CGPoint(x: 50, y: 13), control: CGPoint(x: 59, y: 13))
            leaf.closeSubpath()
            ctx.addPath(leaf)
            ctx.fillPath()

            // 3. Minimalist negative-space facial features
            ctx.setBlendMode(.clear)
            ctx.setLineCap(.round)
            ctx.setLineJoin(.round)

            // Sleepy closed eyes
            let leftEye = CGMutablePath()
            leftEye.move(to: CGPoint(x: 23, y: 54))
            leftEye.addQuadCurve(to: CGPoint(x: 36, y: 56), control: CGPoint(x: 29, y: 59.5))
            ctx.addPath(leftEye)
            ctx.setLineWidth(5.2)
            ctx.strokePath()

            let rightEye = CGMutablePath()
            rightEye.move(to: CGPoint(x: 77, y: 54))
            rightEye.addQuadCurve(to: CGPoint(x: 64, y: 56), control: CGPoint(x: 71, y: 59.5))
            ctx.addPath(rightEye)
            ctx.setLineWidth(5.2)
            ctx.strokePath()

            // Snout / mouth
            let mouth = CGMutablePath()
            mouth.move(to: CGPoint(x: 50, y: 69))
            mouth.addLine(to: CGPoint(x: 50, y: 79))
            mouth.move(to: CGPoint(x: 50, y: 79))
            mouth.addQuadCurve(to: CGPoint(x: 39, y: 81.5), control: CGPoint(x: 45, y: 85.5))
            mouth.move(to: CGPoint(x: 50, y: 79))
            mouth.addQuadCurve(to: CGPoint(x: 61, y: 81.5), control: CGPoint(x: 55, y: 85.5))
            ctx.addPath(mouth)
            ctx.setLineWidth(4.8)
            ctx.strokePath()

            // Nostrils
            ctx.fillEllipse(in: CGRect(x: 40.5, y: 63.5, width: 5.5, height: 4.5))
            ctx.fillEllipse(in: CGRect(x: 54.0, y: 63.5, width: 5.5, height: 4.5))

            ctx.restoreGState()
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = "Capy Shuttle"
        return image
    }

    private func setupKeyboardShortcuts() {
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self = self else { return event }

            let isEditingText = (self.window.firstResponder is NSTextView)
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)

            if flags == .command && event.charactersIgnoringModifiers?.lowercased() == "r" {
                self.store.reload(flushDaemon: true, jumpToLatest: true)
                self.store.showToast("已同步")
                return nil
            }

            if flags == .command && event.charactersIgnoringModifiers == "," {
                self.store.showSettings = true
                return nil
            }

            if event.keyCode == 53 { // Escape
                self.window.orderOut(nil)
                return nil
            }

            if !isEditingText {
                switch event.keyCode {
                case 123: // Left Arrow
                    if flags.contains(.shift) {
                        self.store.stepSession(delta: -1)
                    } else {
                        self.store.stepFrame(delta: -1)
                    }
                    return nil
                case 124: // Right Arrow
                    if flags.contains(.shift) {
                        self.store.stepSession(delta: 1)
                    } else {
                        self.store.stepFrame(delta: 1)
                    }
                    return nil
                case 49: // Spacebar
                    self.store.togglePlayback()
                    return nil
                default:
                    break
                }
            }
            return event
        }
    }

    @objc private func showAndRefresh() {
        store.reload(flushDaemon: true, jumpToLatest: true)
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    @objc private func refreshOnly() {
        store.reload(flushDaemon: true, jumpToLatest: true)
        store.showToast("已同步")
    }

    @objc private func openSettings() {
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        store.showSettings = true
    }

    @objc private func quitApp() {
        NSApp.terminate(nil)
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        showAndRefresh()
        return true
    }
}

@main
struct CapyShuttleMain {
    static func main() {
        let app = NSApplication.shared
        let delegate = ShuttleAppDelegate()
        app.delegate = delegate
        app.run()
    }
}
