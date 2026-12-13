import Foundation
import Darwin

// MARK: - Domain Models

struct ShuttleFrame: Identifiable, Hashable {
    let id: Int64
    let sessionId: Int64
    let imagePath: String
    let capturedAt: Int64
    let ocrBoxesBlob: Data?
    let matchedTerm: String?
}

struct ShuttleSession: Identifiable, Hashable {
    let id: Int64
    let sourceType: String
    let appBundleId: String
    let appName: String
    let windowTitle: String
    let url: String?
    let contextAnchor: String?
    let content: String
    let tokenEstimate: Int64
    let startedAt: Int64
    let endedAt: Int64
    let searchTerms: [String]
    var frames: [ShuttleFrame]

    var durationSecs: Int64 {
        max(1, endedAt - startedAt)
    }

    var displayTitle: String {
        let trimmed = windowTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { return trimmed }
        if let u = url, !u.isEmpty { return u }
        return appName
    }

    var searchExcerpt: String? {
        for term in searchTerms {
            for field in [content, windowTitle, appName, url ?? "", contextAnchor ?? ""] {
                guard let hit = field.range(of: term, options: .caseInsensitive) else { continue }
                let before = field[..<hit.lowerBound].suffix(60)
                let after = field[hit.upperBound...].prefix(120)
                return (before + field[hit] + after).split(whereSeparator: \.isWhitespace).joined(separator: " ")
            }
        }
        return nil
    }
}

// MARK: - Frame-local OCR data

struct ZstdDecompressor {
    static let shared = ZstdDecompressor()

    func decompressBoxes(from data: Data) -> [ShuttleOcrBox] {
        guard !data.isEmpty else { return [] }
        let limit = 8 * 1024 * 1024 // Same bound as decompress_ocr_boxes in the CLI.
        let decoded: Data? = data.withUnsafeBytes { source in
            let size = ZSTD_getFrameContentSize(source.baseAddress, source.count)
            let unknown = size == UInt64.max // Streaming encoder omits the content size.
            guard unknown || (size > 0 && size <= UInt64(limit)) else { return nil }
            var capacity = unknown ? 65536 : Int(size)
            while capacity <= limit {
                var output = Data(count: capacity)
                let written = output.withUnsafeMutableBytes { destination in
                    ZSTD_decompress(destination.baseAddress, capacity, source.baseAddress, source.count)
                }
                if ZSTD_isError(written) == 0 {
                    output.count = written
                    return output
                }
                guard unknown else { return nil }
                capacity *= 2
            }
            return nil
        }
        guard let decoded else { return [] }
        return (try? JSONDecoder().decode([ShuttleOcrBox].self, from: decoded)) ?? []
    }
}

// MARK: - Encrypted Database Reader (delegates to Keychain-authorized `capy` CLI)

private struct ShuttleFramePayload: Decodable {
    let id: Int64
    let session_id: Int64
    let image_path: String
    let captured_at: Int64
    let ocr_boxes_zstd_b64: String?
}

private struct ShuttleSessionPayload: Decodable {
    let id: Int64
    let search_terms: [String]?
    let source_type: String
    let app_bundle_id: String
    let app_name: String
    let window_title: String
    let url: String?
    let context_anchor: String?
    let content: String
    let token_estimate: Int64
    let started_at: Int64
    let ended_at: Int64
    let frames: [ShuttleFramePayload]
}

final class CapyDatabaseReader {
    let dataDir: String
    let dbPath: String

    init(dataDir: String? = nil) {
        let base: String
        if let custom = dataDir, !custom.isEmpty {
            base = custom
        } else if let envDir = ProcessInfo.processInfo.environment["CAPY_DATA_DIR"], !envDir.isEmpty {
            base = envDir
        } else {
            base = FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent(".local/share/capy").path
        }
        self.dataDir = base
        self.dbPath = (base as NSString).appendingPathComponent("capy.db")
    }

    func resolveCapyBinary() -> URL? {
        let fm = FileManager.default
        if let envBin = ProcessInfo.processInfo.environment["CAPY_BIN"],
           !envBin.isEmpty,
           fm.isExecutableFile(atPath: envBin) {
            return URL(fileURLWithPath: envBin)
        }
        let bundleDir = Bundle.main.bundleURL.deletingLastPathComponent()
        let home = fm.homeDirectoryForCurrentUser.path
        let candidates = [
            bundleDir.appendingPathComponent("capy").path,
            (home as NSString).appendingPathComponent(".local/bin/capy"),
            "/opt/homebrew/bin/capy",
            "/usr/local/bin/capy",
        ]
        for path in candidates {
            if fm.isExecutableFile(atPath: path) {
                return URL(fileURLWithPath: path)
            }
        }
        return nil
    }

    // One process per serial decode queue. The CLI owns the key and only returns
    // authenticated frames referenced by the database, never a plaintext file URL.
    private var frameProcess: Process?
    private var requests: FileHandle?
    private var responses: FileHandle?

    private func closeFrames() {
        try? requests?.close()
        try? responses?.close()
        requests = nil
        responses = nil
        frameProcess = nil
    }

    deinit { closeFrames() }

    private func readExactly(_ stream: FileHandle, _ size: Int) throws -> Data {
        var data = Data()
        while data.count < size {
            guard let part = try stream.read(upToCount: size - data.count), !part.isEmpty else {
                throw CocoaError(.fileReadCorruptFile)
            }
            data.append(part)
        }
        return data
    }

    func frameData(id: Int64) -> Data? {
        do {
            if frameProcess?.isRunning != true {
                closeFrames()
                guard let bin = resolveCapyBinary() else { return nil }
                let proc = Process()
                proc.executableURL = bin
                proc.arguments = ["--data-dir", dataDir, "shuttle-export", "frames"]
                let input = Pipe()
                let output = Pipe()
                proc.standardInput = input
                proc.standardOutput = output
                proc.standardError = FileHandle.nullDevice
                try proc.run()
                requests = input.fileHandleForWriting
                responses = output.fileHandleForReading
                frameProcess = proc
            }
            guard let input = requests, let output = responses else { return nil }
            try input.write(contentsOf: Data("\(id)\n".utf8))
            let length = try readExactly(output, 4).reduce(0) { ($0 << 8) | Int($1) }
            guard length != 0 else { return nil }
            guard length <= 64 * 1024 * 1024 else { throw CocoaError(.fileReadCorruptFile) }
            return try readExactly(output, length)
        } catch {
            closeFrames()
            return nil
        }
    }

    private func runCapyExport(args: [String]) -> Data? {
        guard let binURL = resolveCapyBinary() else { return nil }
        let proc = Process()
        proc.executableURL = binURL
        proc.arguments = ["--data-dir", dataDir, "shuttle-export"] + args
        let stdout = Pipe()
        proc.standardOutput = stdout
        proc.standardError = FileHandle.nullDevice
        do {
            try proc.run()
            let data = stdout.fileHandleForReading.readDataToEndOfFile()
            proc.waitUntilExit()
            guard proc.terminationStatus == 0 else { return nil }
            return data
        } catch {
            return nil
        }
    }

    func fetchAvailableDates(flush: Bool = false) -> [String]? {
        var args = ["dates", "--limit", "365"]
        if flush { args.append("--flush") }
        guard let data = runCapyExport(args: args),
              let dates = try? JSONDecoder().decode([String].self, from: data) else {
            return nil
        }
        return dates
    }

    func fetchSessions(forDate dateStr: String, query: String? = nil,
                       isCancelled: () -> Bool = { false }) -> [ShuttleSession]? {
        var args = ["sessions", "--date", dateStr]
        let trimmedQ = query?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmedQ.isEmpty {
            args.append(contentsOf: ["--query", trimmedQ])
        }
        guard let data = runCapyExport(args: args),
              let payloads = try? JSONDecoder().decode([ShuttleSessionPayload].self, from: data) else {
            return nil
        }

        var sessions: [ShuttleSession] = []
        for p in payloads {
            guard !isCancelled() else { return nil }
            // The CLI matches whole sessions. Only verified frames belong on
            // the search timeline. An empty frame list keeps a text-only hit.
            let terms = p.search_terms ?? (trimmedQ.isEmpty ? [] : [trimmedQ])
            var frames: [ShuttleFrame] = []
            for f in p.frames {
                guard !isCancelled() else { return nil }
                let blob: Data? = f.ocr_boxes_zstd_b64.flatMap { Data(base64Encoded: $0) }
                var matchedTerm: String?
                if !terms.isEmpty {
                    guard let blob else { continue }
                    let boxes = ZstdDecompressor.shared.decompressBoxes(from: blob)
                    matchedTerm = terms.first { term in boxes.contains { $0.matches(term) } }
                    guard matchedTerm != nil else { continue }
                }
                frames.append(ShuttleFrame(
                    id: f.id,
                    sessionId: f.session_id,
                    imagePath: f.image_path,
                    capturedAt: f.captured_at,
                    ocrBoxesBlob: blob,
                    matchedTerm: matchedTerm
                ))
            }
            sessions.append(ShuttleSession(
                id: p.id,
                sourceType: p.source_type,
                appBundleId: p.app_bundle_id,
                appName: p.app_name,
                windowTitle: p.window_title,
                url: p.url,
                contextAnchor: p.context_anchor,
                content: p.content,
                tokenEstimate: p.token_estimate,
                startedAt: p.started_at,
                endedAt: p.ended_at,
                searchTerms: terms,
                frames: frames
            ))
        }
        return sessions
    }
}
