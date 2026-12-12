import Foundation
import SQLite3
import Darwin

// MARK: - Domain Models

struct ShuttleOcrBox: Codable, Identifiable, Hashable {
    var id: String { "\(text)-\(x)-\(y)" }
    let text: String
    let x: Float
    let y: Float
    let w: Float
    let h: Float
    let confidence: Float
}

struct ShuttleFrame: Identifiable, Hashable {
    let id: Int64
    let sessionId: Int64
    let imagePath: String
    let capturedAt: Int64
    let ocrBoxesBlob: Data?

    var fileExists: Bool {
        !imagePath.isEmpty && FileManager.default.fileExists(atPath: imagePath)
    }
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
}

// MARK: - Dynamic libzstd Decompressor (Zero External Swift Package Dependencies)

final class ZstdDecompressor {
    static let shared = ZstdDecompressor()

    private typealias GetFrameContentSizeFn = @convention(c) (UnsafeRawPointer, Int) -> UInt64
    private typealias DecompressFn = @convention(c) (UnsafeMutableRawPointer, Int, UnsafeRawPointer, Int) -> Int
    private typealias IsErrorFn = @convention(c) (Int) -> UInt32

    private var getSizeFn: GetFrameContentSizeFn?
    private var decompressFn: DecompressFn?
    private var isErrorFn: IsErrorFn?

    private init() {
        let candidatePaths = [
            "/opt/homebrew/lib/libzstd.dylib",
            "/usr/local/lib/libzstd.dylib",
            "/opt/homebrew/opt/zstd/lib/libzstd.dylib",
            "libzstd.dylib"
        ]
        for path in candidatePaths {
            if let handle = dlopen(path, RTLD_NOW) {
                if let sSym = dlsym(handle, "ZSTD_getFrameContentSize"),
                   let dSym = dlsym(handle, "ZSTD_decompress"),
                   let eSym = dlsym(handle, "ZSTD_isError") {
                    getSizeFn = unsafeBitCast(sSym, to: GetFrameContentSizeFn.self)
                    decompressFn = unsafeBitCast(dSym, to: DecompressFn.self)
                    isErrorFn = unsafeBitCast(eSym, to: IsErrorFn.self)
                    break
                }
            }
        }
    }

    func decompressBoxes(from data: Data) -> [ShuttleOcrBox] {
        guard let getSize = getSizeFn,
              let decomp = decompressFn,
              let isErr = isErrorFn,
              !data.isEmpty else {
            return []
        }

        let decoded: Data? = data.withUnsafeBytes { rawBuf -> Data? in
            guard let srcPtr = rawBuf.baseAddress else { return nil }
            let frameSize = getSize(srcPtr, data.count)
            // ZSTD_CONTENTSIZE_UNKNOWN = (0ULL - 1), ZSTD_CONTENTSIZE_ERROR = (0ULL - 2)
            let cap: Int
            if frameSize == UInt64.max || frameSize == UInt64.max - 1 || frameSize == 0 || frameSize > 8_000_000 {
                cap = min(max(data.count * 8, 65536), 4_000_000)
            } else {
                cap = Int(frameSize)
            }
            var outData = Data(count: cap)
            let written = outData.withUnsafeMutableBytes { dstBuf -> Int in
                guard let dstPtr = dstBuf.baseAddress else { return 0 }
                return decomp(dstPtr, cap, srcPtr, data.count)
            }
            if isErr(written) != 0 || written <= 0 {
                return nil
            }
            outData.count = written
            return outData
        }

        guard let jsonData = decoded else { return [] }
        return (try? JSONDecoder().decode([ShuttleOcrBox].self, from: jsonData)) ?? []
    }
}

// MARK: - Read-Only SQLite Reader for ~/.local/share/capy/capy.db

final class CapyDatabaseReader {
    let dbPath: String
    let pidFilePath: String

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
        self.dbPath = (base as NSString).appendingPathComponent("capy.db")
        self.pidFilePath = (base as NSString).appendingPathComponent("capyd.pid")
    }

    /// Signal running `capyd` via SIGUSR1 to flush buffered L4 session before refreshing UI.
    func signalDaemonFlush() {
        guard let raw = try? String(contentsOfFile: pidFilePath, encoding: .utf8),
              let pid = Int32(raw.trimmingCharacters(in: .whitespacesAndNewlines)),
              pid > 0 else {
            return
        }
        if kill(pid, SIGUSR1) == 0 {
            usleep(75_000) // 75ms for SQLite WAL commit
        }
    }

    private func openReadOnly() -> OpaquePointer? {
        guard FileManager.default.fileExists(atPath: dbPath) else { return nil }
        var db: OpaquePointer?
        let rc = sqlite3_open_v2(dbPath, &db, SQLITE_OPEN_READONLY | SQLITE_OPEN_NOMUTEX, nil)
        if rc != SQLITE_OK {
            if let db = db { sqlite3_close(db) }
            return nil
        }
        sqlite3_busy_timeout(db, 2000)
        return db
    }

    func fetchAvailableDates() -> [String] {
        guard let db = openReadOnly() else { return [] }
        defer { sqlite3_close(db) }

        let sql = """
            SELECT DISTINCT date(started_at, 'unixepoch', 'localtime') AS d
            FROM sessions
            ORDER BY d DESC
            LIMIT 60
        """
        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { return [] }
        defer { sqlite3_finalize(stmt) }

        var dates: [String] = []
        while sqlite3_step(stmt) == SQLITE_ROW {
            if let cStr = sqlite3_column_text(stmt, 0) {
                dates.append(String(cString: cStr))
            }
        }
        return dates
    }

    func fetchSessions(forDate dateStr: String, query: String? = nil) -> [ShuttleSession] {
        guard let db = openReadOnly() else { return [] }
        defer { sqlite3_close(db) }

        let trimmedQ = query?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let useSearch = !trimmedQ.isEmpty

        let sql: String
        if useSearch {
            sql = """
                SELECT id, source_type, app_bundle_id, app_name, COALESCE(window_title, ''),
                       url, context_anchor, content, token_estimate, started_at, ended_at
                FROM sessions
                WHERE date(started_at, 'unixepoch', 'localtime') = ?1
                  AND (
                      content LIKE ?2
                      OR COALESCE(window_title, '') LIKE ?2
                      OR COALESCE(url, '') LIKE ?2
                      OR app_name LIKE ?2
                      OR COALESCE(context_anchor, '') LIKE ?2
                  )
                ORDER BY started_at ASC
            """
        } else {
            sql = """
                SELECT id, source_type, app_bundle_id, app_name, COALESCE(window_title, ''),
                       url, context_anchor, content, token_estimate, started_at, ended_at
                FROM sessions
                WHERE date(started_at, 'unixepoch', 'localtime') = ?1
                ORDER BY started_at ASC
            """
        }

        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { return [] }
        defer { sqlite3_finalize(stmt) }

        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        sqlite3_bind_text(stmt, 1, dateStr, -1, transient)
        if useSearch {
            let pat = "%\(trimmedQ)%"
            sqlite3_bind_text(stmt, 2, pat, -1, transient)
        }

        var sessions: [ShuttleSession] = []
        var idList: [Int64] = []

        while sqlite3_step(stmt) == SQLITE_ROW {
            let id = sqlite3_column_int64(stmt, 0)
            let sourceType = colText(stmt, 1) ?? "screen"
            let bundleId = colText(stmt, 2) ?? ""
            let appName = colText(stmt, 3) ?? "Unknown"
            let title = colText(stmt, 4) ?? ""
            let url = colText(stmt, 5)
            let anchor = colText(stmt, 6)
            let content = colText(stmt, 7) ?? ""
            let tokens = sqlite3_column_int64(stmt, 8)
            let startedAt = sqlite3_column_int64(stmt, 9)
            let endedAt = sqlite3_column_int64(stmt, 10)

            sessions.append(ShuttleSession(
                id: id,
                sourceType: sourceType,
                appBundleId: bundleId,
                appName: appName,
                windowTitle: title,
                url: (url?.isEmpty == false) ? url : nil,
                contextAnchor: (anchor?.isEmpty == false) ? anchor : nil,
                content: content,
                tokenEstimate: tokens,
                startedAt: startedAt,
                endedAt: endedAt,
                frames: []
            ))
            idList.append(id)
        }

        if idList.isEmpty {
            return sessions
        }

        let framesBySession = fetchFrames(db: db, sessionIds: idList)
        for idx in sessions.indices {
            sessions[idx].frames = framesBySession[sessions[idx].id] ?? []
        }

        return sessions
    }

    private func fetchFrames(db: OpaquePointer, sessionIds: [Int64]) -> [Int64: [ShuttleFrame]] {
        let placeholders = sessionIds.map { String($0) }.joined(separator: ",")
        let sql = """
            SELECT id, session_id, video_chunk_path, ocr_boxes_zstd, captured_at
            FROM frames
            WHERE session_id IN (\(placeholders))
            ORDER BY captured_at ASC
        """
        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { return [:] }
        defer { sqlite3_finalize(stmt) }

        var map: [Int64: [ShuttleFrame]] = [:]
        while sqlite3_step(stmt) == SQLITE_ROW {
            let id = sqlite3_column_int64(stmt, 0)
            let sid = sqlite3_column_int64(stmt, 1)
            let path = colText(stmt, 2) ?? ""
            var blobData: Data? = nil
            if let bytes = sqlite3_column_blob(stmt, 3) {
                let len = Int(sqlite3_column_bytes(stmt, 3))
                if len > 0 {
                    blobData = Data(bytes: bytes, count: len)
                }
            }
            let capturedAt = sqlite3_column_int64(stmt, 4)
            let frame = ShuttleFrame(
                id: id,
                sessionId: sid,
                imagePath: path,
                capturedAt: capturedAt,
                ocrBoxesBlob: blobData
            )
            map[sid, default: []].append(frame)
        }
        return map
    }

    private func colText(_ stmt: OpaquePointer?, _ idx: Int32) -> String? {
        guard let cStr = sqlite3_column_text(stmt, idx) else { return nil }
        return String(cString: cStr)
    }
}
