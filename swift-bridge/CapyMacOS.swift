import Foundation
import AppKit
import CoreGraphics
import CoreMedia
import ApplicationServices
import Vision
import ScreenCaptureKit
import ImageIO
import UniformTypeIdentifiers
import Security
import CryptoKit

@_cdecl("capy_daemon_menu_running")
public func capy_daemon_menu_running() -> Bool {
    !NSRunningApplication.runningApplications(withBundleIdentifier: "com.capy.daemon.menu").isEmpty
}

// MARK: - Data Models for JSON FFI

private struct PermissionStatus: Codable {
    let screen_capture: Bool
    let accessibility: Bool
}

private struct ContextSnapshot: Codable {
    let is_locked: Bool
    let idle_seconds: Double
    let app_bundle_id: String
    let app_name: String
    let window_title: String?
    let url: String?
    let document_path: String?
    let is_incognito: Bool
    let is_fullscreen: Bool
    let window_bounds: [Double]?
}

struct OcrBoxPayload: Codable {
    let text: String
    let x: Float
    let y: Float
    let w: Float
    let h: Float
    let confidence: Float
}

private struct CaptureFrameResponse: Codable {
    let status: String
    let diff_ratio: Double
    let width: Int
    let height: Int
    let boxes: [OcrBoxPayload]
    let error: String?
}

private struct KeychainKeyResponse: Codable {
    let ok: Bool
    let key_hex: String?
    let created: Bool
    let error: String?
    var interaction_required: Bool? = nil
}

// MARK: - Sampling state (serialized on capyd's capture thread)

private var stageTimes = [UInt64](repeating: 0, count: 5)
private var activeWindow: CaptureWindow?
private var activePID: pid_t = 0
private var activeBundle = ""

private func timed<T>(_ index: Int, _ action: () -> T) -> T {
    let start = DispatchTime.now().uptimeNanoseconds
    defer { stageTimes[index] = max(1, (DispatchTime.now().uptimeNanoseconds - start) / 1000) }
    return action()
}

@_cdecl("capy_timings")
public func capyTimings(_ out: UnsafeMutablePointer<UInt64>) {
    for i in stageTimes.indices { out[i] = stageTimes[i] }
}

@_cdecl("capy_window_id")
public func capyWindowID() -> UInt32 { activeWindow?.id ?? 0 }

@_cdecl("capy_idle_state")
public func capyIdleState() -> Double {
    autoreleasepool { isScreenLockedOrAsleep() ? -1 : systemIdleSeconds() }
}

private func makeCString<T: Encodable>(_ value: T) -> UnsafeMutablePointer<CChar>? {
    let encoder = JSONEncoder()
    guard let data = try? encoder.encode(value),
          let jsonString = String(data: data, encoding: .utf8) else {
        return nil
    }
    return strdup(jsonString)
}

private func isScreenLockedOrAsleep() -> Bool {
    let mainDisplay = CGMainDisplayID()
    if CGDisplayIsAsleep(mainDisplay) != 0 {
        return true
    }
    if let dict = CGSessionCopyCurrentDictionary() as? [String: Any] {
        if let locked = dict["CGSSessionScreenIsLocked"] as? Bool, locked {
            return true
        }
        if let onConsole = dict["kCGSSessionOnConsoleKey"] as? Bool, !onConsole {
            return true
        }
    }
    return false
}

private func systemIdleSeconds() -> Double {
    guard let anyEvent = CGEventType(rawValue: UInt32.max) else {
        return 0.0
    }
    let secs = CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: anyEvent)
    if secs.isNaN || secs.isInfinite || secs < 0 {
        return 0.0
    }
    return secs
}

private let ignoredOverlayOwners: Set<String> = [
    "Window Server",
    "Dock",
    "Control Center",
    "Notification Center",
    "SystemUIServer",
    "Spotlight",
    "TextInputMenuAgent",
    "TextInputSwitcher",
    "Wallpaper"
]

private let minimumCaptureSize: CGFloat = 120

// WindowServer lists auxiliary surfaces as peers of the document. In particular,
// fullscreen Chromium puts its toolbar and an untitled backing strip first.
struct CaptureWindow {
    let id: CGWindowID
    let pid: pid_t
    let rect: CGRect
    let title: String?
    private let fullscreenChromium: Bool

    init?(windows: [[String: Any]], frontPID: pid_t, bundle: String,
          focusedBounds: CGRect?, fullscreen: Bool) {
        guard frontPID > 0 else { return nil }
        let chromium = chromiumBundles.contains(bundle)
        if chromium && fullscreen && focusedBounds == nil { return nil }
        for win in windows {
            guard win[kCGWindowOwnerPID as String] as? pid_t == frontPID,
                  win[kCGWindowLayer as String] as? Int == 0,
                  (win[kCGWindowAlpha as String] as? Double ?? 1) > 0.01,
                  !ignoredOverlayOwners.contains(win[kCGWindowOwnerName as String] as? String ?? ""),
                  let bounds = win[kCGWindowBounds as String] as? NSDictionary,
                  let frame = CGRect(dictionaryRepresentation: bounds),
                  frame.width >= minimumCaptureSize, frame.height >= minimumCaptureSize,
                  focusedBounds == nil || focusedBounds == frame else { continue }
            guard let number = win[kCGWindowNumber as String] as? CGWindowID, number != 0 else { return nil }
            id = number
            pid = frontPID
            rect = frame
            title = win[kCGWindowName as String] as? String
            fullscreenChromium = chromium && fullscreen
            return
        }
        return nil
    }

    func verifiedRegion(windows: [[String: Any]], displays: [CGRect], allowMenuCrop: Bool) -> CGRect? {
        guard let index = windows.firstIndex(where: { $0[kCGWindowNumber as String] as? CGWindowID == id }),
              windows[index][kCGWindowOwnerPID as String] as? pid_t == pid,
              windows[index][kCGWindowLayer as String] as? Int == 0,
              (windows[index][kCGWindowAlpha as String] as? Double ?? 1) > 0.01,
              let bounds = windows[index][kCGWindowBounds as String] as? NSDictionary,
              CGRect(dictionaryRepresentation: bounds) == rect else { return nil }
        return captureRegion(rect, displays: displays, above: windows[..<index], allowMenuCrop: allowMenuCrop,
                             fullscreenChromiumPID: fullscreenChromium ? pid : nil)
    }

    var fillsDisplay: Bool {
        var display = CGDirectDisplayID()
        var count: UInt32 = 0
        guard CGGetDisplaysWithRect(rect, 1, &display, &count) == .success, count > 0 else { return false }
        let screen = CGDisplayBounds(display)
        return rect.width >= screen.width - 2 && rect.height >= screen.height - 2
    }
}

private func focusedWindowBounds(_ window: AXUIElement) -> CGRect? {
    var position: CFTypeRef?
    var size: CFTypeRef?
    var origin = CGPoint.zero
    var extent = CGSize.zero
    guard AXUIElementCopyAttributeValue(window, kAXPositionAttribute as CFString, &position) == .success,
          AXUIElementCopyAttributeValue(window, kAXSizeAttribute as CFString, &size) == .success,
          let position, let size, CFGetTypeID(position) == AXValueGetTypeID(), CFGetTypeID(size) == AXValueGetTypeID(),
          AXValueGetValue(position as! AXValue, .cgPoint, &origin),
          AXValueGetValue(size as! AXValue, .cgSize, &extent) else { return nil }
    return CGRect(origin: origin, size: extent)
}

private func queryAccessibilityWindowDetails(pid: pid_t) -> (
    title: String?, docPath: String?, url: String?, isFullscreen: Bool?, bounds: CGRect?
) {
    guard pid > 0, AXIsProcessTrusted() else {
        return (nil, nil, nil, nil, nil)
    }
    let appElem = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(appElem, 0.05)
    var focusedWinRef: CFTypeRef?
    let err = AXUIElementCopyAttributeValue(appElem, kAXFocusedWindowAttribute as CFString, &focusedWinRef)
    guard err == .success, let focusedWin = focusedWinRef else {
        return (nil, nil, nil, nil, nil)
    }
    let winElem = focusedWin as! AXUIElement

    var title: String?
    var titleRef: CFTypeRef?
    if AXUIElementCopyAttributeValue(winElem, kAXTitleAttribute as CFString, &titleRef) == .success,
       let t = titleRef as? String, !t.isEmpty {
        title = t
    }

    var docPath: String?
    var docRef: CFTypeRef?
    if AXUIElementCopyAttributeValue(winElem, kAXDocumentAttribute as CFString, &docRef) == .success,
       let d = docRef as? String, !d.isEmpty {
        docPath = d
    }

    var isFull: Bool?
    var fullRef: CFTypeRef?
    if AXUIElementCopyAttributeValue(winElem, "AXFullScreen" as CFString, &fullRef) == .success,
       let f = fullRef as? Bool {
        isFull = f
    }

    var foundUrl: String?
    if let d = docPath, (d.hasPrefix("http://") || d.hasPrefix("https://")) {
        foundUrl = d
    } else if isBrowserApp(activeBundle) {
        var visited = 0
        foundUrl = findUrlInAXTree(element: winElem, depth: 0, visited: &visited)
    }

    let bounds = chromiumBundles.contains(activeBundle) ? focusedWindowBounds(winElem) : nil
    return (title, docPath, foundUrl, isFull, bounds)
}

private func findUrlInAXTree(element: AXUIElement, depth: Int, visited: inout Int) -> String? {
    if depth > 5 || visited > 80 {
        return nil
    }
    visited += 1

    var roleRef: CFTypeRef?
    let role = (AXUIElementCopyAttributeValue(element, kAXRoleAttribute as CFString, &roleRef) == .success)
        ? (roleRef as? String ?? "")
        : ""

    if role == (kAXTextFieldRole as String) || role == "AXComboBox" || role == "AXWebArea" {
        if role == "AXWebArea" {
            var urlRef: CFTypeRef?
            if AXUIElementCopyAttributeValue(element, "AXURL" as CFString, &urlRef) == .success {
                if let u = urlRef as? URL {
                    return u.absoluteString
                }
                if let s = urlRef as? String, !s.isEmpty {
                    return s
                }
            }
        }
    }

    var childrenRef: CFTypeRef?
    if AXUIElementCopyAttributeValue(element, kAXChildrenAttribute as CFString, &childrenRef) == .success,
       let children = childrenRef as? [AXUIElement] {
        for child in children.prefix(12) {
            if let hit = findUrlInAXTree(element: child, depth: depth + 1, visited: &visited) {
                return hit
            }
        }
    }
    return nil
}

private let chromiumBundles: Set<String> = [
    "com.google.Chrome",
    "com.google.Chrome.canary",
    "com.brave.Browser",
    "com.microsoft.edgemac",
    "com.vivaldi.Vivaldi",
    "com.operasoftware.Opera"
]

private func titleIndicatesIncognito(_ title: String?) -> Bool {
    guard let t = title?.lowercased(), !t.isEmpty else {
        return false
    }
    let markers = [
        "(incognito)",
        "- incognito",
        "private browsing",
        "[inprivate]",
        "- inprivate",
        "private window"
    ]
    for m in markers {
        if t.contains(m) {
            return true
        }
    }
    return false
}

private func queryBrowserViaAppleScript(bundleId: String, windowTitle: String?) -> (url: String?, isIncognito: Bool) {
    var scriptSource: String?
    if chromiumBundles.contains(bundleId) {
        scriptSource = """
        tell application id "\(bundleId)"
            if (count of windows) > 0 then
                set winMode to (mode of front window as string)
                set tabUrl to (URL of active tab of front window as string)
                return winMode & "\\n" & tabUrl
            end if
        end tell
        """
    } else if bundleId == "company.thebrowser.Browser" {
        scriptSource = """
        tell application id "company.thebrowser.Browser"
            if (count of windows) > 0 then
                set isIncog to (incognito of front window as string)
                set tabUrl to (URL of active tab of front window as string)
                return isIncog & "\\n" & tabUrl
            end if
        end tell
        """
    } else if bundleId == "com.apple.Safari" || bundleId == "com.apple.SafariTechnologyPreview" {
        scriptSource = """
        tell application id "\(bundleId)"
            if (count of windows) > 0 then
                set tabUrl to (URL of current tab of front window as string)
                return "normal\\n" & tabUrl
            end if
        end tell
        """
    }

    var resolvedUrl: String? = nil
    var resolvedIncognito = titleIndicatesIncognito(windowTitle)

    if let src = scriptSource, let script = NSAppleScript(source: src) {
        var errDict: NSDictionary?
        let descriptor = script.executeAndReturnError(&errDict)
        if errDict == nil, let str = descriptor.stringValue {
            let parts = str.components(separatedBy: "\n")
            if parts.count >= 2 {
                let modeStr = parts[0].trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if modeStr == "incognito" || modeStr == "true" || modeStr == "private" {
                    resolvedIncognito = true
                }
                let u = parts[1].trimmingCharacters(in: .whitespacesAndNewlines)
                if !u.isEmpty && u != "missing value" {
                    resolvedUrl = u
                }
            }
        }
    }

    return (resolvedUrl, resolvedIncognito)
}

// AppKit uses a bottom-left origin. WindowServer measures down from the
// primary display's top edge, including negative Y on displays above it.
func windowServerRect(_ frame: CGRect, primaryHeight: CGFloat) -> CGRect {
    CGRect(x: frame.minX, y: primaryHeight - frame.maxY, width: frame.width, height: frame.height)
}

private func systemDockWorkArea(pid: pid_t, bounds: CGRect) -> CGRect? {
    guard let owner = NSRunningApplication(processIdentifier: pid),
          owner.bundleIdentifier == "com.apple.dock",
          owner.bundleURL?.path == "/System/Library/CoreServices/Dock.app" else { return nil }
    let height = CGDisplayBounds(CGMainDisplayID()).height
    guard let screen = NSScreen.screens.first(where: {
        windowServerRect($0.frame, primaryHeight: height) == bounds
    }) else { return nil }
    return windowServerRect(screen.visibleFrame, primaryHeight: height)
}

func isWindowObscured(_ target: CGRect, by windows: ArraySlice<[String: Any]>,
                      dockWorkArea: (pid_t, CGRect) -> CGRect? = systemDockWorkArea) -> Bool {
    for win in windows {
        let layer = win[kCGWindowLayer as String] as? Int ?? 0
        guard layer >= 0, (win[kCGWindowAlpha as String] as? Double ?? 1) > 0.01,
              let bounds = win[kCGWindowBounds as String] as? NSDictionary,
              let rect = CGRect(dictionaryRepresentation: bounds), rect.intersects(target) else { continue }
        // WindowServer publishes the pointer as a separate window on some
        // desktops. It is excluded by both single-window capture backends.
        if layer == CGWindowLevelForKey(.cursorWindow),
           win[kCGWindowOwnerName as String] as? String == "Window Server",
           win[kCGWindowName as String] as? String == "Cursor" { continue }
        // The system Dock can report a display-sized backing window. Only
        // exempt its usable desktop area, never other panels or app windows.
        if layer == CGWindowLevelForKey(.dockWindow),
           win[kCGWindowName as String] as? String == "Dock",
           let pid = win[kCGWindowOwnerPID as String] as? pid_t,
           let area = dockWorkArea(pid, rect), area.contains(target) { continue }
        return true
    }
    return false
}

// Only a verified system strip spanning an entire edge may reduce the
// capture area. Interior holes and unrelated panels must never be bypassed.
private func trimmingEdge(_ rect: CGRect, coveredBy strip: CGRect) -> CGRect {
    let overlap = rect.intersection(strip)
    guard !overlap.isEmpty else { return rect }
    if overlap.width == rect.width {
        if overlap.minY == rect.minY {
            return rect.divided(atDistance: overlap.height, from: .minYEdge).remainder
        }
        if overlap.maxY == rect.maxY {
            return rect.divided(atDistance: overlap.height, from: .maxYEdge).remainder
        }
    }
    if overlap.height == rect.height {
        if overlap.minX == rect.minX {
            return rect.divided(atDistance: overlap.width, from: .minXEdge).remainder
        }
        if overlap.maxX == rect.maxX {
            return rect.divided(atDistance: overlap.width, from: .maxXEdge).remainder
        }
    }
    return rect
}

func captureRegion(_ rect: CGRect, displays: [CGRect], above: ArraySlice<[String: Any]>,
                   allowMenuCrop: Bool, fullscreenChromiumPID: pid_t? = nil,
                   dockWorkArea: (pid_t, CGRect) -> CGRect? = systemDockWorkArea) -> CGRect? {
    var region = rect
    if allowMenuCrop {
        for win in above {
            guard let layer = win[kCGWindowLayer as String] as? Int,
                  layer == CGWindowLevelForKey(.mainMenuWindow) || layer == CGWindowLevelForKey(.dockWindow)
                    || (layer == 0 && fullscreenChromiumPID != nil),
                  (win[kCGWindowAlpha as String] as? Double ?? 1) > 0.01,
                  let bounds = win[kCGWindowBounds as String] as? NSDictionary,
                  let bar = CGRect(dictionaryRepresentation: bounds), bar.intersects(region) else { continue }
            // Only trim the focused browser's untitled display-wide top strip.
            // The final occlusion check still rejects any remaining overlap.
            if layer == 0, let pid = fullscreenChromiumPID,
               win[kCGWindowOwnerPID as String] as? pid_t == pid,
               (win[kCGWindowName as String] as? String ?? "").isEmpty,
               displays.contains(where: { screen in
                   screen.contains(rect) && screen.contains(bar) && rect.width == screen.width &&
                   rect.maxY == screen.maxY && bar.width == screen.width &&
                   bar.minY == screen.minY && bar.minY < rect.minY
               }) {
                region = trimmingEdge(region, coveredBy: bar)
            } else if layer == CGWindowLevelForKey(.mainMenuWindow),
               win[kCGWindowOwnerName as String] as? String == "Window Server",
               win[kCGWindowName as String] as? String == "Menubar",
               displays.contains(where: { $0.minY == bar.minY && $0.contains(bar) }) {
                region = trimmingEdge(region, coveredBy: bar)
            } else if layer == CGWindowLevelForKey(.dockWindow),
                      win[kCGWindowName as String] as? String == "Dock",
                      let pid = win[kCGWindowOwnerPID as String] as? pid_t,
                      displays.contains(bar), let area = dockWorkArea(pid, bar),
                      !area.isEmpty, bar.contains(area), !area.contains(region) {
                // The Dock can sit on either side or along the bottom. The
                // work area is in global coordinates, including negative origins.
                for (edge, distance) in [(CGRectEdge.minXEdge, area.minX - bar.minX),
                                         (.maxXEdge, bar.maxX - area.maxX),
                                         (.minYEdge, area.minY - bar.minY),
                                         (.maxYEdge, bar.maxY - area.maxY)] where distance > 0 {
                    region = trimmingEdge(region, coveredBy: bar.divided(atDistance: distance, from: edge).slice)
                }
            }
        }
    }
    guard region.width >= minimumCaptureSize, region.height >= minimumCaptureSize,
          displays.contains(where: { $0.contains(region) }),
          !isWindowObscured(region, by: above, dockWorkArea: dockWorkArea) else { return nil }
    return region
}

// Only the frontmost, on-screen window can be sampled. Reject overlap
// instead of reading hidden text or pixels from an unrelated window.
private func verifiedWindow(_ expected: CGRect? = nil, allowMenuCrop: Bool = false) -> CGRect? {
    guard let window = activeWindow, !isScreenLockedOrAsleep(),
          NSWorkspace.shared.frontmostApplication?.processIdentifier == window.pid,
          expected == nil || expected == window.rect,
          let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly,.excludeDesktopElements],
                kCGNullWindowID) as? [[String:Any]] else { return nil }
    var displays = [CGDirectDisplayID](repeating: 0, count: 16)
    var count: UInt32 = 0
    guard CGGetDisplaysWithRect(window.rect, 16, &displays, &count) == .success else { return nil }
    return window.verifiedRegion(windows: windows, displays: displays.prefix(Int(count)).map(CGDisplayBounds),
                                 allowMenuCrop: allowMenuCrop)
}

private func isBrowserApp(_ id: String) -> Bool {
    chromiumBundles.contains(id) || ["company.thebrowser.Browser","com.apple.Safari",
        "com.apple.SafariTechnologyPreview","org.mozilla.firefox","app.zen-browser.zen"].contains(id)
}

struct VisibleLine: Encodable {
    let text: String
    let rect: [Float]?
    let coverage_safe: Bool
}

private struct VisibleLayout: Encodable {
    let start, length: Int
    let lines: [VisibleLine]
}

private struct LayoutResponse: Encodable {
    let status = "layout"
    let text: VisibleLayout
}

// TextEdit must pass verifiedWindow without any cropping. Normalization then
// commutes with the whole-window downscale on both capture backends.
func normalizedTextBounds(_ bounds: CGRect, in window: CGRect) -> [Float]? {
    guard window.width > 0, window.height > 0, bounds.width > 0, bounds.height > 0,
          window.contains(bounds) else { return nil }
    return [Float((bounds.minX - window.minX) / window.width),
            Float((bounds.minY - window.minY) / window.height),
            Float(bounds.width / window.width), Float(bounds.height / window.height)]
}

// Only slice the already authorized visible string. AX range offsets count
// UTF-16 units, which differ from Swift Character and UTF-8 byte offsets.
func visibleRows(_ text: String, start: Int, window: CGRect,
                 lineAt: (Int) -> CFRange?, boundsFor: (CFRange) -> CGRect?) -> [VisibleLine]? {
    let source = text as NSString
    guard start >= 0, start <= Int.max - source.length else { return nil }
    var rows = [VisibleLine]()
    var pos = 0
    while pos < source.length {
        guard rows.count < 64 else { return nil }
        let range = lineAt(start + pos)
        var logicalEnd = 0, contentEnd = 0
        source.getLineStart(nil, end: &logicalEnd, contentsEnd: &contentEnd,
                            for: NSRange(location: pos, length: 0))
        var end = logicalEnd
        if let range {
            guard range.location >= 0, range.location <= start + pos, range.length > 0,
                  range.location <= Int.max - range.length else { return nil }
            end = min(end, range.location + range.length - start)
            // Providers differ on whether the line terminator is included.
            if end == contentEnd { end = logicalEnd }
        }
        guard end > pos, end <= source.length else { return nil }
        let length = min(contentEnd, end) - pos
        guard length >= 0, let slice = Range(NSRange(location: pos, length: length), in: text)
        else { return nil }
        let value = String(text[slice])
        var rect: [Float]?
        if length > 0, let bounds = boundsFor(CFRange(location: start + pos, length: length)) {
            // Never attach clipped geometry to the full text of a partial row.
            guard let normalized = normalizedTextBounds(bounds, in: window) else { return nil }
            rect = normalized
        }
        let complete = range.map { $0.location == start + pos &&
            $0.location + $0.length <= start + source.length } ?? false
        rows.append(VisibleLine(text: value, rect: rect, coverage_safe:
            complete && rect != nil && !value.contains("\u{fffc}") && !value.trimmingCharacters(in: .whitespaces).isEmpty))
        pos = end
    }
    return rows
}

// Pilot only with TextEdit. Never fetch AXValue (the entire document).
@_cdecl("capy_visible_text")
public func capyVisibleText(_ spatial: Bool) -> UnsafeMutablePointer<CChar>? {
    autoreleasepool {
        func result(_ status: String, _ text: String? = nil) -> UnsafeMutablePointer<CChar>? {
            var response = ["status": status]
            if let text { response["text"] = text }
            return makeCString(response)
        }
        guard activeBundle == "com.apple.TextEdit", AXIsProcessTrusted() else { return result("unavailable") }
        guard let rect = verifiedWindow() else { return result("blocked") }
        let deadline = DispatchTime.now().uptimeNanoseconds + 100_000_000
        let app = AXUIElementCreateApplication(activePID)
        AXUIElementSetMessagingTimeout(app, 0.05)
        func get(_ node: AXUIElement, _ name: String) -> CFTypeRef? {
            var ref: CFTypeRef?
            if DispatchTime.now().uptimeNanoseconds >= deadline { return nil }
            guard AXUIElementCopyAttributeValue(node, name as CFString, &ref) == .success else { return nil }
            return ref
        }
        guard let ref = get(app, kAXFocusedUIElementAttribute), CFGetTypeID(ref) == AXUIElementGetTypeID()
        else { return result("blocked") }
        let node = ref as! AXUIElement
        AXUIElementSetMessagingTimeout(node, 0.05)
        guard get(node,kAXRoleAttribute) as? String == kAXTextAreaRole,
              get(node,kAXSubroleAttribute) as? String != kAXSecureTextFieldSubrole,
              get(node,kAXFocusedAttribute) as? Bool == true,
              let win = get(node,kAXWindowAttribute), let focus = get(app,kAXFocusedWindowAttribute),
              CFEqual(win, focus), CFGetTypeID(win) == AXUIElementGetTypeID() else { return result("blocked") }
        let window = win as! AXUIElement
        var pos = CGPoint.zero
        var size = CGSize.zero
        guard let p = get(window,kAXPositionAttribute), CFGetTypeID(p) == AXValueGetTypeID(),
              let z = get(window,kAXSizeAttribute), CFGetTypeID(z) == AXValueGetTypeID(),
              AXValueGetValue(p as! AXValue,.cgPoint,&pos), AXValueGetValue(z as! AXValue,.cgSize,&size),
              CGRect(origin:pos,size:size).equalTo(rect) else { return result("blocked") }
        guard let val = get(node,kAXVisibleCharacterRangeAttribute), CFGetTypeID(val) == AXValueGetTypeID() else {
            return result(DispatchTime.now().uptimeNanoseconds >= deadline ? "timeout" : "unavailable")
        }
        var range = CFRange()
        guard AXValueGetValue(val as! AXValue,.cfRange,&range), range.location >= 0,
              range.length > 0, range.length <= 16384, range.location <= Int.max - range.length
        else { return result("unavailable") }
        var content: CFTypeRef?
        let err = AXUIElementCopyParameterizedAttributeValue(node, kAXStringForRangeParameterizedAttribute as CFString, val, &content)
        guard DispatchTime.now().uptimeNanoseconds < deadline else { return result("timeout") }
        guard err == .success, let text = content as? String, !text.isEmpty,
              text.utf16.count <= range.length else { return result("blocked") }
        var layout: VisibleLayout?
        if spatial {
            func parameter(_ name: String, _ argument: CFTypeRef) -> CFTypeRef? {
                let now = DispatchTime.now().uptimeNanoseconds
                guard now < deadline else { return nil }
                AXUIElementSetMessagingTimeout(node, min(0.05, Float(deadline - now) / 1e9))
                var value: CFTypeRef?
                guard AXUIElementCopyParameterizedAttributeValue(node, name as CFString, argument, &value) == .success
                else { return nil }
                return value
            }
            func lineAt(_ index: Int) -> CFRange? {
                guard let number = parameter(kAXLineForIndexParameterizedAttribute, NSNumber(value: index)) as? NSNumber,
                      let ref = parameter(kAXRangeForLineParameterizedAttribute, number),
                      CFGetTypeID(ref) == AXValueGetTypeID() else { return nil }
                var r = CFRange()
                return AXValueGetValue(ref as! AXValue, .cfRange, &r) ? r : nil
            }
            func boundsFor(_ r: CFRange) -> CGRect? {
                var r = r, bounds = CGRect.zero
                guard let arg = AXValueCreate(.cfRange, &r),
                      let value = parameter(kAXBoundsForRangeParameterizedAttribute, arg),
                      CFGetTypeID(value) == AXValueGetTypeID(),
                      AXValueGetValue(value as! AXValue, .cgRect, &bounds) else { return nil }
                return bounds
            }
            if text.utf16.count == range.length,
               let lines = visibleRows(text, start: range.location, window: rect, lineAt: lineAt, boundsFor: boundsFor) {
                layout = VisibleLayout(start: range.location, length: range.length, lines: lines)
            }
            guard DispatchTime.now().uptimeNanoseconds < deadline else { return result("timeout") }
        }
        guard let current = get(node,kAXVisibleCharacterRangeAttribute), CFEqual(current,val),
              let focused = get(app,kAXFocusedUIElementAttribute), CFEqual(focused, node),
              verifiedWindow(rect) != nil else { return result("blocked") }
        if let layout { return makeCString(LayoutResponse(text: layout)) }
        if spatial { return result("unavailable") }
        return result("text", text)
    }
}

private func downscaleCGImageIfNeeded(_ image: CGImage, maxWidth: Int = 1600) -> CGImage {
    guard image.width > maxWidth else {
        return image
    }
    let scale = Double(maxWidth) / Double(image.width)
    let newW = maxWidth
    let newH = max(1, Int(Double(image.height) * scale))
    guard let colorSpace = image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB),
          let ctx = CGContext(
              data: nil,
              width: newW,
              height: newH,
              bitsPerComponent: 8,
              bytesPerRow: 0,
              space: colorSpace,
              bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
          ) else {
        return image
    }
    ctx.interpolationQuality = .medium
    ctx.draw(image, in: CGRect(x: 0, y: 0, width: newW, height: newH))
    return ctx.makeImage() ?? image
}

func cropWindowImage(_ image: CGImage, window: CGRect, region: CGRect) -> CGImage? {
    if window == region { return image }
    guard window.contains(region), !region.isEmpty, !window.isEmpty else { return nil }
    let scale = CGFloat(image.width) / window.width
    guard abs(CGFloat(image.height) - window.height * scale) <= 1 else { return nil }
    // Round each cropped edge inward and discard the boundary pixel before
    // OCR, diffing or storage. Keep uncropped edges pixel-exact.
    func inset(_ points: CGFloat) -> CGFloat { points > 0 ? ceil(points * scale) + 1 : 0 }
    let left = inset(region.minX - window.minX)
    let top = inset(region.minY - window.minY)
    let width = CGFloat(image.width) - left - inset(window.maxX - region.maxX)
    let height = CGFloat(image.height) - top - inset(window.maxY - region.maxY)
    guard width > 0, height > 0 else { return nil }
    return image.cropping(to: CGRect(x: left, y: top, width: width, height: height))
}

private func captureScreenCGImage(activeWindowRect: CGRect?, allowMenuCrop: Bool) -> CGImage? {
    guard let rect = activeWindowRect,
          let region = verifiedWindow(rect, allowMenuCrop: allowMenuCrop) else { return nil }
    guard let window = activeWindow else { return nil }
    let id = window.id
    let pid = window.pid
    if #available(macOS 15.0, *) {
        // A window filter can't silently expand to the whole display on crop failure.
        let sema = DispatchSemaphore(value: 0)
        var captured: CGImage?
        SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: true) { content, _ in
            guard let window = content?.windows.first(where: {
                $0.windowID == id && $0.owningApplication?.processID == pid && $0.isOnScreen
            }) else { sema.signal(); return }
            let filter = SCContentFilter(desktopIndependentWindow: window)
            let config = SCStreamConfiguration()
            config.width = min(1600, Int(rect.width * CGFloat(filter.pointPixelScale)))
            config.height = max(1, Int(CGFloat(config.width) * rect.height / rect.width))
            config.showsCursor = false
            config.capturesAudio = false
            config.ignoreShadowsSingleWindow = true
            SCScreenshotManager.captureImage(contentFilter: filter, configuration: config) { image, _ in
                captured = image
                sema.signal()
            }
        }
        guard sema.wait(timeout: .now() + .milliseconds(1500)) == .success, let captured else { return nil }
        return cropWindowImage(captured, window: rect, region: region)
    }
    guard let image = CGWindowListCreateImage(.null, .optionIncludingWindow, id, [.boundsIgnoreFraming,.bestResolution]),
          let cropped = cropWindowImage(image, window: rect, region: region)
        else { return nil }
    return downscaleCGImageIfNeeded(cropped, maxWidth: 1600)
}

private let lumaWidth = 256
private let lumaHeight = 144

func computeLumaSignature(image: CGImage) -> [UInt8]? {
    let width = lumaWidth
    let height = lumaHeight
    var pixels = [UInt8](repeating: 0, count: width * height)
    let colorSpace = CGColorSpaceCreateDeviceGray()

    let ok = pixels.withUnsafeMutableBytes { rawBuf -> Bool in
        guard let baseAddr = rawBuf.baseAddress,
              let ctx = CGContext(
                  data: baseAddr,
                  width: width,
                  height: height,
                  bitsPerComponent: 8,
                  bytesPerRow: width,
                  space: colorSpace,
                  bitmapInfo: CGImageAlphaInfo.none.rawValue
              ) else {
            return false
        }
        ctx.interpolationQuality = .low
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        return true
    }

    return ok ? pixels : nil
}

// Test localized changes against the last recognized image. A cursor
// affecting a single sample should not trigger a full Vision pass.
func compareLuma(_ current: [UInt8], previous: UnsafePointer<UInt8>) -> (ratio: Double, local: Bool) {
    precondition(current.count == lumaWidth * lumaHeight)
    // Overlap the 8x4 tiles by half in each direction. A small edit on
    // a grid corner should count just like an edit at the center.
    let cols = lumaWidth / 4 + 1
    var tiles = [UInt8](repeating: 0, count: cols * (lumaHeight / 2 + 1))
    var changed = 0
    var local = false
    for i in current.indices where abs(Int(current[i]) - Int(previous[i])) > 12 {
        changed += 1
        if !local {
            let tile = (i / (2 * lumaWidth)) * cols + (i % lumaWidth) / 4
            for row in 0...1 {
                let offset = tile + row * cols
                tiles[offset] += 1
                tiles[offset + 1] += 1
                if tiles[offset] >= 4 || tiles[offset + 1] >= 4 { local = true }
            }
        }
    }
    return (Double(changed) / Double(current.count), local)
}

private func bytesToHex(_ bytes: [UInt8]) -> String {
    var out = String()
    out.reserveCapacity(bytes.count * 2)
    for b in bytes {
        out.append(String(format: "%02x", b))
    }
    return out
}

// The buffer is borrowed for this synchronous call only. No unencrypted file URL
// is passed to ImageIO, including for MCP thumbnails.
public typealias CapyByteSink = @convention(c) (UnsafeMutableRawPointer, UnsafePointer<UInt8>, Int) -> Void

private func deliver(_ data: Data, _ context: UnsafeMutableRawPointer, _ sink: CapyByteSink) {
    data.withUnsafeBytes { bytes in
        if let p = bytes.bindMemory(to: UInt8.self).baseAddress {
            sink(context, p, bytes.count)
        }
    }
}

private func encodeImage(_ image: CGImage, type: UTType, quality: Double) -> Data? {
    let buffer = NSMutableData()
    guard let dest = CGImageDestinationCreateWithData(buffer, type.identifier as CFString, 1, nil) else { return nil }
    let options: [CFString: Any] = [kCGImageDestinationLossyCompressionQuality: quality]
    CGImageDestinationAddImage(dest, image, options as CFDictionary)
    guard CGImageDestinationFinalize(dest) else { return nil }
    return buffer as Data
}

@_cdecl("capy_media_key")
public func capy_media_key(_ input: UnsafePointer<UInt8>, _ output: UnsafeMutablePointer<UInt8>, _ audio: Bool) {
    let purpose = audio ? "capy/audio/aes-gcm/v1" : "capy/frame/aes-gcm/v1"
    let key = HKDF<SHA256>.deriveKey(inputKeyMaterial: SymmetricKey(data: Data(bytes: input, count: 32)),
                                     info: Data(purpose.utf8), outputByteCount: 32)
    key.withUnsafeBytes { output.update(from: $0.bindMemory(to: UInt8.self).baseAddress!, count: 32) }
}

// CryptoKit's combined representation includes a fresh 96-bit nonce and a 128-bit tag.
@_cdecl("capy_media_crypt")
public func capy_media_crypt(_ seal: Bool, _ rawKey: UnsafePointer<UInt8>,
                             _ aad: UnsafePointer<UInt8>, _ aadCount: Int,
                             _ input: UnsafePointer<UInt8>, _ count: Int,
                             _ context: UnsafeMutableRawPointer, _ sink: CapyByteSink) -> Bool {
    autoreleasepool {
        let key = SymmetricKey(data: Data(bytes: rawKey, count: 32))
        let associated = Data(bytes: aad, count: aadCount)
        let data = Data(bytes: input, count: count)
        do {
            if seal {
                guard let bytes = try AES.GCM.seal(data, using: key, authenticating: associated).combined else { return false }
                deliver(bytes, context, sink)
            } else {
                let box = try AES.GCM.SealedBox(combined: data)
                deliver(try AES.GCM.open(box, using: key, authenticating: associated), context, sink)
            }
            return true
        } catch { return false }
    }
}

@_cdecl("capy_frame_jpeg")
public func capy_frame_jpeg(_ input: UnsafePointer<UInt8>, _ count: Int, _ maxSize: UInt32, _ quality: UInt8,
                            _ context: UnsafeMutableRawPointer, _ sink: CapyByteSink) -> Bool {
    autoreleasepool {
        guard let src = CGImageSourceCreateWithData(Data(bytes: input, count: count) as CFData, nil) else { return false }
        let image: CGImage?
        if maxSize > 0 {
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: Int(maxSize)
            ]
            image = CGImageSourceCreateThumbnailAtIndex(src, 0, options as CFDictionary)
        } else {
            image = CGImageSourceCreateImageAtIndex(src, 0, nil)
        }
        guard let cg = image, let jpeg = encodeImage(cg, type: .jpeg, quality: Double(quality) / 100) else { return false }
        deliver(jpeg, context, sink)
        return true
    }
}

// Present high-contrast dark windows as dark glyphs on a light background.
// Gamma keeps antialiased strokes from thickening after inversion. Only
// Vision gets this buffer. Diffing and saved screenshots use the original.
private let darkOCRLevels = (0...255).map { UInt8(255 * sqrt(1 - Double($0) / 255)) }
private func ocrInput(_ image: CGImage, luma: [UInt8]) -> CGImage {
    guard !luma.isEmpty, luma.contains(where: { $0 > 180 }),
          luma.reduce(0, { $0 + ($1 < 64 ? 1 : 0) }) * 4 >= luma.count * 3
    else { return image }
    let w = image.width, h = image.height
    guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
                              bytesPerRow: w, space: CGColorSpaceCreateDeviceGray(),
                              bitmapInfo: CGImageAlphaInfo.none.rawValue),
          let pixels = ctx.data?.assumingMemoryBound(to: UInt8.self)
    else { return image }
    ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
    for i in 0..<(w*h) { pixels[i] = darkOCRLevels[Int(pixels[i])] }
    return ctx.makeImage() ?? image
}

func runVisionOCR(image: CGImage, useFastMode: Bool, luma: [UInt8]? = nil) -> [OcrBoxPayload] {
    var results: [OcrBoxPayload] = []

    let request = VNRecognizeTextRequest { req, _ in
        guard let observations = req.results as? [VNRecognizedTextObservation] else {
            return
        }
        results.reserveCapacity(observations.count)
        for obs in observations {
            guard let top = obs.topCandidates(1).first else {
                continue
            }
            let text = top.string.trimmingCharacters(in: .whitespacesAndNewlines)
            if text.isEmpty {
                continue
            }
            let bbox = obs.boundingBox
            // Convert Vision bottom-left normalized coordinates to top-left normalized [0, 1]
            let x = Float(bbox.origin.x)
            let y = Float(1.0 - bbox.origin.y - bbox.size.height)
            let w = Float(bbox.size.width)
            let h = Float(bbox.size.height)
            results.append(OcrBoxPayload(
                text: text,
                x: x,
                y: y,
                w: w,
                h: h,
                confidence: top.confidence
            ))
        }
    }

    // Note: macOS Vision `.fast` supports Latin/English only; `.accurate` is required for CJK (`zh-Hans`/`zh-Hant`).
    // Disabling NLP language correction + setting minimumTextHeight cuts `.accurate` CPU/RAM ~35% on crisp screen fonts.
    request.recognitionLevel = useFastMode ? .fast : .accurate
    request.usesLanguageCorrection = false
    // Do not discard ordinary terminal text simply because the window is tall.
    request.minimumTextHeight = min(0.012, 10 / Float(image.height))
    if !useFastMode {
        request.recognitionLanguages = ["zh-Hans", "zh-Hant", "en-US"]
    } else {
        request.recognitionLanguages = ["en-US"]
    }

    let input = useFastMode ? image : ocrInput(image, luma: luma ?? computeLumaSignature(image: image) ?? [])
    let handler = VNImageRequestHandler(cgImage: input, options: [:])
    try? handler.perform([request])
    return results
}

// Only the experimental Balanced path can crop OCR. Full needs complete Vision
// boxes for frame-level evidence. nil means rerun Vision on this same window.
func uncoveredRegions(_ image: CGImage, covered: [CGRect]) -> [CGRect]? {
    let w = image.width, h = image.height
    guard !covered.isEmpty, covered.count <= 64, w > 1, h > 1, w <= 4096, h <= 4096,
          w * h <= 4_000_000 else { return nil }
    let frame = CGRect(x: 0, y: 0, width: w, height: h)
    let unit = CGRect(x: 0, y: 0, width: 1, height: 1)
    var mask = [UInt8](repeating: 0, count: w * h)
    var margin = 8
    for r in covered {
        guard r.width > 0, r.height > 0, unit.contains(r) else { return nil }
        // Round inward. Pixels outside a proven text row remain candidates.
        let x0 = Int(ceil(r.minX * CGFloat(w))), x1 = Int(floor(r.maxX * CGFloat(w)))
        let y0 = Int(ceil(r.minY * CGFloat(h))), y1 = Int(floor(r.maxY * CGFloat(h)))
        guard x1 > x0, y1 > y0 else { return nil }
        margin = max(margin, (y1 - y0) / 2)
        for y in y0..<y1 {
            for x in x0..<x1 { mask[y*w+x] = 1 }
        }
    }
    // Compare adjacent RGB pixels, including across tile boundaries. Grayscale
    // alone misses text whose foreground and background have the same luma.
    guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
                              bytesPerRow: w*4, space: CGColorSpaceCreateDeviceRGB(),
                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
          let pixels = ctx.data?.assumingMemoryBound(to: UInt32.self) else { return nil }
    ctx.draw(image, in: frame)
    var bands: [CGRect] = []
    for top in stride(from: 0, to: h, by: 16) {
        var left = w, right = -1
        for y in top..<min(top+16, h) {
            for x in 0..<w {
                let i = y*w + x
                if mask[i] != 0 { continue }
                if (x > 0 && pixels[i-1] != pixels[i]) || (y > 0 && pixels[i-w] != pixels[i]) {
                    left = min(x, left)
                    right = max(x, right)
                }
            }
        }
        if right < left { continue }
        let block = CGRect(x: left, y: top, width: right-left+1, height: 16)
            .insetBy(dx: -CGFloat(margin), dy: -CGFloat(margin)).intersection(frame)
        // Keep bands disjoint so an observation never spans two OCR owners.
        if let last = bands.last, last.maxY >= block.minY {
            bands[bands.count-1] = last.union(block)
        } else {
            bands.append(block)
            if bands.count > 3 { return nil }
        }
    }
    let area = bands.reduce(CGFloat.zero) { $0 + $1.width * $1.height }
    return area < frame.width * frame.height * 0.6 ? bands : nil
}

func windowBox(_ b: OcrBoxPayload, crop: CGRect, size: CGSize) -> OcrBoxPayload {
    // runVisionOCR already converted to a top-left origin.
    OcrBoxPayload(text: b.text,
        x: Float((crop.minX + CGFloat(b.x)*crop.width)/size.width),
        y: Float((crop.minY + CGFloat(b.y)*crop.height)/size.height),
        w: b.w * Float(crop.width/size.width), h: b.h * Float(crop.height/size.height),
        confidence: b.confidence)
}

func regionOCR(_ image: CGImage, covered: [CGRect], fast: Bool) -> [OcrBoxPayload]? {
    guard let bands = uncoveredRegions(image, covered: covered) else { return nil }
    let size = CGSize(width: image.width, height: image.height)
    var found = [OcrBoxPayload]()
    for band in bands {
        guard let crop = image.cropping(to: band) else { return nil }
        let boxes = runVisionOCR(image: crop, useFastMode: fast)
        guard !boxes.isEmpty else { return nil }
        for b in boxes {
            // A glyph touching an internal crop edge may be truncated.
            if (band.minX > 0 && CGFloat(b.x)*band.width < 2) ||
               (band.minY > 0 && CGFloat(b.y)*band.height < 2) ||
               (band.maxX < size.width && CGFloat(1-b.x-b.w)*band.width < 2) ||
               (band.maxY < size.height && CGFloat(1-b.y-b.h)*band.height < 2) { return nil }
            found.append(windowBox(b, crop: band, size: size))
        }
    }
    return found
}

// MARK: - C ABI Exports for Rust FFI

@_cdecl("capy_macos_free_string")
public func capy_macos_free_string(_ ptr: UnsafeMutablePointer<CChar>?) {
    if let p = ptr {
        free(p)
    }
}

@_cdecl("capy_macos_check_permissions")
public func capy_macos_check_permissions() -> UnsafeMutablePointer<CChar>? {
    return autoreleasepool {
        let status = PermissionStatus(
            screen_capture: CGPreflightScreenCaptureAccess(),
            accessibility: AXIsProcessTrusted()
        )
        return makeCString(status)
    }
}

@_cdecl("capy_macos_request_screen_permission")
public func capy_macos_request_screen_permission() -> Bool {
    return autoreleasepool {
        return CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess()
    }
}

@_cdecl("capy_macos_request_accessibility_permission")
public func capy_macos_request_accessibility_permission() -> Bool {
    return autoreleasepool {
        if AXIsProcessTrusted() {
            return true
        }
        let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        return AXIsProcessTrustedWithOptions(opts)
    }
}

@_cdecl("capy_macos_get_context")
public func capy_macos_get_context(_ lite: Bool) -> UnsafeMutablePointer<CChar>? {
    return autoreleasepool {
        stageTimes = [UInt64](repeating: 0, count: 5)
        activeWindow = nil
        let locked = isScreenLockedOrAsleep()
        let idle = systemIdleSeconds()
        if locked {
            let snap = ContextSnapshot(
                is_locked: true,
                idle_seconds: idle,
                app_bundle_id: "com.apple.loginwindow",
                app_name: "LockScreen",
                window_title: nil,
                url: nil,
                document_path: nil,
                is_incognito: false,
                is_fullscreen: false,
                window_bounds: nil
            )
            return makeCString(snap)
        }

        if Thread.isMainThread {
            CFRunLoopRunInMode(CFRunLoopMode.defaultMode, 0.001, true)
        }
        let front = NSWorkspace.shared.frontmostApplication
        activePID = front?.processIdentifier ?? 0
        activeBundle = front?.bundleIdentifier ?? "unknown.bundle"
        let appName = front?.localizedName ?? "Unknown"
        if lite && activeBundle != "com.apple.TextEdit" {
            return makeCString(ContextSnapshot(is_locked: false, idle_seconds: idle,
                app_bundle_id: activeBundle, app_name: appName, window_title: nil,
                url: nil, document_path: nil, is_incognito: false, is_fullscreen: false, window_bounds: nil))
        }
        let ax = queryAccessibilityWindowDetails(pid: activePID)
        let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
        let windows = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] ?? []
        activeWindow = CaptureWindow(windows: windows, frontPID: activePID, bundle: activeBundle,
                                     focusedBounds: ax.bounds, fullscreen: ax.isFullscreen == true)
        let finalTitle = ax.title ?? activeWindow?.title
        let finalFullscreen = ax.isFullscreen ?? activeWindow?.fillsDisplay ?? false
        let bounds = activeWindow.map { [$0.rect.origin.x, $0.rect.origin.y, $0.rect.width, $0.rect.height].map(Double.init) }

        var finalUrl = ax.url
        var finalIncognito = titleIndicatesIncognito(finalTitle)

        if isBrowserApp(activeBundle) {
            if finalUrl == nil || chromiumBundles.contains(activeBundle) || activeBundle == "company.thebrowser.Browser" {
                let script = timed(0) { queryBrowserViaAppleScript(bundleId: activeBundle, windowTitle: finalTitle) }
                if let url = script.url { finalUrl = url }
                finalIncognito = finalIncognito || script.isIncognito
            }
            if finalUrl == nil { activeWindow = nil }
        }

        let snap = ContextSnapshot(
            is_locked: false,
            idle_seconds: idle,
            app_bundle_id: activeBundle,
            app_name: appName,
            window_title: finalTitle,
            url: finalUrl,
            document_path: ax.docPath,
            is_incognito: finalIncognito,
            is_fullscreen: finalFullscreen,
            window_bounds: bounds
        )
        return makeCString(snap)
    }
}

@_cdecl("capy_macos_capture_and_ocr")
public func capy_macos_capture_and_ocr(
    _ prevSigPtr: UnsafePointer<UInt8>?,
    _ prevSigLen: Int,
    _ minDiffRatio: Double,
    _ highMotionRatio: Double,
    _ isFullscreen: Bool,
    _ useFastOcr: Bool,
    _ hasVisibleText: Bool,
    _ rects: UnsafePointer<Float>?,
    _ rectCount: Int,
    _ winX: Double,
    _ winY: Double,
    _ winW: Double,
    _ winH: Double,
    _ signature: UnsafeMutableRawPointer,
    _ snapshot: UnsafeMutableRawPointer?,
    _ sink: CapyByteSink
) -> UnsafeMutablePointer<CChar>? {
    return autoreleasepool {
        guard CGPreflightScreenCaptureAccess() && AXIsProcessTrusted() else {
            let resp = CaptureFrameResponse(
                status: "permission_denied",
                diff_ratio: 0.0,
                width: 0,
                height: 0,
                boxes: [],
                error: "Screen Recording and Accessibility permissions are required"
            )
            return makeCString(resp)
        }

        let activeRect: CGRect? = (winW >= minimumCaptureSize && winH >= minimumCaptureSize)
            ? CGRect(x: winX, y: winY, width: winW, height: winH)
            : nil

        let capturedImg = timed(1) { captureScreenCGImage(activeWindowRect: activeRect, allowMenuCrop: !hasVisibleText) }
        guard let image = capturedImg else {
            let resp = CaptureFrameResponse(
                status: "scope_unavailable",
                diff_ratio: 0.0,
                width: 0,
                height: 0,
                boxes: [],
                error: "Failed to capture active display/window image"
            )
            return makeCString(resp)
        }

        let imgW = image.width
        let imgH = image.height

        guard let curSig = timed(2, { computeLumaSignature(image: image) }) else {
            let resp = CaptureFrameResponse(
                status: "capture_failed",
                diff_ratio: 0.0,
                width: imgW,
                height: imgH,
                boxes: [],
                error: "Failed to compute frame luma signature"
            )
            return makeCString(resp)
        }

        var diffRatio = 1.0
        if let prevPtr = prevSigPtr, prevSigLen == curSig.count {
            let start = DispatchTime.now().uptimeNanoseconds
            let diff = compareLuma(curSig, previous: prevPtr)
            stageTimes[2] += (DispatchTime.now().uptimeNanoseconds - start) / 1000
            diffRatio = diff.ratio
            if diffRatio < minDiffRatio && !diff.local {
                let resp = CaptureFrameResponse(
                    status: "skipped_static",
                    diff_ratio: diffRatio,
                    width: imgW,
                    height: imgH,
                    boxes: [],
                    error: nil
                )
                return makeCString(resp)
            }

            if isFullscreen && diffRatio > highMotionRatio {
                curSig.withUnsafeBufferPointer { sink(signature,$0.baseAddress!, $0.count) }
                let resp = CaptureFrameResponse(
                    status: "skipped_fullscreen_video",
                    diff_ratio: diffRatio,
                    width: imgW,
                    height: imgH,
                    boxes: [],
                    error: nil
                )
                return makeCString(resp)
            }
        }

        curSig.withUnsafeBufferPointer { sink(signature,$0.baseAddress!, $0.count) }
        var regional = false
        let boxes = timed(3) { () -> [OcrBoxPayload] in
            if snapshot == nil, hasVisibleText, activeBundle == "com.apple.TextEdit",
               let rects, (1...64).contains(rectCount) {
                let covered = (0..<rectCount).map { i in
                    CGRect(x: CGFloat(rects[4*i]), y: CGFloat(rects[4*i+1]),
                           width: CGFloat(rects[4*i+2]), height: CGFloat(rects[4*i+3]))
                }
                if let partial = regionOCR(image, covered: covered, fast: useFastOcr) {
                    regional = true
                    return partial
                }
            }
            return runVisionOCR(image: image, useFastMode: useFastOcr, luma: curSig)
        }

        if let output = snapshot, hasVisibleText || !boxes.isEmpty {
            let start = DispatchTime.now().uptimeNanoseconds
            defer { stageTimes[4] = (DispatchTime.now().uptimeNanoseconds - start) / 1000 }
            let target = downscaleCGImageIfNeeded(image, maxWidth: 1600)
            if let bytes = encodeImage(target, type: .heic, quality: 0.42)
                ?? encodeImage(target, type: .jpeg, quality: 0.42) {
                deliver(bytes, output, sink)
            }
        }

        let resp = CaptureFrameResponse(
            status: regional ? "ok_regions" : "ok",
            diff_ratio: diffRatio,
            width: imgW,
            height: imgH,
            boxes: boxes,
            error: nil
        )
        return makeCString(resp)
    }
}

// MARK: - macOS Keychain ACL-Restricted Database Key Management

// Capy's ACL lives in the file-based login keychain. Its UI switch is
// process-wide, so serialize lookups and restore it even on a denied read.
private let dbKeychainLock = NSLock()

private func findKeychainDbKey(
    service: String, account: String, allowInteraction: Bool = true
) -> (OSStatus, String?) {
    dbKeychainLock.lock()
    defer { dbKeychainLock.unlock() }
    var previous = DarwinBoolean(false)
    if !allowInteraction {
        let status = SecKeychainGetUserInteractionAllowed(&previous)
        guard status == errSecSuccess else { return (status, nil) }
        let disabled = SecKeychainSetUserInteractionAllowed(false)
        guard disabled == errSecSuccess else { return (disabled, nil) }
    }
    defer {
        if !allowInteraction { SecKeychainSetUserInteractionAllowed(previous.boolValue) }
    }
    let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: account,
        kSecReturnData as String: true,
        kSecMatchLimit as String: kSecMatchLimitOne
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    if status == errSecSuccess,
       let data = item as? Data,
       let hex = String(data: data, encoding: .utf8),
       hex.count == 64 {
        return (errSecSuccess, hex)
    }
    return (status, nil)
}

/// Removes the Capy database key from the login keychain.
/// Returns an OSStatus: 0 on success, -25300 (errSecItemNotFound) when absent.
@_cdecl("capy_macos_delete_db_key")
public func capy_macos_delete_db_key(
    _ servicePtr: UnsafePointer<CChar>?,
    _ accountPtr: UnsafePointer<CChar>?
) -> Int32 {
    guard let sPtr = servicePtr, let aPtr = accountPtr else { return Int32(errSecParam) }
    let service = String(cString: sPtr)
    let account = String(cString: aPtr)
    if service.isEmpty || account.isEmpty { return Int32(errSecParam) }
    dbKeychainLock.lock()
    defer { dbKeychainLock.unlock() }
    let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: account
    ]
    return Int32(SecItemDelete(query as CFDictionary))
}

@_cdecl("capy_macos_get_or_create_db_key")
public func capy_macos_get_or_create_db_key(
    _ servicePtr: UnsafePointer<CChar>?,
    _ accountPtr: UnsafePointer<CChar>?,
    _ siblingBinPtr: UnsafePointer<CChar>?,
    _ createIfMissing: Bool,
    _ allowInteraction: Bool
) -> UnsafeMutablePointer<CChar>? {
    return autoreleasepool {
        guard let sPtr = servicePtr, let aPtr = accountPtr else {
            return makeCString(KeychainKeyResponse(
                ok: false,
                key_hex: nil,
                created: false,
                error: "Missing Keychain service or account"
            ))
        }
        let service = String(cString: sPtr)
        let account = String(cString: aPtr)
        if service.isEmpty || account.isEmpty {
            return makeCString(KeychainKeyResponse(
                ok: false,
                key_hex: nil,
                created: false,
                error: "Empty Keychain service or account"
            ))
        }

        let (findStatus, existingHex) = findKeychainDbKey(
            service: service, account: account, allowInteraction: allowInteraction
        )
        if findStatus == errSecSuccess, let hex = existingHex {
            return makeCString(KeychainKeyResponse(
                ok: true,
                key_hex: hex,
                created: false,
                error: nil
            ))
        }
        if findStatus != errSecItemNotFound || !createIfMissing {
            // The login keychain may report errSecAuthFailed when UI is disabled,
            // even though the user hasn't entered a password.
            if !allowInteraction && (findStatus == errSecInteractionNotAllowed || findStatus == errSecAuthFailed) {
                return makeCString(KeychainKeyResponse(
                    ok: false, key_hex: nil, created: false,
                    error: "Keychain requires authorization (\(findStatus))",
                    interaction_required: true
                ))
            }
            let msg = SecCopyErrorMessageString(findStatus, nil) as String? ?? "OSStatus \(findStatus)"
            return makeCString(KeychainKeyResponse(
                ok: false,
                key_hex: nil,
                created: false,
                error: "Keychain read denied or failed (\(findStatus): \(msg))"
            ))
        }

        // Generate 256-bit cryptographically secure random key
        var rawBytes = [UInt8](repeating: 0, count: 32)
        let rngStatus = SecRandomCopyBytes(kSecRandomDefault, rawBytes.count, &rawBytes)
        guard rngStatus == errSecSuccess else {
            return makeCString(KeychainKeyResponse(
                ok: false,
                key_hex: nil,
                created: false,
                error: "SecRandomCopyBytes failed (OSStatus \(rngStatus))"
            ))
        }
        let keyHex = bytesToHex(rawBytes)
        guard let keyData = keyHex.data(using: .utf8) else {
            return makeCString(KeychainKeyResponse(
                ok: false,
                key_hex: nil,
                created: false,
                error: "Failed to encode generated key"
            ))
        }

        // Build Keychain ACL restricting silent access exclusively to capy & capyd binaries
        var trustedApps: [SecTrustedApplication] = []
        var selfApp: SecTrustedApplication?
        if SecTrustedApplicationCreateFromPath(nil, &selfApp) == errSecSuccess, let app = selfApp {
            trustedApps.append(app)
        }
        if let sibPtr = siblingBinPtr {
            let sibPath = String(cString: sibPtr)
            if !sibPath.isEmpty && FileManager.default.fileExists(atPath: sibPath) {
                var sibApp: SecTrustedApplication?
                if SecTrustedApplicationCreateFromPath(sibPath, &sibApp) == errSecSuccess, let app = sibApp {
                    trustedApps.append(app)
                }
            }
        }

        var access: SecAccess?
        if !trustedApps.isEmpty {
            let _ = SecAccessCreate(
                "Capy Encrypted Database Key" as CFString,
                trustedApps as CFArray,
                &access
            )
        }

        var addQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecAttrLabel as String: "Capy Encrypted Database Key",
            kSecAttrDescription as String: "AES-256 SQLCipher key for Capy local memory database (restricted to capy/capyd)",
            kSecValueData as String: keyData,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ]
        if let acc = access {
            addQuery[kSecAttrAccess as String] = acc
        }

        let addStatus = SecItemAdd(addQuery as CFDictionary, nil)
        if addStatus == errSecDuplicateItem {
            let (retryStatus, retryHex) = findKeychainDbKey(service: service, account: account)
            if retryStatus == errSecSuccess, let hex = retryHex {
                return makeCString(KeychainKeyResponse(
                    ok: true,
                    key_hex: hex,
                    created: false,
                    error: nil
                ))
            }
        }
        if addStatus != errSecSuccess {
            let msg = SecCopyErrorMessageString(addStatus, nil) as String? ?? "OSStatus \(addStatus)"
            return makeCString(KeychainKeyResponse(
                ok: false,
                key_hex: nil,
                created: false,
                error: "Keychain store failed (\(addStatus): \(msg))"
            ))
        }

        return makeCString(KeychainKeyResponse(
            ok: true,
            key_hex: keyHex,
            created: true,
            error: nil
        ))
    }
}

private struct InstalledAppPayload: Encodable {
    let name: String
    let bundle_id: String
    let running: Bool
}

private func scanAppBundles(in root: URL, maxDepth: Int, into results: inout [String: InstalledAppPayload], runningBundleIds: Set<String>) {
    let fm = FileManager.default
    guard let entries = try? fm.contentsOfDirectory(
        at: root,
        includingPropertiesForKeys: [.isDirectoryKey],
        options: [.skipsHiddenFiles]
    ) else {
        return
    }
    for url in entries {
        if url.pathExtension.lowercased() == "app" {
            guard let bundle = Bundle(url: url),
                  let bid = bundle.bundleIdentifier?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !bid.isEmpty else {
                continue
            }
            let key = bid.lowercased()
            let rawDisplay = fm.displayName(atPath: url.path)
            let fallbackName = url.deletingPathExtension().lastPathComponent
            let cleanName: String
            if rawDisplay.lowercased().hasSuffix(".app") {
                cleanName = String(rawDisplay.dropLast(4))
            } else if !rawDisplay.isEmpty {
                cleanName = rawDisplay
            } else {
                cleanName = fallbackName
            }
            let isRunning = runningBundleIds.contains(key)
            if let existing = results[key] {
                if !existing.running && isRunning {
                    results[key] = InstalledAppPayload(name: existing.name, bundle_id: existing.bundle_id, running: true)
                }
            } else {
                results[key] = InstalledAppPayload(name: cleanName, bundle_id: bid, running: isRunning)
            }
        } else if maxDepth > 0 {
            let isDir = (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) ?? false
            if isDir {
                scanAppBundles(in: url, maxDepth: maxDepth - 1, into: &results, runningBundleIds: runningBundleIds)
            }
        }
    }
}

@_cdecl("capy_macos_list_installed_apps")
public func capy_macos_list_installed_apps() -> UnsafeMutablePointer<CChar>? {
    return autoreleasepool {
        var runningBundleIds = Set<String>()
        var results: [String: InstalledAppPayload] = [:]

        for app in NSWorkspace.shared.runningApplications where app.activationPolicy == .regular {
            guard let bid = app.bundleIdentifier?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !bid.isEmpty else {
                continue
            }
            let key = bid.lowercased()
            runningBundleIds.insert(key)
            let name = app.localizedName?.trimmingCharacters(in: .whitespacesAndNewlines)
            results[key] = InstalledAppPayload(
                name: (name?.isEmpty == false ? name! : bid),
                bundle_id: bid,
                running: true
            )
        }

        let fm = FileManager.default
        let searchRoots = [
            URL(fileURLWithPath: "/Applications", isDirectory: true),
            URL(fileURLWithPath: "/System/Applications", isDirectory: true),
            fm.homeDirectoryForCurrentUser.appendingPathComponent("Applications", isDirectory: true),
        ]
        for root in searchRoots {
            scanAppBundles(in: root, maxDepth: 2, into: &results, runningBundleIds: runningBundleIds)
        }

        let sorted = results.values.sorted { a, b in
            let cmp = a.name.localizedCaseInsensitiveCompare(b.name)
            if cmp != .orderedSame {
                return cmp == .orderedAscending
            }
            return a.bundle_id.localizedCaseInsensitiveCompare(b.bundle_id) == .orderedAscending
        }
        return makeCString(sorted)
    }
}

// MARK: - Interruptible daemon sleep. AX notifications carry no text.
private var signalFD: CFFileDescriptor?
private var observer: AXObserver?
private var observerPID: pid_t = 0
private var observesValue = false

@_cdecl("capy_notifications_ready")
public func capyNotificationsReady() -> Bool {
    observesValue && observerPID == activePID && observer != nil
}
private var activationToken: NSObjectProtocol?
private var pendingChange: Int32 = 0

private func markChange(_ kind: Int32) {
    pendingChange = max(pendingChange, kind)
    CFRunLoopStop(CFRunLoopGetCurrent())
}

private func watchChanges(_ enabled: Bool) {
    if enabled && activationToken == nil {
        activationToken = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil, queue: .main) { _ in markChange(2) }
    } else if !enabled, let token = activationToken {
        NSWorkspace.shared.notificationCenter.removeObserver(token)
        activationToken = nil
    }
    let pid = enabled ? activePID : 0
    guard observerPID != pid else { return }
    if let old = observer {
        CFRunLoopRemoveSource(CFRunLoopGetCurrent(), AXObserverGetRunLoopSource(old), .defaultMode)
        observer = nil
    }
    observesValue = false
    observerPID = pid
    guard pid > 0, AXIsProcessTrusted() else { return }
    var candidate: AXObserver?
    let status = AXObserverCreate(pid, { _, _, name, _ in
        let event = name as String
        let window = event == kAXFocusedWindowChangedNotification || event == kAXTitleChangedNotification
        markChange(window ? 2 : 1)
    }, &candidate)
    guard status == .success, let next = candidate else { return }
    let app = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(app,0.05)
    for event in [kAXFocusedWindowChangedNotification, kAXTitleChangedNotification,
                  kAXValueChangedNotification, kAXSelectedTextChangedNotification,
                  kAXSelectedChildrenChangedNotification] {
        let registered = AXObserverAddNotification(next, app, event as CFString, nil)
        if event == kAXValueChangedNotification && registered == .success { observesValue = true }
    }
    observer = next
    CFRunLoopAddSource(CFRunLoopGetCurrent(), AXObserverGetRunLoopSource(next), .defaultMode)
}

@_cdecl("capy_wait")
public func capyWait(_ fd: Int32, _ seconds: Double, _ events: Bool) -> Int32 {
    autoreleasepool {
        if fd < 0 {
            watchChanges(false)
            if let old = signalFD { CFFileDescriptorInvalidate(old) }
            signalFD = nil
            return 0
        }
        if signalFD == nil {
            signalFD = CFFileDescriptorCreate(nil,fd,false,{ _,_,_ in
                CFRunLoopStop(CFRunLoopGetCurrent())
            },nil)
            guard let file = signalFD,
                  let source = CFFileDescriptorCreateRunLoopSource(nil,file,0) else { return -1 }
            CFRunLoopAddSource(CFRunLoopGetCurrent(),source,.defaultMode)
        }
        watchChanges(events)
        CFFileDescriptorEnableCallBacks(signalFD, CFOptionFlags(kCFFileDescriptorReadCallBack))
        if pendingChange == 0 {
            CFRunLoopRunInMode(.defaultMode,seconds,false)
        }
        defer { pendingChange = 0 }
        return events ? pendingChange : 0
    }
}
