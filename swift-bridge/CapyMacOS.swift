import Foundation
import AppKit
import CoreGraphics
import CoreMedia
import ApplicationServices
import Vision
import ScreenCaptureKit
import ImageIO
import UniformTypeIdentifiers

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

private struct OcrBoxPayload: Codable {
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
    let signature_hex: String
    let width: Int
    let height: Int
    let snapshot_saved: Bool
    let boxes: [OcrBoxPayload]
    let error: String?
}

// MARK: - Helpers & Browser Cache

private struct BrowserCacheEntry {
    let bundleId: String
    let windowTitle: String
    let url: String?
    let isIncognito: Bool
    let timestamp: TimeInterval
}

private let cacheLock = NSLock()
private var lastBrowserCache: BrowserCacheEntry?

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

private func detectActiveWindowAndApp() -> (
    bundleId: String,
    appName: String,
    pid: pid_t,
    windowTitle: String?,
    isFullscreen: Bool,
    windowBounds: [Double]?
) {
    if Thread.isMainThread {
        CFRunLoopRunInMode(CFRunLoopMode.defaultMode, 0.001, true)
    }

    let screenBounds = CGDisplayBounds(CGMainDisplayID())
    let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    let frontApp = NSWorkspace.shared.frontmostApplication
    let frontPid = frontApp?.processIdentifier ?? 0

    let windowList = (CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]]) ?? []

    // Helper to extract valid layer-0 window info from a CGWindow dictionary
    func parseValidWindow(_ win: [String: Any]) -> (pid: pid_t, ownerName: String, title: String?, rect: CGRect)? {
        let layer = (win[kCGWindowLayer as String] as? Int) ?? -1
        if layer != 0 {
            return nil
        }
        let alpha = (win[kCGWindowAlpha as String] as? Double) ?? 1.0
        if alpha <= 0.01 {
            return nil
        }
        let ownerName = (win[kCGWindowOwnerName as String] as? String) ?? ""
        if ignoredOverlayOwners.contains(ownerName) {
            return nil
        }
        guard let pidNum = win[kCGWindowOwnerPID as String] as? Int32 else {
            return nil
        }
        var wRect = CGRect.zero
        if let boundsDict = win[kCGWindowBounds as String] as? NSDictionary {
            CGRectMakeWithDictionaryRepresentation(boundsDict, &wRect)
        }
        if wRect.width < 80 || wRect.height < 80 {
            return nil
        }
        let cgTitle = win[kCGWindowName as String] as? String
        return (pidNum, ownerName, cgTitle, wRect)
    }

    func buildResult(pid: pid_t, ownerName: String, title: String?, rect: CGRect, app: NSRunningApplication?) -> (
        bundleId: String,
        appName: String,
        pid: pid_t,
        windowTitle: String?,
        isFullscreen: Bool,
        windowBounds: [Double]?
    ) {
        let isFullscreen = (rect.width >= screenBounds.width - 2.0) &&
                           (rect.height >= screenBounds.height - 2.0)
        let boundsArr = [
            Double(rect.origin.x),
            Double(rect.origin.y),
            Double(rect.size.width),
            Double(rect.size.height)
        ]
        if let runningApp = app ?? NSRunningApplication(processIdentifier: pid) {
            let bundleId = runningApp.bundleIdentifier ?? "unknown.bundle"
            let appName = runningApp.localizedName ?? (ownerName.isEmpty ? "Unknown" : ownerName)
            return (bundleId, appName, pid, title, isFullscreen, boundsArr)
        }
        return ("unknown.bundle", ownerName.isEmpty ? "Unknown" : ownerName, pid, title, isFullscreen, boundsArr)
    }

    // Pass 1: Strongly prefer the window owned by the genuinely active frontmostApplication PID.
    // This prevents invisible/floating Layer-0 overlays (UU远程, ToDesk, screenshot toolbars) from hijacking app identity.
    if frontPid > 0 {
        for win in windowList {
            if let parsed = parseValidWindow(win), parsed.pid == frontPid {
                return buildResult(
                    pid: parsed.pid,
                    ownerName: parsed.ownerName,
                    title: parsed.title,
                    rect: parsed.rect,
                    app: frontApp
                )
            }
        }
    }

    // Pass 2: Fallback to topmost regular-app window (skipping background accessory/floating helpers with empty titles)
    for win in windowList {
        guard let parsed = parseValidWindow(win) else {
            continue
        }
        if let runningApp = NSRunningApplication(processIdentifier: parsed.pid) {
            if runningApp.activationPolicy != .regular {
                continue
            }
            let hasTitle = !(parsed.title?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
            if hasTitle || runningApp.isActive {
                return buildResult(
                    pid: parsed.pid,
                    ownerName: parsed.ownerName,
                    title: parsed.title,
                    rect: parsed.rect,
                    app: runningApp
                )
            }
        }
    }

    if let front = frontApp {
        return (
            front.bundleIdentifier ?? "unknown.bundle",
            front.localizedName ?? "Unknown",
            front.processIdentifier,
            nil,
            false,
            nil
        )
    }

    return ("unknown.bundle", "Unknown", 0, nil, false, nil)
}

private func queryAccessibilityWindowDetails(pid: pid_t) -> (title: String?, docPath: String?, url: String?, isFullscreen: Bool?) {
    guard pid > 0, AXIsProcessTrusted() else {
        return (nil, nil, nil, nil)
    }
    let appElem = AXUIElementCreateApplication(pid)
    var focusedWinRef: CFTypeRef?
    let err = AXUIElementCopyAttributeValue(appElem, kAXFocusedWindowAttribute as CFString, &focusedWinRef)
    guard err == .success, let focusedWin = focusedWinRef else {
        return (nil, nil, nil, nil)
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
    } else {
        var visited = 0
        foundUrl = findUrlInAXTree(element: winElem, depth: 0, visited: &visited)
    }

    return (title, docPath, foundUrl, isFull)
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
        } else {
            var valRef: CFTypeRef?
            if AXUIElementCopyAttributeValue(element, kAXValueAttribute as CFString, &valRef) == .success,
               let val = valRef as? String {
                let trimmed = val.trimmingCharacters(in: .whitespacesAndNewlines)
                if trimmed.hasPrefix("http://") || trimmed.hasPrefix("https://") {
                    return trimmed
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
        "无痕",
        "隐私浏览",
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
    let titleKey = windowTitle ?? ""
    let now = Date().timeIntervalSince1970

    cacheLock.lock()
    if let cached = lastBrowserCache,
       cached.bundleId == bundleId,
       cached.windowTitle == titleKey,
       (now - cached.timestamp) < 4.0 {
        cacheLock.unlock()
        return (cached.url, cached.isIncognito)
    }
    cacheLock.unlock()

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

    cacheLock.lock()
    lastBrowserCache = BrowserCacheEntry(
        bundleId: bundleId,
        windowTitle: titleKey,
        url: resolvedUrl,
        isIncognito: resolvedIncognito,
        timestamp: now
    )
    cacheLock.unlock()

    return (resolvedUrl, resolvedIncognito)
}

// MARK: - Screen Capture (Cached SCDisplay + Active-Window Crop + 1600px Hardware Downscale)

private let displayCacheLock = NSLock()
private var cachedSCDisplay: SCDisplay?
private var cachedDisplayID: CGDirectDisplayID = 0
private var cachedDisplayTime: TimeInterval = 0

private func getCachedMainSCDisplay(forceRefresh: Bool = false) -> SCDisplay? {
    let mainID = CGMainDisplayID()
    let now = Date().timeIntervalSince1970

    displayCacheLock.lock()
    if !forceRefresh,
       let d = cachedSCDisplay,
       cachedDisplayID == mainID,
       (now - cachedDisplayTime) < 120.0 {
        displayCacheLock.unlock()
        return d
    }
    displayCacheLock.unlock()

    var fetched: SCDisplay? = nil
    let sema = DispatchSemaphore(value: 0)
    SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: true) { content, error in
        if error == nil, let displays = content?.displays {
            fetched = displays.first(where: { $0.displayID == mainID }) ?? displays.first
        }
        sema.signal()
    }
    _ = sema.wait(timeout: .now() + .milliseconds(1200))

    if let d = fetched {
        displayCacheLock.lock()
        cachedSCDisplay = d
        cachedDisplayID = mainID
        cachedDisplayTime = now
        displayCacheLock.unlock()
    }
    return fetched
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

private func captureScreenCGImage(activeWindowRect: CGRect?) -> (image: CGImage?, croppedToWindow: Bool) {
    guard CGPreflightScreenCaptureAccess() else {
        return (nil, false)
    }

    let mainID = CGMainDisplayID()
    let displayBounds = CGDisplayBounds(mainID)
    let backingScale: Double = {
        let modePxW = Double(CGDisplayPixelsWide(mainID))
        let ptW = Double(displayBounds.width)
        return (ptW > 0 && modePxW >= ptW) ? (modePxW / ptW) : 2.0
    }()

    // Clamp active window rect into main display coordinate space
    var sourceRectPoints: CGRect? = nil
    if let wRect = activeWindowRect, wRect.width >= 120, wRect.height >= 120 {
        let clipped = wRect.intersection(displayBounds)
        if !clipped.isNull && clipped.width >= 120 && clipped.height >= 120 {
            // Convert global display rect to display-local origin for SCStreamConfiguration.sourceRect
            sourceRectPoints = CGRect(
                x: clipped.origin.x - displayBounds.origin.x,
                y: clipped.origin.y - displayBounds.origin.y,
                width: clipped.width,
                height: clipped.height
            )
        }
    }

    // On macOS 14.x, bypass `replayd` (avoids Sonoma's known replayd 100% CPU hang & XPC overhead)
    // by using direct CoreGraphics WindowServer capture (`CGDisplayCreateImage`) cropped to the active window.
    // On macOS 15.0+, `CGDisplayCreateImage` is removed so we use cached `ScreenCaptureKit`.
    if #available(macOS 15.0, *) {
        if let display = getCachedMainSCDisplay(forceRefresh: false) {
            let targetPtW = Double(sourceRectPoints?.width ?? CGFloat(display.width))
            let targetPtH = Double(sourceRectPoints?.height ?? CGFloat(display.height))

            let maxPxWidth = 1600.0
            let idealPxW = targetPtW * backingScale
            let outW = Int(min(idealPxW, maxPxWidth).rounded())
            let scaleFactor = Double(outW) / max(1.0, targetPtW)
            let outH = max(1, Int((targetPtH * scaleFactor).rounded()))

            let filter = SCContentFilter(display: display, excludingWindows: [])
            let config = SCStreamConfiguration()
            if let sr = sourceRectPoints {
                config.sourceRect = sr
            }
            config.width = max(64, outW)
            config.height = max(64, outH)
            config.showsCursor = false
            config.capturesAudio = false

            var capturedImage: CGImage? = nil
            let sema = DispatchSemaphore(value: 0)
            SCScreenshotManager.captureImage(contentFilter: filter, configuration: config) { image, _ in
                capturedImage = image
                sema.signal()
            }

            let waitResult = sema.wait(timeout: .now() + .milliseconds(1500))
            if waitResult == .success, let img = capturedImage {
                return (img, sourceRectPoints != nil)
            }

            displayCacheLock.lock()
            cachedSCDisplay = nil
            displayCacheLock.unlock()
        }
    }

    // macOS 14 fast path (zero `replayd` involvement) & fallback: direct CoreGraphics window-cropped capture
    let rawImg: CGImage?
    if let sr = sourceRectPoints {
        rawImg = CGDisplayCreateImage(mainID, rect: sr) ?? CGDisplayCreateImage(mainID)
    } else {
        rawImg = CGDisplayCreateImage(mainID)
    }
    if let img = rawImg {
        return (downscaleCGImageIfNeeded(img, maxWidth: 1600), sourceRectPoints != nil)
    }
    return (nil, false)
}

private func computeLumaSignature32x32(image: CGImage) -> [UInt8]? {
    let width = 32
    let height = 32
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

private func bytesToHex(_ bytes: [UInt8]) -> String {
    var out = String()
    out.reserveCapacity(bytes.count * 2)
    for b in bytes {
        out.append(String(format: "%02x", b))
    }
    return out
}

private func saveCompressedFrameSnapshot(image: CGImage, path: String) -> Bool {
    let url = URL(fileURLWithPath: path)
    let parentDir = url.deletingLastPathComponent()
    try? FileManager.default.createDirectory(at: parentDir, withIntermediateDirectories: true)

    // Image is already hardware-downscaled to <= 1600px before Vision OCR; reuse directly!
    let targetImage = downscaleCGImageIfNeeded(image, maxWidth: 1600)

    let typeId = UTType.heic.identifier as CFString
    var dest = CGImageDestinationCreateWithURL(url as CFURL, typeId, 1, nil)
    if dest == nil {
        dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString, 1, nil)
    }
    guard let finalDest = dest else {
        return false
    }

    let options: [CFString: Any] = [
        kCGImageDestinationLossyCompressionQuality: 0.42
    ]
    CGImageDestinationAddImage(finalDest, targetImage, options as CFDictionary)
    return CGImageDestinationFinalize(finalDest)
}

private func runVisionOCR(image: CGImage, useFastMode: Bool) -> [OcrBoxPayload] {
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
    request.minimumTextHeight = 0.012
    if !useFastMode {
        request.recognitionLanguages = ["zh-Hans", "zh-Hant", "en-US"]
    } else {
        request.recognitionLanguages = ["en-US"]
    }

    let handler = VNImageRequestHandler(cgImage: image, options: [:])
    try? handler.perform([request])
    return results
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
        return CGRequestScreenCaptureAccess()
    }
}

@_cdecl("capy_macos_get_context")
public func capy_macos_get_context() -> UnsafeMutablePointer<CChar>? {
    return autoreleasepool {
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

        let active = detectActiveWindowAndApp()
        let ax = queryAccessibilityWindowDetails(pid: active.pid)
        let finalTitle = ax.title ?? active.windowTitle
        let finalFullscreen = ax.isFullscreen ?? active.isFullscreen

        var finalUrl = ax.url
        var finalIncognito = titleIndicatesIncognito(finalTitle)

        let isBrowser = chromiumBundles.contains(active.bundleId) ||
                        active.bundleId == "company.thebrowser.Browser" ||
                        active.bundleId == "com.apple.Safari" ||
                        active.bundleId == "com.apple.SafariTechnologyPreview" ||
                        active.bundleId == "org.mozilla.firefox" ||
                        active.bundleId == "app.zen-browser.zen"

        if isBrowser {
            if finalUrl == nil || chromiumBundles.contains(active.bundleId) || active.bundleId == "company.thebrowser.Browser" {
                let scriptInfo = queryBrowserViaAppleScript(bundleId: active.bundleId, windowTitle: finalTitle)
                if finalUrl == nil {
                    finalUrl = scriptInfo.url
                }
                if scriptInfo.isIncognito {
                    finalIncognito = true
                }
            }
        }

        let snap = ContextSnapshot(
            is_locked: false,
            idle_seconds: idle,
            app_bundle_id: active.bundleId,
            app_name: active.appName,
            window_title: finalTitle,
            url: finalUrl,
            document_path: ax.docPath,
            is_incognito: finalIncognito,
            is_fullscreen: finalFullscreen,
            window_bounds: active.windowBounds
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
    _ winX: Double,
    _ winY: Double,
    _ winW: Double,
    _ winH: Double,
    _ snapshotPathPtr: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>? {
    return autoreleasepool {
        guard CGPreflightScreenCaptureAccess() else {
            let resp = CaptureFrameResponse(
                status: "permission_denied",
                diff_ratio: 0.0,
                signature_hex: "",
                width: 0,
                height: 0,
                snapshot_saved: false,
                boxes: [],
                error: "Screen Recording permission not granted"
            )
            return makeCString(resp)
        }

        let activeRect: CGRect? = (winW >= 120.0 && winH >= 120.0)
            ? CGRect(x: winX, y: winY, width: winW, height: winH)
            : nil

        let (capturedImg, croppedToWindow) = captureScreenCGImage(activeWindowRect: activeRect)
        guard let image = capturedImg else {
            let resp = CaptureFrameResponse(
                status: "capture_failed",
                diff_ratio: 0.0,
                signature_hex: "",
                width: 0,
                height: 0,
                snapshot_saved: false,
                boxes: [],
                error: "Failed to capture active display/window image"
            )
            return makeCString(resp)
        }

        let imgW = image.width
        let imgH = image.height

        guard let curSig = computeLumaSignature32x32(image: image) else {
            let resp = CaptureFrameResponse(
                status: "capture_failed",
                diff_ratio: 0.0,
                signature_hex: "",
                width: imgW,
                height: imgH,
                snapshot_saved: false,
                boxes: [],
                error: "Failed to compute frame luma signature"
            )
            return makeCString(resp)
        }

        let sigHex = bytesToHex(curSig)
        var diffRatio = 1.0

        if let prevPtr = prevSigPtr, prevSigLen == curSig.count {
            // Mask top 3.125% (row 0 = 32 pixels) on full-display captures so macOS menu bar clock ticks never trigger OCR
            let startIdx = croppedToWindow ? 0 : 32
            let totalSamples = curSig.count - startIdx
            var changed = 0
            for i in startIdx..<curSig.count {
                let a = Int(curSig[i])
                let b = Int(prevPtr[i])
                if abs(a - b) > 12 {
                    changed += 1
                }
            }
            diffRatio = Double(changed) / Double(max(1, totalSamples))

            if diffRatio < minDiffRatio {
                let resp = CaptureFrameResponse(
                    status: "skipped_static",
                    diff_ratio: diffRatio,
                    signature_hex: sigHex,
                    width: imgW,
                    height: imgH,
                    snapshot_saved: false,
                    boxes: [],
                    error: nil
                )
                return makeCString(resp)
            }

            if isFullscreen && diffRatio > highMotionRatio {
                let resp = CaptureFrameResponse(
                    status: "skipped_fullscreen_video",
                    diff_ratio: diffRatio,
                    signature_hex: sigHex,
                    width: imgW,
                    height: imgH,
                    snapshot_saved: false,
                    boxes: [],
                    error: nil
                )
                return makeCString(resp)
            }
        }

        let boxes = runVisionOCR(image: image, useFastMode: useFastOcr)

        var savedSnapshot = false
        if let snapC = snapshotPathPtr {
            let snapPath = String(cString: snapC)
            if !snapPath.isEmpty {
                savedSnapshot = saveCompressedFrameSnapshot(image: image, path: snapPath)
            }
        }

        let resp = CaptureFrameResponse(
            status: "ok",
            diff_ratio: diffRatio,
            signature_hex: sigHex,
            width: imgW,
            height: imgH,
            snapshot_saved: savedSnapshot,
            boxes: boxes,
            error: nil
        )
        return makeCString(resp)
    }
}
