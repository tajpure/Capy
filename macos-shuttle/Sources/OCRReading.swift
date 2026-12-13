import Foundation

struct ShuttleOcrBox: Codable, Identifiable, Hashable {
    var id: String { "\(text)-\(x)-\(y)" }
    let text: String
    let x: Float
    let y: Float
    let w: Float
    let h: Float
    let confidence: Float

    func matches(_ query: String) -> Bool {
        !query.isEmpty && text.range(of: query, options: .caseInsensitive) != nil
    }
}

/// A display-only layout. The captured text and the search index stay untouched.
struct OCRReading: Equatable {
    static func isTerminal(_ bundleID: String) -> Bool {
        ["com.apple.Terminal", "com.googlecode.iterm2", "com.mitchellh.ghostty",
                        "net.kovidgoyal.kitty", "org.alacritty"].contains(bundleID)
    }

    enum Style: String, Encodable { case heading, prose, list, code }
    struct Block: Equatable, Encodable {
        var style: Style
        var text: String
    }

    private(set) var blocks: [Block] = []
    var text: String { blocks.map(\.text).joined(separator: "\n\n") }

    private struct Line {
        let text: String
        var heading = false
        var startsBlock = false
        var canWrap = true
    }

    static func session(_ text: String, terminal: Bool = false) -> Self {
        // A session may have no frame geometry. Respect explicit line boundaries
        // unless a long line very likely wraps into the next one.
        let lines = text.components(separatedBy: "\n").map { Line(text: $0) }
        return compose(lines, terminal: terminal)
    }

    static func frame(_ input: [ShuttleOcrBox], terminal: Bool = false) -> Self {
        let boxes = input.filter {
            $0.x.isFinite && $0.y.isFinite && $0.w.isFinite && $0.h.isFinite &&
            $0.w > 0 && $0.h > 0 && $0.h <= 1 && $0.w <= 1 &&
            !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
        guard !boxes.isEmpty else { return Self() }
        let normal = boxes.map(\.h).sorted()[(boxes.count - 1) / 2]
        var result = Self()
        for column in columns(boxes) {
            let rows = makeRows(column)
            let right = column.map { $0.x + $0.w }.max() ?? 1
            var previousBottom: Float?
            var lines: [Line] = []
            for row in rows {
                let top = row.map(\.y).min()!
                let height = row.map(\.h).max()!
                let gap = top - (previousBottom ?? top)
                var text = ""
                var end: Float?
                var wideGap = false
                for box in row {
                    let value = box.text.trimmingCharacters(in: .whitespacesAndNewlines)
                    if let end {
                        let space = box.x - end
                        if space > max(0.035, normal * 1.6) {
                            text += "    "
                            wideGap = true
                        } else {
                            text += separator(text, value)
                        }
                    }
                    text += value
                    end = box.x + box.w
                }
                lines.append(Line(text: text, heading: height >= 1.32 * normal && !wideGap,
                                  startsBlock: gap > normal * 0.95,
                                  canWrap: !wideGap && right - (end ?? right) < 0.045))
                previousBottom = row.map { $0.y + $0.h }.max()
            }
            result.blocks += compose(lines, terminal: terminal).blocks
        }
        return result
    }

    // A sustained empty gutter with overlapping text on both sides suggests
    // independent panes. Do not split at a single large gap in a label/value pair.
    private static func columns(_ boxes: [ShuttleOcrBox]) -> [[ShuttleOcrBox]] {
        guard boxes.count >= 6 else { return [boxes] }
        let sorted = boxes.sorted { $0.x < $1.x }
        var edge: Float = 0
        var best: Float = 0.055
        var split = 0
        for (i, b) in sorted.enumerated() {
            if i >= 3 && sorted.count - i >= 3 && b.x - edge > best {
                best = b.x - edge
                split = i
            }
            edge = max(edge, b.x + b.w)
        }
        guard split > 0 else { return [boxes] }
        let left = Array(sorted[..<split]), right = Array(sorted[split...])
        let lhs = makeRows(left), rhs = makeRows(right)
        guard lhs.count >= 3, rhs.count >= 3,
              lhs[0][0].y < rhs.last![0].y, rhs[0][0].y < lhs.last![0].y else { return [boxes] }
        // Aligned cells are more likely a table. Keep each row together.
        if lhs.count == rhs.count && zip(lhs, rhs).allSatisfy({
            abs($0[0].y - $1[0].y) < max($0[0].h, $1[0].h) * 0.45
        }) { return [boxes] }
        // Read the larger pane before a narrow navigation rail.
        return sorted[split].x < 0.36 ? [right, left] : [left, right]
    }

    private static func makeRows(_ boxes: [ShuttleOcrBox]) -> [[ShuttleOcrBox]] {
        let sorted = boxes.sorted { $0.y + $0.h / 2 < $1.y + $1.h / 2 }
        var rows: [[ShuttleOcrBox]] = []
        for box in sorted {
            if let anchor = rows.last?.first,
               abs((anchor.y + anchor.h / 2) - (box.y + box.h / 2)) < min(anchor.h, box.h) * 0.55 {
                rows[rows.count - 1].append(box)
            } else {
                rows.append([box])
            }
        }
        return rows.map { $0.sorted { $0.x < $1.x } }
    }

    private static func separator(_ left: String, _ right: String) -> String {
        guard let a = left.last, let b = right.first else { return "" }
        if "，。！？：；、）】》」,.!?;:)]}".contains(b) || "（【《「([{".contains(a) { return "" }
        if !a.isASCII && !b.isASCII && !a.isWhitespace && !"•●▪".contains(a) { return "" }
        return " "
    }

    private static func compose(_ lines: [Line], terminal: Bool) -> Self {
        var output = Self()
        var fenced = false
        var newBlock = true
        var wrap = false
        for line in lines {
            let t = line.text.trimmingCharacters(in: .whitespacesAndNewlines)
            if t.isEmpty {
                if fenced, let i = output.blocks.indices.last { output.blocks[i].text += "\n" }
                else { newBlock = true }
                continue
            }
            let fence = t.hasPrefix("```") || t.hasPrefix("~~~")
            let style: Style
            if terminal || fenced || fence || ["$ ", "% ", "❯ ", ">>> ", "error:", "warning:", "FAIL ", "PASS ", "Traceback (", "fn ", "func ", "const ", "let ", "def ", "return "].contains(where: t.hasPrefix) {
                style = .code
            } else if line.heading || t.range(of: #"^#{1,6}\s"#, options: .regularExpression) != nil ||
                        (t.count <= 36 && (t.hasSuffix("：") || t.hasSuffix(":"))) {
                style = .heading
            } else if t.range(of: #"^(?:[-+*•●▪]|\d{1,3}[.)、])(?:\s|(?<=[、•●▪]))"#, options: .regularExpression) != nil {
                style = .list
            } else {
                style = .prose
            }
            let value = style == .code ? line.text : t
            if !newBlock && (!line.startsBlock || fenced) && style != .heading,
               let i = output.blocks.indices.last, output.blocks[i].style == style {
                let next = style == .prose && wrap ? separator(output.blocks[i].text, value) : "\n"
                output.blocks[i].text += next + value
            } else {
                output.blocks.append(Block(style: style, text: value))
            }
            if fence { fenced.toggle() }
            newBlock = fence && !fenced
            wrap = style == .prose && line.canWrap && t.utf8.count >= 54 &&
                !".!?;。！？；：:".contains(t.last!) && !t.contains("    ") && !t.contains("://")
        }
        return output
    }
}
