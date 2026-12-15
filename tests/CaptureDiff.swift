// Synthetic images only. No screen, app or personal records are accessed.
import Foundation
import CoreGraphics
import CoreText

@main
struct CaptureDiff {
    static func checkWindowSelection() {
        typealias Window = [String: Any]
        let screen = CGRect(x: 0, y: 0, width: 1440, height: 900)
        func window(_ id: CGWindowID, _ rect: CGRect, pid: pid_t = 42, layer: Int = 0,
                    alpha: Double = 1, title: String = "") -> Window {
            [kCGWindowNumber as String: id, kCGWindowBounds as String: rect.dictionaryRepresentation,
             kCGWindowOwnerPID as String: pid, kCGWindowLayer as String: layer,
             kCGWindowAlpha as String: alpha, kCGWindowName as String: title]
        }
        func select(_ list: [Window], focus: CGRect? = nil, full: Bool = false,
                    bundle: String = "com.google.Chrome") -> CaptureWindow? {
            CaptureWindow(windows: list, frontPID: 42, bundle: bundle, focusedBounds: focus, fullscreen: full)
        }

        // Reproduce the four WindowServer surfaces in front-to-back order.
        // Choosing the first window >= 80 selects #2. Raising that to 120 selects #3.
        let tabs = window(1, CGRect(x: 0, y: 0, width: 1440, height: 41))
        let toolbarBounds = CGRect(x: 0, y: 41, width: 1440, height: 81)
        let toolbar = window(2, toolbarBounds)
        let strip = CGRect(x: 0, y: 0, width: 1440, height: 166)
        let backing = window(3, strip)
        let body = CGRect(x: 0, y: 122, width: 1440, height: 778)
        let page = window(4, body, title: "Article")
        let stack = [tabs, toolbar, backing, page]
        let visible = CGRect(x: 0, y: 166, width: 1440, height: 734)
        let selected = select(stack, focus: body, full: true)!
        precondition(selected.id == 4 && selected.rect == body && selected.title == "Article")
        func region(_ windows: [Window], crop: Bool = true) -> CGRect? {
            selected.verifiedRegion(windows: windows, displays: [screen], allowMenuCrop: crop)
        }
        precondition(region(stack) == visible)
        precondition(region(stack, crop: false) == nil)
        precondition(region([tabs, toolbar, page]) == body)
        precondition(region([backing, toolbar, tabs, page]) == visible)
        // A popup extending even one point past the cropped strip still blocks the page.
        let popup = window(20, CGRect(x: 300, y: 140, width: 220, height: 27), pid: 7)
        precondition(region([popup, backing, page]) == nil)
        precondition(region([backing, popup, page]) == nil)
        precondition(region([window(21, screen), page]) == nil)
        precondition(region([window(22, screen.divided(atDistance: 781, from: .minYEdge).slice), page]) == nil)
        precondition(region([window(23, screen.divided(atDistance: 780, from: .minYEdge).slice), page])?.height == 120)
        precondition(select(stack, full: true) == nil, "No focused bounds during Space transition")
        precondition(select([tabs, toolbar, backing], focus: body, full: true) == nil)
        precondition(select(stack, focus: toolbarBounds, full: true) == nil)

        // The browser body is captured in window-local pixels, not screen coordinates.
        // Cover the hidden 44 points in white and check real and downscaled rasters.
        for width in [1440, 1600, 2880] {
            let scale = CGFloat(width) / body.width
            let height = Int(body.height * scale)
            let hidden = Int(ceil((visible.minY - body.minY) * scale))
            let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                bytesPerRow: 0, space: CGColorSpaceCreateDeviceGray(),
                                bitmapInfo: CGImageAlphaInfo.none.rawValue)!
            ctx.setFillColor(gray: 1, alpha: 1)
            ctx.fill(CGRect(x: 0, y: height - hidden, width: width, height: hidden))
            let cropped = cropWindowImage(ctx.makeImage()!, window: selected.rect, region: region(stack)!)!
            precondition(cropped.width == width && cropped.height == height - hidden - 1)
            precondition(computeLumaSignature(image: cropped)!.allSatisfy { $0 == 0 })
        }

        // A different toolbar height, negative origin and no title on the page.
        let upper = CGRect(x: -328, y: -1080, width: 1920, height: 1080)
        for height: CGFloat in [79, 80, 81, 119, 120, 132, 180] {
            let header = upper.divided(atDistance: height, from: .minYEdge)
            let top = upper.divided(atDistance: height + 18, from: .minYEdge).slice
            let list = [window(5, header.slice), window(6, top), window(7, header.remainder), page]
            let target = select(list, focus: header.remainder, full: true, bundle: "com.microsoft.edgemac")!
            precondition(target.id == 7, "Selected toolbar at height \(height)")
            precondition(target.verifiedRegion(windows: list, displays: [screen, upper], allowMenuCrop: true)
                == upper.divided(atDistance: height + 18, from: .minYEdge).remainder)
        }

        // Ordinary windows keep z-order. A large background window or identical title
        // must not win over the focused document, even on a second display.
        let small = CGRect(x: 50, y: 60, width: 400, height: 300)
        let front = window(8, small, title: "Article")
        precondition(select([front, page])?.id == 8)
        precondition(select([page, front], focus: small)?.id == 8)
        precondition(select([window(9, screen)], focus: screen, full: true)?.id == 9)
        precondition(select([window(9, screen, pid: 7)]) == nil)
        precondition(select([window(0, screen)]) == nil)
        precondition(select([[:], window(10, screen, layer: 3), window(11, screen, alpha: 0.01),
                             window(12, screen, pid: 7), front])?.id == 8)
        for length: CGFloat in [79, 80, 81, 119, 120, 121] {
            for size in [CGSize(width: length, height: 300), CGSize(width: 300, height: length)] {
                let rect = CGRect(origin: .zero, size: size)
                let list = [window(13, rect)]
                let target = select(list, bundle: "com.apple.TextEdit")
                precondition((target != nil) == (length >= 120))
                precondition(target?.verifiedRegion(windows: list, displays: [screen], allowMenuCrop: true)
                    == (length >= 120 ? rect : nil))
            }
        }

        // Same geometry is insufficient to authorize cropping another app, a
        // named panel, a partial-width popup, or a non-fullscreen window.
        for blocker in [window(14, strip, pid: 7), window(14, strip, title: "Dialog"),
                        window(14, strip, layer: 3), window(14, strip.insetBy(dx: 1, dy: 0)),
                        window(14, strip.offsetBy(dx: 0, dy: 1)), window(14, small)] {
            precondition(region([blocker, page]) == nil)
        }
        for target in [select(stack, focus: body)!, select(stack, focus: body, full: true, bundle: "test.app")!] {
            precondition(target.verifiedRegion(windows: stack, displays: [screen], allowMenuCrop: true) == nil)
        }
        precondition(region([window(15, small, pid: 7, alpha: 0), page]) == body)
        precondition(region([page, window(15, small, pid: 7)]) == body)
        // Reject stale, moved, hidden or reassigned windows before taking any pixels.
        for changed in [window(16, body), window(4, body, pid: 7), window(4, body, alpha: 0),
                        window(4, body, layer: 3), window(4, body.offsetBy(dx: 1, dy: 0))] {
            precondition(region([changed]) == nil)
        }
        print("Window selection, fullscreen browser cropping and revalidation OK")
    }

    static func checkDockOcclusion() {
        let main = CGRect(x: 0, y: 0, width: 1440, height: 900)
        let terminal = CGRect(x: 0, y: 25, width: 1440, height: 804)
        let usable = windowServerRect(CGRect(x: 0, y: 70, width: 1440, height: 805), primaryHeight: 900)
        let upper = windowServerRect(CGRect(x: -328, y: 900, width: 1920, height: 1080), primaryHeight: 900)
        precondition(usable == CGRect(x: 0, y: 25, width: 1440, height: 805))
        precondition(upper == CGRect(x: -328, y: -1080, width: 1920, height: 1080))

        func overlay(_ bounds: CGRect, pid: Int32 = 42, name: String = "Dock",
                     layer: Int = Int(CGWindowLevelForKey(.dockWindow))) -> [String: Any] {
            [kCGWindowBounds as String: bounds.dictionaryRepresentation,
             kCGWindowOwnerPID as String: pid, kCGWindowLayer as String: layer,
             kCGWindowName as String: name, kCGWindowOwnerName as String: "程序坞"]
        }
        func blocked(_ rect: CGRect, _ windows: [[String: Any]]) -> Bool {
            isWindowObscured(rect, by: windows[...]) { pid, bounds in
                pid == 42 && bounds == main ? usable : nil
            }
        }
        let dock = overlay(main)
        precondition(!blocked(terminal, [dock]))
        precondition(!blocked(terminal.offsetBy(dx: 0, dy: -970), [dock]))
        precondition(blocked(terminal.offsetBy(dx: 0, dy: 2), [dock])) // enters Dock strip
        precondition(blocked(terminal.offsetBy(dx: 0, dy: -50), [dock])) // straddles displays
        precondition(blocked(terminal, [overlay(main, pid: 7)]))
        precondition(blocked(terminal, [overlay(main, name: "Panel")]))
        precondition(blocked(terminal, [overlay(main, layer: 0)]))
        precondition(blocked(terminal, [overlay(main.insetBy(dx: 10, dy: 10))]))
        let panel = overlay(CGRect(x: 20, y: 50, width: 200, height: 80), pid: 7, name: "Panel", layer: 0)
        precondition(blocked(terminal, [dock, panel]))
        precondition(blocked(terminal, [panel, dock]))

        let upperTerm = CGRect(x: -103, y: -919, width: 1440, height: 805)
        let pointer = CGRect(x: 251, y: -659, width: 9, height: 18)
        var cursor = overlay(pointer, name: "Cursor", layer: Int(CGWindowLevelForKey(.cursorWindow)))
        precondition(blocked(upperTerm, [cursor]))
        cursor[kCGWindowOwnerName as String] = "Window Server"
        precondition(!blocked(upperTerm, [cursor]))
        precondition(blocked(upperTerm, [cursor, overlay(pointer, name: "Panel", layer: 0)]))
        cursor[kCGWindowName as String] = "Other"
        precondition(blocked(upperTerm, [cursor]))

        let split = CGRect(x: 0, y: -787, width: 1440, height: 805)
        var bar = overlay(CGRect(x: 0, y: 0, width: 1440, height: 24),
                          name: "Menubar", layer: Int(CGWindowLevelForKey(.mainMenuWindow)))
        bar[kCGWindowOwnerName as String] = "Window Server"
        let above = [bar, dock][...]
        let screens = [main, upper]
        let visible = captureRegion(split, displays: screens, above: above, allowMenuCrop: true)!
        precondition(visible == CGRect(x: 0, y: -787, width: 1440, height: 787))
        precondition(!blocked(visible, [bar, dock]))
        precondition(captureRegion(split, displays: screens, above: above, allowMenuCrop: false) == nil)
        precondition(captureRegion(split, displays: screens, above: [], allowMenuCrop: true) == nil)
        precondition(captureRegion(split.offsetBy(dx: 0, dy: 10), displays: screens,
                                   above: above, allowMenuCrop: true) == nil)
        // The target itself overlaps the system bar, instead of crossing
        // into a neighboring display. AX cannot crop and must still refuse.
        let top = CGRect(x: 0, y: 0, width: 1440, height: 800)
        precondition(captureRegion(top, displays: [main], above: [bar][...], allowMenuCrop: true)
            == CGRect(x: 0, y: 24, width: 1440, height: 776))
        precondition(captureRegion(top, displays: [main], above: [bar][...], allowMenuCrop: false) == nil)
        for area in [usable, CGRect(x: 60, y: 0, width: 1380, height: 900),
                     CGRect(x: 0, y: 0, width: 1380, height: 900)] {
            func test(_ windows: [[String: Any]], crop: Bool = true) -> CGRect? {
                captureRegion(main, displays: [main], above: windows[...], allowMenuCrop: crop) {
                    pid, bounds in pid == 42 && bounds == main ? area : nil
                }
            }
            precondition(test([dock]) == area)
            precondition(test([dock], crop: false) == nil)
            precondition(test([overlay(main, pid: 7)]) == nil)
            precondition(test([dock, overlay(pointer.offsetBy(dx: 0, dy: 800), name: "Popup", layer: 0)]) == nil)
        }
        for scale in [1, 2] {
            let width = 1440 * scale, height = 805 * scale
            let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)!
            ctx.setFillColor(gray: 1, alpha: 1)
            ctx.fill(CGRect(x: 0, y: 0, width: width, height: 18 * scale))
            let cropped = cropWindowImage(ctx.makeImage()!, window: split, region: visible)!
            precondition(cropped.height == 787 * scale - 1 && cropped.width == width)
            precondition(computeLumaSignature(image: cropped)!.allSatisfy { $0 == 0 })
            // Paint all four excluded edges white around a black center.
            let center = CGRect(x: 20, y: 30, width: 1400, height: 735)
            ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
            ctx.setFillColor(gray: 0, alpha: 1)
            ctx.fill(CGRect(x: 20 * scale, y: 40 * scale, width: 1400 * scale, height: 735 * scale))
            let trimmed = cropWindowImage(ctx.makeImage()!, window: CGRect(origin: .zero, size: split.size), region: center)!
            precondition(trimmed.width == 1400 * scale - 2 && trimmed.height == 735 * scale - 2)
            precondition(computeLumaSignature(image: trimmed)!.allSatisfy { $0 == 0 })
        }
    }

    static func sample(_ status: String, _ dark: Bool, size: CGFloat = 16) -> CGImage {
        let ctx = CGContext(data: nil, width: 1600, height: 1000, bitsPerComponent: 8, bytesPerRow: 0,
                          space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)!
        ctx.setFillColor(gray: dark ? 0 : 1, alpha: 1)
        ctx.fill(CGRect(x: 0,y: 0,width: 1600,height: 1000))
        let font = CTFontCreateWithName("Menlo" as CFString, size, nil)
        let line = NSAttributedString(string: "shipping.js   " + status, attributes: [
            NSAttributedString.Key(kCTFontAttributeName as String):font,
            NSAttributedString.Key(kCTForegroundColorAttributeName as String):CGColor(gray: dark ? 1 : 0,alpha:1)
        ])
        ctx.textPosition = CGPoint(x:30,y:30)
        CTLineDraw(CTLineCreateWithAttributedString(line), ctx)
        return ctx.makeImage()!
    }
    static func checkVisibleTextAndRegions() {
        let win = CGRect(x: -1280, y: -400, width: 1280, height: 800)
        let row = CGRect(x: -1152, y: -240, width: 640, height: 40)
        precondition(normalizedTextBounds(row, in: win) == [0.1,0.2,0.5,0.05])
        precondition(normalizedTextBounds(row.offsetBy(dx: -200, dy: 0), in: win) == nil)
        let text = "中文🙂\r\n  a<=b\n\n\u{fffc}"
        let ns = text as NSString
        let rows = visibleRows(text, start: 75, window: win, lineAt: { i in
            let r = ns.lineRange(for: NSRange(location: i-75, length: 0))
            return CFRange(location: 75+r.location, length: r.length)
        }, boundsFor: { r in
            precondition(r.location >= 75 && r.location+r.length <= 75+ns.length)
            return row
        })!
        precondition(rows.map(\.text) == ["中文🙂","  a<=b","","\u{fffc}"])
        precondition(rows.map(\.coverage_safe) == [true,true,false,false])
        let wrapped = visibleRows("abcdef", start: 3, window: win, lineAt: { i in
            CFRange(location: i, length: 3)
        }, boundsFor: { _ in row })!
        precondition(wrapped.map(\.text) == ["abc","def"])
        precondition(visibleRows("abc", start: 1, window: win,
            lineAt: { _ in CFRange(location: 0, length: 1) }, boundsFor: { _ in row }) == nil)
        precondition(visibleRows("x", start: 0, window: win,
            lineAt: { _ in nil }, boundsFor: { _ in row.offsetBy(dx: -200, dy: 0) }) == nil)
        precondition(visibleRows(String(repeating: "a\n", count: 65), start: 0, window: win,
            lineAt: { _ in nil }, boundsFor: { _ in row }) == nil)
        let box = windowBox(OcrBoxPayload(text: "test", x: 0.1, y: 0.2, w: 0.5, h: 0.2, confidence: 1),
            crop: CGRect(x: 400, y: 180, width: 800, height: 450), size: CGSize(width: 1600, height: 900))
        precondition(abs(box.x-0.3) < 0.0001 && abs(box.y-0.3) < 0.0001 && box.w == 0.25 && box.h == 0.1)
        let screen = sample("PASS", false, size: 24)
        let top = CGRect(x: 0.1, y: 0.1, width: 0.2, height: 0.04)
        precondition(uncoveredRegions(screen, covered: []) == nil)
        precondition(uncoveredRegions(screen, covered: [CGRect(x: -0.1,y: 0,width: 1,height: 1)]) == nil)
        let bands = uncoveredRegions(screen, covered: [top])!
        precondition(bands.count == 1 && bands[0].minY > 850)
        let masked = CGRect(x: 0,y: 0.9,width: 0.7,height: 0.1)
        precondition(uncoveredRegions(screen, covered: [masked])?.isEmpty == true)
        let partial = regionOCR(screen, covered: [top], fast: false)
        precondition(partial?.contains(where: { $0.text.contains("PASS") && $0.y > 0.9 }) == true)
        print("Visible UTF-16 ranges, crop coordinates and regional Vision OK")
    }

    static func main() {
        checkVisibleTextAndRegions()
        checkWindowSelection()
        checkDockOcclusion()
        let blank = [UInt8](repeating: 0, count: 256 * 144)
        var corner = blank
        for row in [3, 4] {
            for col in [7, 8] { corner[row * 256 + col] = 255 }
        }
        precondition(compareLuma(corner, previous: blank).local)
        for dark in [false,true] {
            let a=computeLumaSignature(image:sample("PASS",dark))!
            let b=computeLumaSignature(image:sample("FAIL",dark))!
            let staticFrame = compareLuma(a,previous:a)
            precondition(!staticFrame.local && staticFrame.ratio == 0)
            let change = compareLuma(b,previous:a)
            print("dark=\(dark) PASS->FAIL ratio=\(change.ratio), local=\(change.local)")
            precondition(change.ratio < 0.025 && change.local)
            for status in ["PASS","FAIL"] {
                let screen=sample(status,dark,size:24)
                let words=runVisionOCR(image:screen,useFastMode:false).map { $0.text }.joined(separator:" ")
                print("Vision on synthetic fixture: \(words)")
                precondition(words.contains(status))
            }
            var blink=a
            blink[0] = 255 - blink[0]
            precondition(!compareLuma(blink,previous:a).local)
        }
    }
}
