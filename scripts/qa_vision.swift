// Build with the real Swift bridge. Only synthetic, in-memory windows are used.
import AppKit

@main
struct VisionReplay {
    static func render(_ boxes: [OcrBoxPayload], dark: Bool, terminal: Bool) -> [OcrBoxPayload] {
        let w = 1600, h = 1000
        let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                            space: CGColorSpaceCreateDeviceRGB(),
                            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        ctx.setFillColor((dark ? NSColor.black : .white).cgColor)
        ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
        defer { NSGraphicsContext.restoreGraphicsState() }
        let font = terminal ? NSFont.monospacedSystemFont(ofSize: 24, weight: .regular)
                            : NSFont.systemFont(ofSize: 24)
        for box in boxes {
            let point = NSPoint(x: CGFloat(box.x)*CGFloat(w), y: (1-CGFloat(box.y))*CGFloat(h)-30)
            (box.text as NSString).draw(at: point, withAttributes: [
                .font: font, .foregroundColor: dark ? NSColor.white : NSColor.black
            ])
        }
        let image = ctx.makeImage()!
        return runVisionOCR(image: image, useFastMode: false, luma: computeLumaSignature(image: image)!)
    }

    struct Sample: Decodable {
        var id: String
        var dark: Bool
        var terminal: Bool
        var boxes: [OcrBoxPayload]
    }
    static func main() throws {
        let frames = try JSONDecoder().decode([Sample].self, from: FileHandle.standardInput.readDataToEndOfFile())
        var results = [String: [OcrBoxPayload]]()
        for frame in frames where results[frame.id] == nil {
            results[frame.id] = autoreleasepool {
                render(frame.boxes, dark: frame.dark, terminal: frame.terminal)
            }
        }
        FileHandle.standardOutput.write(try JSONEncoder().encode(results))
    }
}
