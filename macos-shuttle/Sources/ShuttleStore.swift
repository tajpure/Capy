import SwiftUI
import AppKit
import ImageIO

// MARK: - Timeline and app indicators

enum RibbonPalette {
    // Resolve at draw time so cached segments follow appearance changes.
    private static func pair(_ light: UInt32, _ dark: UInt32) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let rgb = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light
            return NSColor(srgbRed: CGFloat(rgb >> 16) / 255,
                           green: CGFloat((rgb >> 8) & 255) / 255,
                           blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }

    static let accent = pair(0x365E88, 0x94BFDF)
    static let blue = pair(0x409DE0, 0x6BBDF4)
    static let sage = pair(0x60B878, 0x89D89C)
    static let honey = pair(0xE9A32C, 0xF8BC55)
    static let pine = pair(0x22AC96, 0x4ED5B9)
    static let slate = pair(0x607FA4, 0x91AFD1)
    static let lagoon = pair(0x27B1CC, 0x65D7EB)
    static let copper = pair(0xEB833C, 0xFFA465)
    static let indigo = pair(0x647FDC, 0x94AAFC)

    // Keep less common apps within the same range of brightness and chroma.
    static let fallback = [blue, sage, honey, pine, slate, lagoon, copper, indigo,
                           pair(0x52C0B2, 0x87E0CF), pair(0x599CC0, 0x8BC6E6),
                           pair(0xDEB653, 0xF4D17B), pair(0x96B54F, 0xBDD974)]
}

func appBrandColor(for appName: String, bundleId: String = "") -> Color {
    let lower = "\(appName) \(bundleId)".lowercased()
    if lower.contains("antigravity") || lower.contains("codex") { return RibbonPalette.indigo }
    if lower.contains("wechat") || lower.contains("微信") { return RibbonPalette.sage }
    if lower.contains("chrome") || lower.contains("safari") || lower.contains("arc") { return RibbonPalette.honey }
    if lower.contains("iterm") || lower.contains("terminal") || lower.contains("warp") { return RibbonPalette.blue }
    if lower.contains("cursor") || lower.contains("code") || lower.contains("zed") { return RibbonPalette.pine }
    if lower.contains("activity monitor") || lower.contains("activitymonitor") { return RibbonPalette.slate }
    if lower.contains("chatgpt") || lower.contains("todesk") || lower.contains("netease.uu") {
        return RibbonPalette.lagoon
    }
    if lower.contains("capy rec") || lower.contains("zoom") || lower.contains("lark")
        || lower.contains("feishu") || lower.contains("飞书") {
        return RibbonPalette.copper
    }

    var hash: UInt64 = 5381
    for u in lower.utf8 {
        hash = ((hash << 5) &+ hash) &+ UInt64(u)
    }
    // Mix the upper bits before reducing to a small palette. The trailing
    // space in names without a bundle ID otherwise clusters the low bits.
    hash ^= hash >> 16
    return RibbonPalette.fallback[Int(hash % UInt64(RibbonPalette.fallback.count))]
}

private let hmsFormatter: DateFormatter = {
    let df = DateFormatter()
    df.dateFormat = "HH:mm:ss"
    return df
}()
private let hmFormatter: DateFormatter = {
    let df = DateFormatter()
    df.dateFormat = "HH:mm"
    return df
}()

func formatTimeHMS(_ ts: Int64) -> String {
    hmsFormatter.string(from: Date(timeIntervalSince1970: TimeInterval(ts)))
}

func formatTimeHM(_ ts: Int64) -> String {
    hmFormatter.string(from: Date(timeIntervalSince1970: TimeInterval(ts)))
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

// A serial worker owns its reader and its CLI pipes. Discard superseded
// requests before starting another read, even during a rapid reverse drag.
private final class LatestWork {
    private let queue: OperationQueue

    init(_ name: String, qos: QualityOfService) {
        queue = OperationQueue()
        queue.name = name
        queue.qualityOfService = qos
        queue.maxConcurrentOperationCount = 1
    }

    func cancel() { queue.cancelAllOperations() }

    func replace(_ body: @escaping (Operation) -> Void) {
        cancel()
        let job = BlockOperation()
        job.addExecutionBlock { [weak job] in
            guard let job, !job.isCancelled else { return }
            body(job)
        }
        queue.addOperation(job)
    }
}

final class FrameImageCache {
    static let shared = FrameImageCache()

    private let cache: NSCache<NSNumber, NSImage> = {
        let c = NSCache<NSNumber, NSImage>()
        c.countLimit = 48
        c.totalCostLimit = 150 * 1024 * 1024 // ~150 MB decoded bitmap cap
        return c
    }()

    private let reader = CapyDatabaseReader()
    private let prefetchReader = CapyDatabaseReader()
    private let decodeQueue = LatestWork("com.capy.shuttle.decode", qos: .userInitiated)
    private let prefetchQueue = LatestWork("com.capy.shuttle.prefetch", qos: .utility)

    func cancelPending() {
        decodeQueue.cancel()
        prefetchQueue.cancel()
    }

    func cachedImage(for frameId: Int64) -> NSImage? {
        cache.object(forKey: NSNumber(value: frameId))
    }

    /// Synchronously decodes a HEIC/JPEG file into a ready-to-blit CGImage-backed NSImage on a background thread.
    private func decode(_ reader: CapyDatabaseReader, id: Int64, maxPixelSize: Int = 1440) -> (NSImage, Int)? {
        guard let data = reader.frameData(id: id),
              let source = CGImageSourceCreateWithData(data as CFData, nil) else {
            return nil
        }
        let opts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelSize
        ]
        guard let cgImg = CGImageSourceCreateThumbnailAtIndex(source, 0, opts as CFDictionary) else {
            guard let fallback = NSImage(data: data) else { return nil }
            let approxCost = max(1, Int(fallback.size.width * fallback.size.height * 4))
            return (fallback, approxCost)
        }
        let cost = max(1, cgImg.bytesPerRow * cgImg.height)
        return (NSImage(cgImage: cgImg, size: NSSize(width: cgImg.width, height: cgImg.height)), cost)
    }

    func loadAsync(frame: ShuttleFrame, completion: @escaping (Int64, NSImage?) -> Void) {
        let id = frame.id
        decodeQueue.replace { job in
            let image = self.cachedImage(for: id) ?? self.loadAndCache(self.reader, id: id, job: job)
            guard !job.isCancelled else { return }
            DispatchQueue.main.async { completion(id, image) }
        }
    }

    private func loadAndCache(_ reader: CapyDatabaseReader, id: Int64, job: Operation) -> NSImage? {
        guard !job.isCancelled, let (image, cost) = decode(reader, id: id), !job.isCancelled else { return nil }
        cache.setObject(image, forKey: NSNumber(value: id), cost: cost)
        return image
    }

    func prefetch(frames: [ShuttleFrame]) {
        prefetchQueue.replace { job in
            for frame in frames {
                if job.isCancelled { return }
                if self.cachedImage(for: frame.id) == nil {
                    _ = self.loadAndCache(self.prefetchReader, id: frame.id, job: job)
                }
            }
        }
    }

    func loadFullResolutionAsync(frame: ShuttleFrame, completion: @escaping (Int64, NSImage?) -> Void) {
        decodeQueue.replace { job in
            guard let data = self.reader.frameData(id: frame.id), !job.isCancelled,
                  let source = CGImageSourceCreateWithData(data as CFData, nil),
                  let cg = CGImageSourceCreateImageAtIndex(source, 0,
                      [kCGImageSourceShouldCacheImmediately: true] as CFDictionary),
                  !job.isCancelled else { return }
            let image = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
            DispatchQueue.main.async { completion(frame.id, image) }
        }
    }

    func clear() {
        cancelPending()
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

// Use the same point cells for hit testing, session boundaries and the needle.
// Rounding every tiny session up to a minimum width pushes late sessions offscreen.
struct TimelineScale {
    let count: Int
    let width: CGFloat
    private var span: CGFloat { max(1, width - 12) }

    func edge(_ index: Int) -> CGFloat {
        6 + span * CGFloat(index) / CGFloat(max(count, 1))
    }

    func center(_ index: Int) -> CGFloat {
        (edge(index) + edge(index + 1)) / 2
    }

    func index(at x: CGFloat) -> Int {
        let ratio = min(1, max(0, (x - 6) / span))
        return max(0, min(count - 1, Int(ratio * CGFloat(count))))
    }
}

struct RibbonSegment {
    let points: Range<Int>
    let color: Color
}

// MARK: - Observable Store

final class ShuttleStore: ObservableObject {
    private let reader = CapyDatabaseReader()
    private var reloadRevision = 0
    private let reloadQueue = LatestWork("com.capy.shuttle.sessions", qos: .userInitiated)
    private var pendingDeepLink: (sessionId: Int64, frameId: Int64?)?
    @Published private(set) var isReloading = false
    @Published private(set) var reloadFailed = false
    private(set) var segments: [RibbonSegment] = []
    private(set) var timelineRevision = 0

    @Published var availableDates: [String] = []
    @Published var selectedDate: String = ""
    @Published var searchQuery: String = ""
    private(set) var appliedQuery = ""
    @Published var selectedAppFilter: String? = nil

    @Published var allSessionsForDate: [ShuttleSession] = []
    @Published var filteredSessions: [ShuttleSession] = []
    @Published var shuttlePoints: [ShuttlePoint] = []
    @Published var currentPointIndex: Int = 0

    @Published var showOcrOverlay: Bool = true
    @Published var isFloatingAlwaysOnTop = false
    @Published var isPlaying: Bool = false
    @Published var playbackSpeed: Double = 1.0
    @Published var isScrubbing: Bool = false

    static let minZoomScale: CGFloat = 1.0
    static let maxZoomScale: CGFloat = 5.0
    @Published var zoomScale: CGFloat = 1.0
    @Published var zoomOffset: CGSize = .zero

    var isZoomed: Bool {
        zoomScale > 1.01
    }

    var zoomPercentLabel: String {
        "\(Int((zoomScale * 100).rounded()))%"
    }

    static let playbackSpeedOptions: [Double] = [0.5, 1.0, 2.0, 4.0]

    var playbackSpeedLabel: String {
        if playbackSpeed == floor(playbackSpeed) {
            return "\(Int(playbackSpeed))x"
        }
        return String(format: "%.1fx", playbackSpeed)
    }
    @Published var toastMessage: String? = nil

    private var cachedOcrFrameId: Int64 = -1
    private var requestRevision = 0
    private var requestedFrameId: Int64 = -1
    private var fullResLoadedFrameId: Int64 = -1
    private typealias DecodedFrame = (boxes: [ShuttleOcrBox], reading: OCRReading)
    private var ocrCache: [Int64: DecodedFrame] = [:]
    @Published private(set) var sessionReading = OCRReading()
    @Published private(set) var frameReading = OCRReading()
    @Published private(set) var inspectorFrameTime: Int64?
    @Published private(set) var isReadingFrame = false

    enum InspectorText { case frame, session, original }
    @Published private var preferredText = InspectorText.frame
    @Published var showsRecordList = false

    var hasFrameText: Bool {
        // During playback the decoded boxes still belong to the last settled frame.
        if isPlaying || isScrubbing { return currentFrame?.ocrBoxesBlob != nil }
        return isReadingFrame || !frameReading.blocks.isEmpty
    }

    var inspectorText: InspectorText {
        get { preferredText == .frame && !hasFrameText ? .session : preferredText }
        set { preferredText = newValue }
    }

    @Published var currentOcrBoxes: [ShuttleOcrBox] = []
    @Published private(set) var isLoadingImage = false
    @Published var currentImage: NSImage? = nil
    // Layout the inspector only for a settled selection.
    @Published var inspectorSession: ShuttleSession? = nil

    private var playTimer: Timer?
    private var toastWorkItem: DispatchWorkItem?
    private var lastHaptic: TimeInterval = 0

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

    static let ymdFormatter: DateFormatter = {
        let df = DateFormatter()
        df.locale = Locale(identifier: "en_US_POSIX")
        df.timeZone = TimeZone.current
        df.dateFormat = "yyyy-MM-dd"
        return df
    }()

    static func formatDateYMD(_ date: Date) -> String {
        ymdFormatter.string(from: date)
    }

    static func parseDateYMD(_ str: String) -> Date? {
        ymdFormatter.date(from: str)
    }

    var availableDateSet: Set<String> {
        Set(availableDates)
    }

    var selectedDateValue: Date {
        Self.parseDateYMD(selectedDate) ?? Date()
    }

    var todayDateString: String {
        Self.formatDateYMD(Date())
    }

    var canStepNextDay: Bool {
        selectedDate < todayDateString
    }

    init() {
        self.selectedDate = Self.formatDateYMD(Date())
        reload(flushDaemon: true, jumpToLatest: true, fallbackToLatestAvailableDate: true)
    }

    func reload(
        flushDaemon: Bool = true,
        jumpToLatest: Bool = false,
        fallbackToLatestAvailableDate: Bool = false
    ) {
        stopPlayback()
        isScrubbing = false
        isReloading = true
        reloadFailed = false
        reloadRevision &+= 1
        let revision = reloadRevision
        let date = selectedDate
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        reloadQueue.replace { [weak self, reader] job in
            let dates = reader.fetchAvailableDates(flush: flushDaemon)
            guard !job.isCancelled else { return }
            var target = date
            if let dates, let latest = dates.first, (fallbackToLatestAvailableDate || date.isEmpty),
               !dates.contains(date) {
                target = latest
            }
            let resolved = target
            let sessions = dates.flatMap { _ in
                reader.fetchSessions(forDate: resolved, query: query, isCancelled: { job.isCancelled })
            }
            DispatchQueue.main.async {
                guard let self, self.reloadRevision == revision, !job.isCancelled else { return }
                self.isReloading = false
                self.reloadFailed = sessions == nil
                self.availableDates = dates ?? []
                self.selectedDate = resolved
                // Do not leave a previous search's image visible while a new hit loads.
                if self.appliedQuery != query { self.currentImage = nil }
                self.appliedQuery = query
                self.allSessionsForDate = sessions ?? []
                self.rebuildFilteredTimeline(jumpToLatest: jumpToLatest)
                self.applyPendingDeepLinkIfLoaded()
            }
        }
    }

    func selectDate(_ date: String) {
        let trimmed = date.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != selectedDate else { return }
        selectedDate = trimmed
        selectedAppFilter = nil
        resetZoom()
        FrameImageCache.shared.clear()
        ocrCache.removeAll()
        reload(flushDaemon: false, jumpToLatest: true, fallbackToLatestAvailableDate: false)
    }

    func stepDay(delta: Int) {
        guard let next = Calendar.current.date(byAdding: .day, value: delta, to: selectedDateValue) else {
            return
        }
        let nextYMD = Self.formatDateYMD(next)
        let today = todayDateString
        let target = nextYMD > today ? today : nextYMD
        selectDate(target)
    }

    func selectToday() {
        selectDate(todayDateString)
    }

    func applySearch() {
        resetZoom()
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
        stopPlayback()
        isScrubbing = false
        preferredText = .frame
        FrameImageCache.shared.cancelPending()
        let prevSessionId = currentSession?.id

        if let filter = selectedAppFilter {
            filteredSessions = allSessionsForDate.filter { $0.appName == filter }
        } else {
            filteredSessions = allSessionsForDate
        }

        var points: [ShuttlePoint] = []
        segments.removeAll(keepingCapacity: true)
        timelineRevision &+= 1
        for (sIdx, sess) in filteredSessions.enumerated() {
            let start = points.count
            segments.append(RibbonSegment(points: start..<(start + max(1, sess.frames.count)),
                                          color: appBrandColor(for: sess.appName)))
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
            isLoadingImage = false
            currentImage = nil
            currentOcrBoxes = []
            cachedOcrFrameId = -1
            requestedFrameId = -1
            inspectorFrameTime = nil
            isReadingFrame = false
            sessionReading = OCRReading()
            frameReading = OCRReading()
            inspectorSession = nil
            return
        }

        let targetIdx: Int
        if jumpToLatest {
            // Prefer a verified full-phrase hit without reordering the timeline.
            targetIdx = appliedQuery.isEmpty ? points.count - 1 :
                points.lastIndex(where: { $0.frame?.matchedTerm == appliedQuery }) ?? points.count - 1
        } else if let prevId = prevSessionId,
                  let foundIdx = points.lastIndex(where: { $0.session.id == prevId }) {
            targetIdx = foundIdx
        } else {
            targetIdx = min(currentPointIndex, points.count - 1)
        }

        setCurrentIndex(targetIdx, hapticOnSessionChange: false, refresh: true)
    }

    private func prefetchNeighbors(around index: Int) {
        // Closest first. The whole day can be much larger than the cache.
        let offsets = isPlaying ? [1, 2, 3, 4, 5, 6] : [1, -1, 2, -2, 3, -3]
        let frames = offsets.compactMap { offset -> ShuttleFrame? in
            let i = index + offset
            guard shuttlePoints.indices.contains(i), let frame = shuttlePoints[i].frame,
                  !frame.imagePath.isEmpty else { return nil }
            return frame
        }
        FrameImageCache.shared.prefetch(frames: frames)
    }

    func beginScrubbing() {
        guard !isScrubbing, !shuttlePoints.isEmpty else { return }
        preferredText = .frame
        isScrubbing = true
        stopPlayback()
    }

    func endScrubbing() {
        guard isScrubbing else { return }
        isScrubbing = false
        if requestedFrameId != (currentFrame?.id ?? -1) { loadCurrentFrameImageFast() }
        prefetchNeighbors(around: currentPointIndex)
        settleHeavyMetadataNow()
    }

    func setCurrentIndex(_ idx: Int, hapticOnSessionChange: Bool = true, refresh: Bool = false) {
        guard !shuttlePoints.isEmpty else { return }
        let clamped = max(0, min(idx, shuttlePoints.count - 1))
        guard refresh || clamped != currentPointIndex else { return }
        let prevSessionId = currentSession?.id
        currentPointIndex = clamped

        if hapticOnSessionChange, prevSessionId != currentSession?.id,
           ProcessInfo.processInfo.systemUptime - lastHaptic > 0.06 {
            lastHaptic = ProcessInfo.processInfo.systemUptime
            NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
        }
        loadCurrentFrameImageFast()
        if !isScrubbing {
            prefetchNeighbors(around: clamped)
            if !isPlaying { settleHeavyMetadataNow() }
        }
    }

    func stepFrame(delta: Int) {
        stopPlayback()
        preferredText = .frame
        setCurrentIndex(currentPointIndex + delta, hapticOnSessionChange: true)
    }

    func stepSession(delta: Int) {
        stopPlayback()
        guard let cur = currentPoint else { return }
        preferredText = appliedQuery.isEmpty ? .session : .frame
        let targetSessionIdx = max(0, min(cur.sessionIndex + delta, filteredSessions.count - 1))
        setCurrentIndex(segments[targetSessionIdx].points.lowerBound, hapticOnSessionChange: true)
    }

    func jumpToSession(id: Int64) {
        stopPlayback()
        if let idx = shuttlePoints.firstIndex(where: { $0.session.id == id }) {
            preferredText = appliedQuery.isEmpty ? .session : .frame
            setCurrentIndex(idx, hapticOnSessionChange: false)
        }
    }

    func openDeepLink(sessionId: Int64, frameId: Int64?) {
        stopPlayback()
        pendingDeepLink = (sessionId, frameId)
        if !searchQuery.isEmpty || !appliedQuery.isEmpty {
            searchQuery = ""
            appliedQuery = ""
            selectedAppFilter = nil
            reload(flushDaemon: true, jumpToLatest: false)
            return
        }
        if !applyPendingDeepLinkIfLoaded() {
            reload(flushDaemon: true, jumpToLatest: false)
        }
    }

    @discardableResult
    private func applyPendingDeepLinkIfLoaded() -> Bool {
        guard let target = pendingDeepLink else { return false }
        let idx: Int?
        if let fid = target.frameId {
            idx = shuttlePoints.firstIndex(where: { $0.session.id == target.sessionId && $0.frame?.id == fid })
                ?? shuttlePoints.firstIndex(where: { $0.session.id == target.sessionId })
        } else {
            idx = shuttlePoints.firstIndex(where: { $0.session.id == target.sessionId })
        }
        if let idx {
            pendingDeepLink = nil
            preferredText = target.frameId != nil ? .frame : .session
            setCurrentIndex(idx, hapticOnSessionChange: false)
            showToast("Jumped to Session #\(target.sessionId)")
            return true
        }
        return false
    }

    func togglePlayback() {
        guard !isReloading, !isScrubbing, shuttlePoints.count > 1 else { return }
        if isPlaying {
            stopPlayback()
        } else {
            preferredText = .frame
            isPlaying = true
            if currentPointIndex >= shuttlePoints.count - 1 {
                setCurrentIndex(0, hapticOnSessionChange: false)
            }
            startPlayTimer()
        }
    }

    func cyclePlaybackSpeed() {
        if let idx = Self.playbackSpeedOptions.firstIndex(of: playbackSpeed) {
            playbackSpeed = Self.playbackSpeedOptions[(idx + 1) % Self.playbackSpeedOptions.count]
        } else {
            playbackSpeed = 1.0
        }
        if isPlaying {
            startPlayTimer()
        }
    }

    private func startPlayTimer() {
        playTimer?.invalidate()
        let interval = max(0.05, 0.25 / playbackSpeed)
        let timer = Timer(timeInterval: interval, repeats: true) { [weak self] timer in
            guard let self else { timer.invalidate(); return }
            // A slow frame must get a chance to display before advancing.
            guard !self.isLoadingImage else { return }
            if self.currentPointIndex < self.shuttlePoints.count - 1 {
                self.setCurrentIndex(self.currentPointIndex + 1, hapticOnSessionChange: false)
            } else {
                self.stopPlayback()
            }
        }
        playTimer = timer
        RunLoop.main.add(timer, forMode: .common)
    }

    func stopPlayback() {
        guard isPlaying else { return }
        isPlaying = false
        playTimer?.invalidate()
        playTimer = nil
        if !isScrubbing { settleHeavyMetadataNow() }
    }

    func setZoom(_ scale: CGFloat) {
        let clamped = max(Self.minZoomScale, min(Self.maxZoomScale, scale))
        if clamped <= 1.02 {
            zoomScale = 1.0
            zoomOffset = .zero
        } else {
            zoomScale = clamped
            loadFullResolutionIfNeeded()
        }
    }

    func zoomIn() {
        withAnimation(.easeOut(duration: 0.14)) {
            setZoom(zoomScale * 1.35)
        }
    }

    func zoomOut() {
        withAnimation(.easeOut(duration: 0.14)) {
            setZoom(zoomScale / 1.35)
        }
    }

    func toggleDoubleClickZoom() {
        withAnimation(.easeOut(duration: 0.18)) {
            if isZoomed {
                resetZoom()
            } else {
                setZoom(2.25)
            }
        }
    }

    func resetZoom() {
        zoomScale = 1.0
        zoomOffset = .zero
    }

    func releaseBackgroundCaches() {
        reloadRevision &+= 1
        reloadQueue.cancel()
        isReloading = false
        stopPlayback()
        isScrubbing = false
        isLoadingImage = false
        requestedFrameId = -1
        fullResLoadedFrameId = -1
        currentImage = nil
        FrameImageCache.shared.clear()
        ocrCache.removeAll()
    }

    func ensureCurrentImageLoaded() {
        if currentImage == nil {
            loadCurrentFrameImageFast()
        }
    }

    private func loadCurrentFrameImageFast() {
        let cache = FrameImageCache.shared
        // Let one preview finish even if input is faster than decoding. After
        // that preview, sample the newest position. Release always seeks exactly.
        if isScrubbing, isLoadingImage, let frame = currentFrame,
           !frame.imagePath.isEmpty, cache.cachedImage(for: frame.id) == nil { return }
        cache.cancelPending()
        requestRevision &+= 1
        let revision = requestRevision
        fullResLoadedFrameId = -1
        guard let frame = currentFrame, !frame.imagePath.isEmpty else {
            requestedFrameId = -1
            isLoadingImage = false
            currentImage = nil
            return
        }
        requestedFrameId = frame.id
        if let hit = cache.cachedImage(for: frame.id) {
            isLoadingImage = false
            currentImage = hit
            return
        }

        if !isLoadingImage { isLoadingImage = true }
        cache.loadAsync(frame: frame) { [weak self] decodedId, img in
            guard let self, self.requestRevision == revision, self.requestedFrameId == decodedId else { return }
            self.isLoadingImage = false
            self.currentImage = img
            if self.isScrubbing && self.currentFrame?.id != decodedId {
                self.loadCurrentFrameImageFast()
            } else if img != nil {
                self.loadFullResolutionIfNeeded()
            }
        }
    }

    private func loadFullResolutionIfNeeded() {
        guard isZoomed, !isScrubbing, !isPlaying, !isLoadingImage, let frame = currentFrame else { return }
        if fullResLoadedFrameId == frame.id { return }
        let targetId = frame.id
        let revision = requestRevision
        FrameImageCache.shared.loadFullResolutionAsync(frame: frame) { [weak self] decodedId, img in
            guard let self = self,
                  self.requestRevision == revision, self.requestedFrameId == decodedId,
                  self.isZoomed,
                  let fullImg = img else { return }
            self.fullResLoadedFrameId = targetId
            self.currentImage = fullImg
        }
    }

    private func settleHeavyMetadataNow() {
        let session = currentSession
        let terminal = OCRReading.isTerminal(session?.appBundleId ?? "")
        if inspectorSession?.id != session?.id || inspectorSession?.content != session?.content {
            sessionReading = OCRReading.session(session?.content ?? "", terminal: terminal)
        }
        inspectorSession = session
        inspectorFrameTime = currentFrame?.capturedAt

        guard let frame = currentFrame else {
            isReadingFrame = false
            frameReading = OCRReading()
            currentOcrBoxes = []
            cachedOcrFrameId = -1
            return
        }

        if isZoomed {
            loadFullResolutionIfNeeded()
        }

        if cachedOcrFrameId == frame.id {
            return
        }
        cachedOcrFrameId = frame.id

        if let cached = ocrCache[frame.id] {
            isReadingFrame = false
            currentOcrBoxes = cached.boxes
            frameReading = cached.reading
            return
        }

        // Never show or copy boxes from a previously selected frame while decoding.
        isReadingFrame = frame.ocrBoxesBlob != nil
        currentOcrBoxes = []
        frameReading = OCRReading()
        guard let blob = frame.ocrBoxesBlob else { return }

        let targetId = frame.id
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let boxes = ZstdDecompressor.shared.decompressBoxes(from: blob)
            let reading = OCRReading.frame(boxes, terminal: terminal)
            DispatchQueue.main.async {
                guard let self = self else { return }
                if self.ocrCache.count >= 64 { self.ocrCache.removeAll(keepingCapacity: true) }
                self.ocrCache[targetId] = (boxes, reading)
                if self.cachedOcrFrameId == targetId {
                    self.currentOcrBoxes = boxes
                    self.frameReading = reading
                    self.isReadingFrame = false
                }
            }
        }
    }

    func copyToClipboard(_ text: String, label: String? = nil) {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)

        let preview = label ?? (text.count > 26 ? String(text.prefix(26)) + "…" : text)
        showToast("Copied: \(preview)")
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
