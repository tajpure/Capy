import SwiftUI
import AppKit
import ImageIO

// MARK: - App Color Palette

func appBrandColor(for appName: String) -> Color {
    let lower = appName.lowercased()
    if lower.contains("antigravity") { return Color(red: 0.39, green: 0.45, blue: 0.98) }
    if lower.contains("wechat") || lower.contains("微信") { return Color(red: 0.16, green: 0.76, blue: 0.42) }
    if lower.contains("chrome") || lower.contains("safari") || lower.contains("arc") { return Color(red: 0.96, green: 0.65, blue: 0.14) }
    if lower.contains("iterm") || lower.contains("terminal") || lower.contains("终端") || lower.contains("warp") { return Color(red: 0.38, green: 0.68, blue: 0.92) }
    if lower.contains("cursor") || lower.contains("code") || lower.contains("zed") || lower.contains("xcode") { return Color(red: 0.65, green: 0.42, blue: 0.96) }
    if lower.contains("活动监视器") || lower.contains("activity monitor") { return Color(red: 0.93, green: 0.36, blue: 0.45) }
    if lower.contains("uu远程") || lower.contains("todesk") { return Color(red: 0.15, green: 0.72, blue: 0.78) }
    if lower.contains("capy rec") || lower.contains("zoom") || lower.contains("飞书") || lower.contains("lark") { return Color(red: 0.95, green: 0.48, blue: 0.25) }

    var hash: UInt64 = 5381
    for u in lower.utf8 {
        hash = ((hash << 5) &+ hash) &+ UInt64(u)
    }
    let hue = Double(hash % 360) / 360.0
    return Color(hue: hue, saturation: 0.58, brightness: 0.85)
}

func formatTimeHMS(_ ts: Int64) -> String {
    let df = DateFormatter()
    df.dateFormat = "HH:mm:ss"
    return df.string(from: Date(timeIntervalSince1970: TimeInterval(ts)))
}

func formatTimeHM(_ ts: Int64) -> String {
    let df = DateFormatter()
    df.dateFormat = "HH:mm"
    return df.string(from: Date(timeIntervalSince1970: TimeInterval(ts)))
}

func formatDurationShort(_ secs: Int64) -> String {
    if secs < 60 { return "\(secs)s" }
    let m = secs / 60
    let s = secs % 60
    if m < 60 {
        return s > 0 ? "\(m)m \(s)s" : "\(m)m"
    }
    let h = m / 60
    let remM = m % 60
    return "\(h)h \(remM)m"
}

// MARK: - Pre-Decoded HEIC Frame Cache (Zero Main-Thread Decode Hitch)

final class FrameImageCache {
    static let shared = FrameImageCache()

    private let cache: NSCache<NSNumber, NSImage> = {
        let c = NSCache<NSNumber, NSImage>()
        c.countLimit = 180
        return c
    }()

    private let decodeQueue = DispatchQueue(label: "com.capy.shuttle.decode", qos: .userInteractive)
    private let prefetchQueue = DispatchQueue(label: "com.capy.shuttle.prefetch", qos: .utility)

    func cachedImage(for frameId: Int64) -> NSImage? {
        cache.object(forKey: NSNumber(value: frameId))
    }

    /// Synchronously decodes a HEIC/JPEG file into a ready-to-blit CGImage-backed NSImage on a background thread.
    private func decodeFromDisk(path: String, maxPixelSize: Int = 1440) -> NSImage? {
        let url = URL(fileURLWithPath: path)
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else {
            return nil
        }
        let opts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelSize
        ]
        guard let cgImg = CGImageSourceCreateThumbnailAtIndex(source, 0, opts as CFDictionary) else {
            return NSImage(contentsOfFile: path)
        }
        return NSImage(cgImage: cgImg, size: NSSize(width: cgImg.width, height: cgImg.height))
    }

    func loadAsync(frame: ShuttleFrame, completion: @escaping (Int64, NSImage?) -> Void) {
        if let hit = cachedImage(for: frame.id) {
            completion(frame.id, hit)
            return
        }
        guard frame.fileExists else {
            completion(frame.id, nil)
            return
        }
        let fid = frame.id
        let path = frame.imagePath
        decodeQueue.async { [weak self] in
            guard let self = self else { return }
            if let hit = self.cachedImage(for: fid) {
                DispatchQueue.main.async { completion(fid, hit) }
                return
            }
            let img = self.decodeFromDisk(path: path)
            if let img = img {
                self.cache.setObject(img, forKey: NSNumber(value: fid))
            }
            DispatchQueue.main.async {
                completion(fid, img)
            }
        }
    }

    func prefetch(frames: [ShuttleFrame]) {
        let missing = frames.filter { $0.fileExists && cachedImage(for: $0.id) == nil }
        guard !missing.isEmpty else { return }
        prefetchQueue.async { [weak self] in
            guard let self = self else { return }
            for f in missing {
                if self.cachedImage(for: f.id) != nil { continue }
                if let img = self.decodeFromDisk(path: f.imagePath) {
                    self.cache.setObject(img, forKey: NSNumber(value: f.id))
                }
            }
        }
    }

    func clear() {
        cache.removeAllObjects()
    }
}

// MARK: - Flattened Timeline Frame Entry

struct ShuttlePoint: Identifiable {
    let id: String
    let sessionIndex: Int
    let frameIndexInSession: Int?
    let timestamp: Int64
    let session: ShuttleSession
    let frame: ShuttleFrame?
}

struct AppSummaryStat: Identifiable {
    var id: String { appName }
    let appName: String
    let totalSecs: Int64
    let sessionCount: Int
    let color: Color
}

// MARK: - Observable Store

final class ShuttleStore: ObservableObject {
    private let reader = CapyDatabaseReader()

    @Published var availableDates: [String] = []
    @Published var selectedDate: String = ""
    @Published var searchQuery: String = ""
    @Published var selectedAppFilter: String? = nil

    @Published var allSessionsForDate: [ShuttleSession] = []
    @Published var filteredSessions: [ShuttleSession] = []
    @Published var shuttlePoints: [ShuttlePoint] = []
    @Published var currentPointIndex: Int = 0

    @Published var showOcrOverlay: Bool = true
    @Published var isFloatingAlwaysOnTop: Bool = true
    @Published var isPlaying: Bool = false
    @Published var isScrubbing: Bool = false
    @Published var showSettings: Bool = false
    @Published var toastMessage: String? = nil

    private var cachedOcrFrameId: Int64 = -1
    private var requestedFrameId: Int64 = -1
    private var ocrCache: [Int64: [ShuttleOcrBox]] = [:]

    @Published var currentOcrBoxes: [ShuttleOcrBox] = []
    @Published var currentImage: NSImage? = nil
    /// Inspector displays settled session so scrubbing doesn't re-layout huge OCR text blocks at 120Hz
    @Published var inspectorSession: ShuttleSession? = nil

    private var playTimer: Timer?
    private var toastWorkItem: DispatchWorkItem?
    private var settleWorkItem: DispatchWorkItem?

    var currentPoint: ShuttlePoint? {
        guard currentPointIndex >= 0 && currentPointIndex < shuttlePoints.count else { return nil }
        return shuttlePoints[currentPointIndex]
    }

    var currentSession: ShuttleSession? {
        currentPoint?.session
    }

    var currentFrame: ShuttleFrame? {
        currentPoint?.frame
    }

    var totalActiveSecs: Int64 {
        filteredSessions.reduce(0) { $0 + $1.durationSecs }
    }

    var totalTokens: Int64 {
        filteredSessions.reduce(0) { $0 + $1.tokenEstimate }
    }

    var appStats: [AppSummaryStat] {
        var secsMap: [String: (Int64, Int)] = [:]
        for s in allSessionsForDate {
            let cur = secsMap[s.appName] ?? (0, 0)
            secsMap[s.appName] = (cur.0 + s.durationSecs, cur.1 + 1)
        }
        return secsMap
            .map { AppSummaryStat(appName: $0.key, totalSecs: $0.value.0, sessionCount: $0.value.1, color: appBrandColor(for: $0.key)) }
            .sorted { $0.totalSecs > $1.totalSecs }
    }

    init() {
        let df = DateFormatter()
        df.dateFormat = "yyyy-MM-dd"
        self.selectedDate = df.string(from: Date())
        reload(flushDaemon: true, jumpToLatest: true)
    }

    func reload(flushDaemon: Bool = true, jumpToLatest: Bool = false) {
        if flushDaemon {
            reader.signalDaemonFlush()
        }
        let dates = reader.fetchAvailableDates()
        self.availableDates = dates
        if !dates.isEmpty && !dates.contains(selectedDate) {
            self.selectedDate = dates[0]
        }
        let fetched = reader.fetchSessions(forDate: selectedDate, query: searchQuery)
        self.allSessionsForDate = fetched
        rebuildFilteredTimeline(jumpToLatest: jumpToLatest)
    }

    func selectDate(_ date: String) {
        selectedDate = date
        selectedAppFilter = nil
        FrameImageCache.shared.clear()
        ocrCache.removeAll()
        reload(flushDaemon: false, jumpToLatest: true)
    }

    func applySearch() {
        reload(flushDaemon: false, jumpToLatest: true)
    }

    func toggleAppFilter(_ appName: String?) {
        if selectedAppFilter == appName {
            selectedAppFilter = nil
        } else {
            selectedAppFilter = appName
        }
        rebuildFilteredTimeline(jumpToLatest: true)
    }

    private func rebuildFilteredTimeline(jumpToLatest: Bool) {
        let prevSessionId = currentSession?.id

        if let filter = selectedAppFilter {
            filteredSessions = allSessionsForDate.filter { $0.appName == filter }
        } else {
            filteredSessions = allSessionsForDate
        }

        var points: [ShuttlePoint] = []
        for (sIdx, sess) in filteredSessions.enumerated() {
            if sess.frames.isEmpty {
                points.append(ShuttlePoint(
                    id: "s-\(sess.id)",
                    sessionIndex: sIdx,
                    frameIndexInSession: nil,
                    timestamp: sess.startedAt,
                    session: sess,
                    frame: nil
                ))
            } else {
                for (fIdx, fr) in sess.frames.enumerated() {
                    points.append(ShuttlePoint(
                        id: "f-\(fr.id)",
                        sessionIndex: sIdx,
                        frameIndexInSession: fIdx,
                        timestamp: fr.capturedAt,
                        session: sess,
                        frame: fr
                    ))
                }
            }
        }

        self.shuttlePoints = points

        if points.isEmpty {
            currentPointIndex = 0
            currentImage = nil
            currentOcrBoxes = []
            inspectorSession = nil
            return
        }

        let targetIdx: Int
        if jumpToLatest {
            targetIdx = points.count - 1
        } else if let prevId = prevSessionId,
                  let foundIdx = points.lastIndex(where: { $0.session.id == prevId }) {
            targetIdx = foundIdx
        } else {
            targetIdx = min(currentPointIndex, points.count - 1)
        }

        setCurrentIndex(targetIdx, hapticOnSessionChange: false)
        warmEntireDayKeyframes()
    }

    /// Pre-decode frames across the timeline in background so dragging feels 100% instantaneous like a video scrubber.
    private func warmEntireDayKeyframes() {
        let allFrames = shuttlePoints.compactMap { $0.frame }
        guard !allFrames.isEmpty else { return }
        if allFrames.count <= 160 {
            // Warm from latest backward so recent frames are ready first
            FrameImageCache.shared.prefetch(frames: Array(allFrames.reversed()))
        } else {
            // Warm neighbors + evenly spaced keyframes across the whole day
            var prioritized: [ShuttleFrame] = []
            let step = max(1, allFrames.count / 120)
            for i in stride(from: allFrames.count - 1, through: 0, by: -step) {
                prioritized.append(allFrames[i])
            }
            FrameImageCache.shared.prefetch(frames: prioritized)
        }
    }

    private func prefetchNeighbors(around index: Int) {
        guard !shuttlePoints.isEmpty else { return }
        let lo = max(0, index - 12)
        let hi = min(shuttlePoints.count - 1, index + 12)
        var nearby: [ShuttleFrame] = []
        nearby.reserveCapacity(hi - lo + 1)
        for i in lo...hi {
            if let f = shuttlePoints[i].frame {
                nearby.append(f)
            }
        }
        FrameImageCache.shared.prefetch(frames: nearby)
    }

    func beginScrubbing() {
        stopPlayback()
        if !isScrubbing {
            isScrubbing = true
        }
    }

    func endScrubbing() {
        if isScrubbing {
            isScrubbing = false
            settleHeavyMetadataNow()
        }
    }

    func setCurrentIndex(_ idx: Int, hapticOnSessionChange: Bool = true) {
        guard !shuttlePoints.isEmpty else { return }
        let clamped = max(0, min(idx, shuttlePoints.count - 1))
        let prevSessionId = currentSession?.id
        if clamped == currentPointIndex && currentImage != nil && !isScrubbing {
            return
        }

        currentPointIndex = clamped

        if hapticOnSessionChange, let prevId = prevSessionId, let newId = currentSession?.id, prevId != newId {
            NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
        }

        loadCurrentFrameImageFast()
        prefetchNeighbors(around: clamped)

        if isScrubbing {
            // Debounce OCR boxes & inspector text layout while actively dragging so image frames run at 120fps
            scheduleSettledMetadata()
        } else {
            settleHeavyMetadataNow()
        }
    }

    func stepFrame(delta: Int) {
        setCurrentIndex(currentPointIndex + delta, hapticOnSessionChange: true)
    }

    func stepSession(delta: Int) {
        guard let cur = currentPoint else { return }
        let targetSessionIdx = max(0, min(cur.sessionIndex + delta, filteredSessions.count - 1))
        if let targetPt = shuttlePoints.firstIndex(where: { $0.sessionIndex == targetSessionIdx }) {
            setCurrentIndex(targetPt, hapticOnSessionChange: true)
        }
    }

    func jumpToSession(id: Int64) {
        if let idx = shuttlePoints.firstIndex(where: { $0.session.id == id }) {
            setCurrentIndex(idx, hapticOnSessionChange: false)
        }
    }

    func togglePlayback() {
        if isPlaying {
            stopPlayback()
        } else {
            if currentPointIndex >= shuttlePoints.count - 1 {
                setCurrentIndex(0, hapticOnSessionChange: false)
            }
            isPlaying = true
            playTimer = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in
                guard let self = self else { return }
                if self.currentPointIndex < self.shuttlePoints.count - 1 {
                    self.setCurrentIndex(self.currentPointIndex + 1, hapticOnSessionChange: false)
                } else {
                    self.stopPlayback()
                }
            }
        }
    }

    func stopPlayback() {
        isPlaying = false
        playTimer?.invalidate()
        playTimer = nil
    }

    private func loadCurrentFrameImageFast() {
        guard let frame = currentFrame else {
            requestedFrameId = -1
            currentImage = nil
            return
        }

        requestedFrameId = frame.id

        // Fast path: instant RAM hit (< 0.2ms, 0 main-thread decoding!)
        if let hit = FrameImageCache.shared.cachedImage(for: frame.id) {
            currentImage = hit
            return
        }

        // Async fallback: decode on background queue; drop stale results if user already scrubbed past
        FrameImageCache.shared.loadAsync(frame: frame) { [weak self] decodedId, img in
            guard let self = self, self.requestedFrameId == decodedId else { return }
            self.currentImage = img
        }
    }

    private func scheduleSettledMetadata() {
        settleWorkItem?.cancel()
        let item = DispatchWorkItem { [weak self] in
            self?.settleHeavyMetadataNow()
        }
        settleWorkItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.10, execute: item)
    }

    private func settleHeavyMetadataNow() {
        settleWorkItem?.cancel()
        inspectorSession = currentSession

        guard let frame = currentFrame else {
            currentOcrBoxes = []
            cachedOcrFrameId = -1
            return
        }

        if cachedOcrFrameId == frame.id {
            return
        }
        cachedOcrFrameId = frame.id

        if let cached = ocrCache[frame.id] {
            currentOcrBoxes = cached
            return
        }

        guard let blob = frame.ocrBoxesBlob else {
            currentOcrBoxes = []
            return
        }

        let targetId = frame.id
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let boxes = ZstdDecompressor.shared.decompressBoxes(from: blob)
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.ocrCache[targetId] = boxes
                if self.cachedOcrFrameId == targetId {
                    self.currentOcrBoxes = boxes
                }
            }
        }
    }

    func copyToClipboard(_ text: String, label: String? = nil) {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)

        let preview = label ?? (text.count > 26 ? String(text.prefix(26)) + "…" : text)
        showToast("已复制: \(preview)")
    }

    func showToast(_ msg: String) {
        toastWorkItem?.cancel()
        withAnimation(.easeOut(duration: 0.15)) {
            toastMessage = msg
        }
        let item = DispatchWorkItem { [weak self] in
            withAnimation(.easeIn(duration: 0.25)) {
                self?.toastMessage = nil
            }
        }
        toastWorkItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.8, execute: item)
    }
}
