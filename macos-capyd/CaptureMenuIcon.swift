import AppKit

/// Front-facing menu glyph in 18-point coordinates, with the origin at top left.
enum CaptureMenuIcon {
    static func image(for kind: CaptureStatus.Kind) -> NSImage {
        let image = NSImage(size: NSSize(width: 18, height: 18), flipped: true) { _ in
            guard let c = NSGraphicsContext.current?.cgContext else { return false }
            // Keep the clear strokes inside the icon, including on a highlighted menu.
            c.beginTransparencyLayer(auxiliaryInfo: nil)
            let ink = NSColor.labelColor.withAlphaComponent(1).cgColor
            c.setFillColor(ink)
            c.setStrokeColor(ink)
            c.setLineCap(.round)
            c.setLineJoin(.round)
            c.setLineWidth(1.25)
            drawFace(kind, in: c)
            drawMark(kind, in: c)
            c.endTransparencyLayer()
            return true
        }
        image.isTemplate = true
        image.cacheMode = .never
        return image
    }

    // Small ears set into the temples, a narrow brow and flared lower cheeks.
    private static let head: CGPath = {
        let p = CGMutablePath()
        p.move(to: CGPoint(x: 5.5, y: 5.3))
        p.addQuadCurve(to: CGPoint(x: 12.5, y: 5.3), control: CGPoint(x: 9, y: 3.35))
        p.addCurve(to: CGPoint(x: 14.95, y: 7.4),
                   control1: CGPoint(x: 14.3, y: 2.5), control2: CGPoint(x: 17.2, y: 5.6))
        p.addCurve(to: CGPoint(x: 16.85, y: 12.7),
                   control1: CGPoint(x: 15.05, y: 9.25), control2: CGPoint(x: 16.9, y: 10.55))
        p.addCurve(to: CGPoint(x: 9, y: 17.4),
                   control1: CGPoint(x: 16.9, y: 16.15), control2: CGPoint(x: 13.45, y: 17.4))
        p.addCurve(to: CGPoint(x: 1.15, y: 12.7),
                   control1: CGPoint(x: 4.55, y: 17.4), control2: CGPoint(x: 1.1, y: 16.15))
        p.addCurve(to: CGPoint(x: 3.05, y: 7.4),
                   control1: CGPoint(x: 1.1, y: 10.55), control2: CGPoint(x: 2.95, y: 9.25))
        p.addCurve(to: CGPoint(x: 5.5, y: 5.3),
                   control1: CGPoint(x: 0.8, y: 5.6), control2: CGPoint(x: 3.7, y: 2.5))
        p.closeSubpath()
        return p
    }()

    private static func drawFace(_ kind: CaptureStatus.Kind, in c: CGContext) {
        c.saveGState()
        if kind == .sleeping || kind == .stopped { c.translateBy(x: 0, y: -1.25) }
        c.addPath(head)
        if kind == .stopped {
            c.strokePath()
        } else {
            c.fillPath()
            c.setBlendMode(.clear)
        }
        for side: CGFloat in [-1, 1] {
            c.saveGState()
            c.translateBy(x: 9, y: 0)
            c.scaleBy(x: side, y: 1)
            switch kind {
            case .starting, .problem:
                c.fillEllipse(in: CGRect(x: 3.05, y: 7.45, width: 1.95, height: 2.1))
            case .running, .sleeping:
                // Level corners and a gap to the ears keep both expressions soft at 18 pt.
                let awake = kind == .running
                let y: CGFloat = awake ? 8.8 : 8.3
                c.setLineWidth(1.1)
                c.move(to: CGPoint(x: 2.55, y: y))
                c.addQuadCurve(to: CGPoint(x: 4.65, y: y),
                               control: CGPoint(x: 3.6, y: awake ? 7.05 : 9.25))
                c.strokePath()
            case .stopped:
                c.move(to: CGPoint(x: 2.85, y: 8.25))
                c.addQuadCurve(to: CGPoint(x: 5.15, y: 8.25), control: CGPoint(x: 4, y: 9.8))
                c.strokePath()
            }
            c.restoreGState()
        }
        // The light, broad muzzle echoes assets/logo.png.
        if kind != .stopped {
            c.move(to: CGPoint(x: 9, y: 9.65))
            c.addCurve(to: CGPoint(x: 5.1, y: 14.1),
                       control1: CGPoint(x: 6, y: 9.65), control2: CGPoint(x: 5.1, y: 11.25))
            c.addCurve(to: CGPoint(x: 9, y: 17),
                       control1: CGPoint(x: 5.1, y: 16.2), control2: CGPoint(x: 6.6, y: 17))
            c.addCurve(to: CGPoint(x: 12.9, y: 14.1),
                       control1: CGPoint(x: 11.4, y: 17), control2: CGPoint(x: 12.9, y: 16.2))
            c.addCurve(to: CGPoint(x: 9, y: 9.65),
                       control1: CGPoint(x: 12.9, y: 11.25), control2: CGPoint(x: 12, y: 9.65))
            c.fillPath()
            c.setBlendMode(.normal)
        }
        if kind == .running || kind == .sleeping {
            for x in [6.7, 10.05] {
                c.fillEllipse(in: CGRect(x: x, y: 11, width: 1.25, height: 1.4))
            }
        } else {
            c.setLineWidth(1.05)
            for side: CGFloat in [-1, 1] {
                c.move(to: CGPoint(x: 9 + side * 1.9, y: 11.4))
                c.addLine(to: CGPoint(x: 9 + side * 1.48, y: 11.8))
            }
            c.strokePath()
        }
        if kind == .problem {
            c.fillEllipse(in: CGRect(x: 7.65, y: 13.1, width: 2.7, height: 2.75))
        } else {
            c.setLineWidth(0.95)
            c.move(to: CGPoint(x: 9, y: 12.95))
            c.addLine(to: CGPoint(x: 9, y: 14.6))
            for x in [7.15, 10.85] {
                c.move(to: CGPoint(x: 9, y: 14.6))
                c.addQuadCurve(to: CGPoint(x: x, y: 15.1), control: CGPoint(x: (9 + x) / 2, y: 16.05))
            }
            c.strokePath()
        }
        if kind == .starting {
            for x in [1.5, 13.0] {
                let paw = CGRect(x: x, y: 13.5, width: 3.5, height: 4.1)
                c.setBlendMode(.clear)
                c.fillEllipse(in: paw.insetBy(dx: -0.8, dy: -0.8))
                c.setBlendMode(.normal)
                c.fillEllipse(in: paw)
            }
        }
        c.restoreGState()
    }

    private static func drawMark(_ kind: CaptureStatus.Kind, in c: CGContext) {
        switch kind {
        case .starting:
            for dx: CGFloat in [-1, 0, 1] {
                c.move(to: CGPoint(x: 9 + dx * 3.75, y: dx == 0 ? 0.7 : 1.35))
                c.addLine(to: CGPoint(x: 9 + dx * 2.65, y: dx == 0 ? 2.7 : 3.05))
            }
            c.strokePath()
        case .running:
            let fruit = CGRect(x: 6.65, y: 1.45, width: 4.7, height: 3.95)
            c.setBlendMode(.clear)
            c.fillEllipse(in: fruit.insetBy(dx: -0.7, dy: -0.7))
            c.setBlendMode(.normal)
            c.move(to: CGPoint(x: 9, y: 1.95))
            c.addQuadCurve(to: CGPoint(x: 11.8, y: 0), control: CGPoint(x: 9.25, y: 0))
            c.addQuadCurve(to: CGPoint(x: 9, y: 1.95), control: CGPoint(x: 11.5, y: 2.1))
            c.fillPath()
            c.fillEllipse(in: fruit)
        case .problem:
            c.setBlendMode(.clear)
            c.fillEllipse(in: CGRect(x: 7.1, y: 3.5, width: 3.8, height: 3.8))
            c.setBlendMode(.normal)
            c.setLineWidth(1.9)
            c.move(to: CGPoint(x: 9, y: 1))
            c.addLine(to: CGPoint(x: 9, y: 2.6))
            c.strokePath()
            c.fillEllipse(in: CGRect(x: 8, y: 4.5, width: 2, height: 2))
        case .sleeping, .stopped:
            break
        }
    }
}
