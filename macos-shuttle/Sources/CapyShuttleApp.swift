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
                    Spacer(minLength: 68) // Leave room for the macOS window controls.

                    // Minimal Search Field
                    HStack(spacing: 6) {
                        Image(systemName: "magnifyingglass")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundColor(.secondary.opacity(0.7))
                        TextField("Search…", text: $store.searchQuery)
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

                    DatePickerControlView(store: store)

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
                    .help(showInspector ? "Hide Inspector" : "Show OCR Inspector")

                    Button(action: {
                        store.isFloatingAlwaysOnTop.toggle()
                        onToggleFloating(store.isFloatingAlwaysOnTop)
                    }) {
                        Image(systemName: store.isFloatingAlwaysOnTop ? "pin.fill" : "pin")
                            .font(.system(size: 11))
                            .foregroundColor(store.isFloatingAlwaysOnTop ? .accentColor : .secondary.opacity(0.7))
                    }
                    .buttonStyle(.borderless)
                    .help(store.isFloatingAlwaysOnTop ? "Unpin Window" : "Pin Window on Top")

                    Button(action: {
                        store.reload(flushDaemon: true, jumpToLatest: true)
                    }) {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 11))
                            .foregroundColor(.secondary)
                    }
                    .buttonStyle(.borderless)
                    .help("Sync latest records (⌘R)")
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)

                Divider().opacity(0.45)

                if store.isReloading {
                    ProgressView("Loading history…")
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if store.reloadFailed {
                    ContentUnavailableView("Couldn’t load history", systemImage: "lock",
                        description: Text("Check Capy and Keychain access, then press ⌘R to retry."))
                } else {
                    timelineAndViewer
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
                    .padding(.bottom, 82)
                    .transition(.opacity)
            }
        }
        .frame(minWidth: 860, minHeight: 580)
    }

    @ViewBuilder
    private var timelineAndViewer: some View {
        TimelineRibbonView(store: store)

        Divider().opacity(0.45)

        // Main Content: Full-bleed Visual Frame + Optional Minimalist Inspector
        if showInspector {
            HSplitView {
                FrameViewerView(store: store)
                    .frame(minWidth: 560, maxWidth: .infinity, maxHeight: .infinity)

                InspectorPanelView(store: store)
                    .frame(minWidth: 300, idealWidth: 380, maxWidth: 680, maxHeight: .infinity)
            }
        } else {
            FrameViewerView(store: store)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

// MARK: - AppDelegate

final class ShuttleAppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private var window: NSWindow!
    private lazy var store = ShuttleStore()
    private var keyMonitor: Any?

    func applicationDidFinishLaunching(_ notification: Notification) {
        showAndRefresh()
        let env = ProcessInfo.processInfo.environment
        if let rawSid = env["CAPY_TARGET_SESSION"], let sid = Int64(rawSid) {
            let fid = env["CAPY_TARGET_FRAME"].flatMap { Int64($0) }
            store.openDeepLink(sessionId: sid, frameId: fid)
        }
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            guard url.scheme?.lowercased() == "capy" else { continue }
            if let (sid, fid) = Self.parseDeepLink(url) {
                showAndRefresh()
                store.openDeepLink(sessionId: sid, frameId: fid)
                return
            }
        }
    }

    /// Parse `capy://session/<session_id>[?frame=<frame_id>]`.
    static func parseDeepLink(_ url: URL) -> (Int64, Int64?)? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false) else {
            return nil
        }
        let host = components.host?.lowercased() ?? ""
        let pathParts = components.path.split(separator: "/").map(String.init)
        let sidStr: String?
        if host == "session", let first = pathParts.first {
            sidStr = first
        } else if pathParts.count >= 2, pathParts[0].lowercased() == "session" {
            sidStr = pathParts[1]
        } else {
            sidStr = nil
        }
        guard let sidStr, let sid = Int64(sidStr), sid > 0 else { return nil }
        let fid = components.queryItems?
            .first(where: { $0.name == "frame" })?
            .value
            .flatMap { Int64($0) }
            .flatMap { $0 > 0 ? $0 : nil }
        return (sid, fid)
    }

    private func setPinned(_ pinned: Bool) {
        window.level = pinned ? .floating : .normal
        window.collectionBehavior = pinned ? [.canJoinAllSpaces, .fullScreenAuxiliary] : []
    }

    private func createWindow() {
        let contentView = ShuttleRootView(store: store) { [weak self] floating in
            self?.setPinned(floating)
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
        win.isReleasedWhenClosed = false
        win.backgroundColor = .clear
        win.isOpaque = false
        win.delegate = self
        win.contentViewController = hosting
        win.center()
        self.window = win
        setPinned(store.isFloatingAlwaysOnTop)
        setupKeyboardShortcuts()
    }

    private func setupKeyboardShortcuts() {
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self = self else { return event }

            let isEditingText = (self.window.firstResponder is NSTextView)
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)

            if flags == .command && ["q", "w"].contains(event.charactersIgnoringModifiers?.lowercased() ?? "") {
                NSApp.terminate(nil)
                return nil
            }

            if flags == .command && event.charactersIgnoringModifiers?.lowercased() == "r" {
                self.store.reload(flushDaemon: true, jumpToLatest: true)
                return nil
            }

            if (flags == .command || flags == [.command, .shift]),
               let ch = event.charactersIgnoringModifiers,
               (ch == "=" || ch == "+") {
                self.store.zoomIn()
                return nil
            }

            if flags == .command && event.charactersIgnoringModifiers == "-" {
                self.store.zoomOut()
                return nil
            }

            if flags == .command && event.charactersIgnoringModifiers == "0" {
                withAnimation(.easeOut(duration: 0.16)) {
                    self.store.resetZoom()
                }
                return nil
            }

            if event.keyCode == 53 { // Escape
                if self.store.isZoomed {
                    withAnimation(.easeOut(duration: 0.16)) {
                        self.store.resetZoom()
                    }
                } else {
                    self.window.performClose(nil)
                }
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

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    private func showAndRefresh() {
        NSApp.setActivationPolicy(.regular)
        if window == nil { createWindow() }
        else { store.reload(flushDaemon: true, jumpToLatest: true) }
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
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
