// Standalone, synthetic Swift checks. No screen or saved sessions are accessed.
import Foundation

@main
struct OCRReadingChecks {
    static func box(_ text: String, _ x: Float, _ y: Float, _ w: Float, _ h: Float = 0.02) -> ShuttleOcrBox {
        ShuttleOcrBox(text: text, x: x, y: y, w: w, h: h, confidence: 0.95)
    }

    static func main() {
        // A streamed zstd frame containing one synthetic OCR box.
        let encoded = Data(base64Encoded: "KLUv/QRYaQIAW3sidGV4dCI6Iui/kOi0ueinhOWImSIsIngiOjAuMSwieSI6MC4yLCJ3IjowLjI1LCJoIjowLjAzMiwiY29uZmlkZW5jZSI6MC45fV1X8ypc")!
        precondition(ZstdDecompressor.shared.decompressBoxes(from: encoded).first?.text == "运费规则")
        precondition(ZstdDecompressor.shared.decompressBoxes(from: encoded.dropLast()).isEmpty)
        let sample = [
            box("Project", 0.03, 0.06, 0.11), box("Files", 0.03, 0.095, 0.11), box("History", 0.03, 0.13, 0.11),
            box("运费规则", 0.26, 0.06, 0.2, 0.034),
            box("订单满", 0.26, 0.12, 0.07), box("50", 0.34, 0.124, 0.035),
            box("美元包邮", 0.38, 0.12, 0.15), box("。", 0.53, 0.12, 0.01),
            box("• 核对边界条件", 0.26, 0.18, 0.2),
            box("• 重跑测试", 0.26, 0.21, 0.18),
            box("$ npm test", 0.26, 0.28, 0.18), box("FAIL shipping.js", 0.26, 0.31, 0.29)
        ]
        let reading = OCRReading.frame(sample.reversed())
        precondition(reading.blocks.map(\.style) == [.heading, .prose, .list, .code, .prose])
        precondition(reading.text == """
        运费规则

        订单满 50 美元包邮。

        • 核对边界条件
        • 重跑测试

        $ npm test
        FAIL shipping.js

        Project
        Files
        History
        """)
        let table = (1...3).flatMap { n -> [ShuttleOcrBox] in
            let y = Float(n) * 0.03
            return [box("Item \(n)", 0.05, y, 0.2), box("$\(n)", 0.6, y, 0.05)]
        }
        precondition(OCRReading.frame(table).text == "Item 1    $1\nItem 2    $2\nItem 3    $3")
        precondition(OCRReading.frame([box("",0,0,0), box("bad",0,.nan,0.1)]).blocks.isEmpty)
        let text = "## 核对记录\n\n如果订单金额刚好达到五十美元，就应该享受\n免费配送。\n1. 调整条件\n2. 检查结果\n```js\nif (ok) {\n  run();\n}\n```"
        let session = OCRReading.session(text)
        precondition(session.blocks.map(\.style) == [.heading, .prose, .list, .code])
        precondition(session.text.contains("享受免费配送。"))
        precondition(session.text.contains("  run();"))
        let log = "$ npm test\n  PASS shipping.js\n  FAIL shipping.js\n  PASS shipping.js"
        precondition(OCRReading.session(log, terminal: true).text == log)
        precondition(OCRReading.session("Hello\nWorld\n\n下一段").text == "Hello\nWorld\n\n下一段")
        precondition(OCRReading.session("").blocks.isEmpty)
        print("Shuttle OCR reading checks passed")
    }
}
