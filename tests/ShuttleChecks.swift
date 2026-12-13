import AppKit
import Foundation

// Use real encrypted imports and the persistent CLI frame pipe, never a user's history.
@main
struct ShuttleChecks {
    static func seed(_ dir: URL, bin: String) throws {
        let start = Calendar.current.startOfDay(for: Date()).addingTimeInterval(3600)
        let base = Int(start.timeIntervalSince1970)
        var sessions: [[String: Any]] = []
        try FileManager.default.createDirectory(at: dir.appendingPathComponent("images"), withIntermediateDirectories: true)
        for i in 0..<120 {
            let path = "images/frame-\(i).jpg"
            let h = 720 + i
            let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 1440, pixelsHigh: h,
                bitsPerSample: 8, samplesPerPixel: 3, hasAlpha: false, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            memset(bitmap.bitmapData!, Int32(i), bitmap.bytesPerRow * h)
            try bitmap.representation(using: .jpeg, properties: [:])!.write(to: dir.appendingPathComponent(path))
            let at = base + i * 10
            var frame: [String: Any] = ["image_rel_path":path, "captured_at":at, "frame_offset_ms":0]
            if [52, 98, 99, 119].contains(i) {
                // One synthetic box ("运费规则"), as in OCRReadingChecks.
                frame["ocr_boxes_zstd_b64"] = "KLUv/QRYaQIAW3sidGV4dCI6Iui/kOi0ueinhOWImSIsIngiOjAuMSwieSI6MC4yLCJ3IjowLjI1LCJoIjowLjAzMiwiY29uZmlkZW5jZSI6MC45fV1X8ypc"
            }
            sessions.append(["id": i+1, "source_type":"screen", "app_name":"Terminal",
                "app_bundle_id":"com.apple.Terminal", "window_title":"test \(i)",
                "content":"frame \(i)", "token_estimate":2, "started_at":at, "ended_at":at+2,
                "frames":[frame]])
        }
        sessions.append(["id":121, "source_type":"screen", "app_name":"Notes",
            "app_bundle_id":"com.apple.Notes", "window_title":"Text only",
            "content":"without a screenshot", "token_estimate":5, "started_at":base+1200, "ended_at":base+1202])
        // A recorded terminal search for 微信. Only frames 1 and 3 contain 富贵主人.
        let hits = "KLUv/QRY2QIAW3sidGV4dCI6IuW+ruS/oSDmkJzntKIg5a+M6LS15Li75Lq6IiwieCI6MC4xLCJ5IjowLjIsInciOjAuMjUsImgiOjAuMDMyLCJjb25maWRlbmNlIjowLjl9Xdnjivc="
        let wechat = "KLUv/QRYOQIAW3sidGV4dCI6IuW+ruS/oSIsIngiOjAuMSwieSI6MC4yLCJ3IjowLjI1LCJoIjowLjAzMiwiY29uZmlkZW5jZSI6MC45fV3BLJec"
        let frames: [[String: Any]] = (0..<5).map { i in
            ["image_rel_path":"images/frame-\(i).jpg", "captured_at":base+1193+i,
             "frame_offset_ms":i*1000, "ocr_boxes_zstd_b64":i % 2 == 1 ? hits : wechat]
        }
        sessions.append(["id":122, "source_type":"screen", "app_name":"iTerm2",
            "app_bundle_id":"com.googlecode.iterm2", "window_title":"capy",
            "content":"微信 搜索 富贵主人", "token_estimate":5, "started_at":base+1193,
            "ended_at":base+1197, "frames":frames])
        let payload: [String: Any] = ["format_version":1,"exported_at":base,"app_version":"0.1.0",
            "includes_images":true,"session_count":sessions.count,"frame_count":125,"sessions":sessions]
        let json = dir.appendingPathComponent("backup.json")
        try JSONSerialization.data(withJSONObject: payload).write(to: json)
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: bin)
        proc.arguments = ["--config", dir.appendingPathComponent("config.toml").path, "--data-dir",dir.path,"import",json.path]
        proc.standardOutput = FileHandle.nullDevice
        try proc.run()
        proc.waitUntilExit()
        precondition(proc.terminationStatus == 0)
    }

    static func waitFor(_ label: String, until done: () -> Bool) {
        let limit = Date().addingTimeInterval(6)
        while !done() {
            if Date() >= limit { FileHandle.standardError.write(Data("Timed out: \(label)\n".utf8)); exit(1) }
            RunLoop.main.run(until: Date().addingTimeInterval(0.002))
        }
    }

    static func main() throws {
        precondition(appBrandColor(for: "微信") == appBrandColor(for: "WeChat"))
        precondition(appBrandColor(for: "Codex") != appBrandColor(for: "VS Code"))
        let unknown = (0..<64).map { appBrandColor(for: "Example \($0)") }
        precondition(Set(unknown).count > RibbonPalette.fallback.count / 2)
        precondition(unknown.allSatisfy { RibbonPalette.fallback.contains($0) })

        let env = ProcessInfo.processInfo.environment
        let dir = URL(fileURLWithPath: env["CAPY_DATA_DIR"]!)
        precondition(dir.lastPathComponent.hasPrefix("capy-shuttle-test.") && env["CAPY_DB_KEY"] != nil)
        try seed(dir, bin: env["CAPY_BIN"]!)
        let store = ShuttleStore()
        precondition(!store.isFloatingAlwaysOnTop, "Shuttle should launch unpinned")
        waitFor("initial load") { store.shuttlePoints.count == 126 }
        precondition(store.currentImage == nil && store.inspectorSession?.content == "without a screenshot")
        precondition(!store.hasFrameText && store.inspectorText == .session)
        store.toggleAppFilter("Terminal")
        waitFor("last frame") { store.shuttlePoints.count == 120 && store.currentImage?.size.height == 839 }
        waitFor("screen text") { store.frameReading.text == "运费规则" }
        precondition(store.inspectorText == .frame)
        store.inspectorText = .original
        precondition(store.inspectorText == .original)
        store.beginScrubbing()
        precondition(store.inspectorText == .frame)
        let start = ProcessInfo.processInfo.systemUptime
        for i in 0..<110 {
            store.setCurrentIndex(i, hapticOnSessionChange: false)
        }
        store.endScrubbing()
        let end = ProcessInfo.processInfo.systemUptime
        waitFor("final frame") { store.currentImage?.size.height == 829 }
        print(String(format:"110 seeks: %.1f ms dispatch, %.1f ms release to correct image",
                     (end-start)*1000, (ProcessInfo.processInfo.systemUptime-end)*1000))
        precondition(store.inspectorSession?.content == "frame 109")
        precondition(!store.hasFrameText && store.inspectorText == .session)
        var played: [Int] = []
        let observation = store.$currentImage.sink { image in
            if let image { played.append(Int(image.size.height) - 720) }
        }
        store.playbackSpeed = 4
        store.togglePlayback()
        waitFor("play to end") { !store.isPlaying && store.currentImage?.size.height == 839 }
        observation.cancel()
        precondition(played == Array(109...119), "Playback skipped a frame or delivered a stale image")
        precondition(store.currentPointIndex == 119 && store.inspectorSession?.content == "frame 119")
        precondition(store.inspectorText == .frame)
        store.togglePlayback()
        precondition(store.currentPointIndex == 0 && store.isPlaying)
        store.beginScrubbing()
        precondition(!store.isPlaying)
        store.setCurrentIndex(23, hapticOnSessionChange: false)
        store.endScrubbing()
        waitFor("reverse seek") { store.currentImage?.size.height == 743 }
        precondition(store.inspectorSession?.content == "frame 23")
        // More input than a decoder can service must still yield intermediate previews.
        var previews = Set<CGFloat>()
        store.beginScrubbing()
        for i in (24..<100) {
            store.setCurrentIndex(i, hapticOnSessionChange: false)
            RunLoop.main.run(until: Date().addingTimeInterval(0.004))
            if let image = store.currentImage { previews.insert(image.size.height) }
        }
        store.endScrubbing()
        waitFor("settle after sustained drag") { store.currentImage?.size.height == 819 }
        precondition(previews.count > 1 && store.inspectorSession?.content == "frame 99")
        precondition(store.inspectorText == .frame)
        print("Distinct previews during 76 timed seeks: \(previews.count)")
        store.togglePlayback()
        store.stepFrame(delta: -1)
        precondition(!store.isPlaying && store.currentPointIndex == 98)
        store.showsRecordList = true
        store.jumpToSession(id: store.filteredSessions[99].id)
        precondition(store.inspectorText == .session && store.hasFrameText && store.showsRecordList)
        store.stepFrame(delta: -1)
        precondition(store.inspectorText == .frame && store.currentPointIndex == 98)
        store.stepSession(delta: 1)
        precondition(store.inspectorText == .session && store.currentPointIndex == 99)
        store.toggleAppFilter("Notes")
        store.togglePlayback()
        precondition(!store.isPlaying && store.currentImage == nil)
        store.toggleAppFilter("missing")
        store.togglePlayback()
        precondition(store.shuttlePoints.isEmpty && !store.isPlaying && store.currentImage == nil)
        store.toggleAppFilter(nil)
        store.searchQuery = "frame 10"
        store.applySearch()
        store.searchQuery = "frame 52"
        store.applySearch()
        waitFor("only most recent reload applied") { !store.isReloading }
        precondition(store.shuttlePoints.count == 1 && store.inspectorSession?.content == "frame 52")
        precondition(store.currentFrame == nil && store.currentImage == nil && store.currentOcrBoxes.isEmpty)
        precondition(store.inspectorSession?.searchExcerpt == "frame 52")
        precondition(store.inspectorText == .session && store.showsRecordList)
        store.searchQuery = " 富贵的 "
        store.applySearch()
        waitFor("partial Chinese search") { !store.isReloading && !store.isLoadingImage && !store.isReadingFrame }
        precondition(store.currentSession?.searchTerms == ["富贵的", "富贵", "贵的"])
        precondition(store.currentSession?.searchExcerpt == "微信 搜索 富贵主人")
        precondition(store.shuttlePoints.map { $0.frame?.matchedTerm } == ["富贵", "富贵"])
        precondition(store.currentImage?.size.height == 723)
        store.searchQuery = " 富贵 "
        store.applySearch()
        waitFor("terminal search") { !store.isReloading && !store.isLoadingImage && !store.isReadingFrame }
        precondition(store.shuttlePoints.count == 2 && store.currentPointIndex == 1)
        precondition(store.segments.count == 1 && store.segments[0].points == 0..<2)
        precondition(store.currentImage?.size.height == 723 && store.inspectorText == .frame)
        precondition(store.shuttlePoints.allSatisfy { point in
            guard let blob = point.frame?.ocrBoxesBlob else { return false }
            return ZstdDecompressor.shared.decompressBoxes(from: blob).contains { $0.text.contains("富贵主人") }
        })
        store.stepFrame(delta: -1)
        waitFor("previous hit") { store.currentImage?.size.height == 721 && store.frameReading.text.contains("富贵") }
        store.beginScrubbing()
        store.setCurrentIndex(12, hapticOnSessionChange: false)
        store.endScrubbing()
        waitFor("scrub to last hit") { store.currentImage?.size.height == 723 }
        store.jumpToSession(id: store.filteredSessions[0].id)
        waitFor("record opens on a hit") { store.currentImage?.size.height == 721 }
        precondition(store.currentPointIndex == 0 && store.inspectorText == .frame)
        var searchImages: [CGFloat] = []
        let searchObservation = store.$currentImage.sink { if let image = $0 { searchImages.append(image.size.height) } }
        store.togglePlayback()
        waitFor("play only hits") { !store.isPlaying && store.currentImage?.size.height == 723 }
        searchObservation.cancel()
        precondition(searchImages == [721, 723])
        store.searchQuery = "微信"
        store.applySearch()
        waitFor("newest matching frame") { !store.isReloading && store.currentImage?.size.height == 724 && !store.isReadingFrame }
        precondition(store.shuttlePoints.count == 5 && store.currentPointIndex == 4)
        precondition(store.inspectorText == .frame && store.currentOcrBoxes.first?.matches(store.appliedQuery) == true)
        store.searchQuery = ""
        store.applySearch()
        waitFor("clear search") { !store.isReloading && store.shuttlePoints.count == 126 }
        precondition(store.currentPointIndex == 125 && store.currentImage == nil)
        for n in [1, 2, 120, 10_000] {
            let scale = TimelineScale(count: n, width: 880)
            precondition(scale.index(at: -10) == 0 && scale.index(at: 900) == n - 1)
            for i in 0..<n { precondition(scale.index(at: scale.center(i)) == i) }
        }
        print("Shuttle checks passed")
    }
}
