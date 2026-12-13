import Foundation

// The same layout code runs in Shuttle and the read-only MCP process.
// Only the requested session text OR one decoded frame crosses this boundary.
private struct ReadingInput: Decodable {
    let bundle: String
    let text: String?
    let boxes: [ShuttleOcrBox]?
}

@_cdecl("capy_reading_blocks")
public func capyReadingBlocks(_ bytes: UnsafePointer<UInt8>, _ length: Int) -> UnsafeMutablePointer<CChar>? {
    autoreleasepool {
        guard let input = try? JSONDecoder().decode(ReadingInput.self, from: Data(bytes: bytes, count: length))
        else { return nil }
        let terminal = OCRReading.isTerminal(input.bundle)
        let reading: OCRReading
        if let boxes = input.boxes {
            reading = .frame(boxes, terminal: terminal)
        } else if let text = input.text {
            reading = .session(text, terminal: terminal)
        } else {
            return nil
        }
        guard let data = try? JSONEncoder().encode(reading.blocks) else { return nil }
        return strdup(String(decoding: data, as: UTF8.self))
    }
}
