// Offline synthetic regression set. Derive simulated AX coordinates from
// CoreText layout, independently of Vision. No live window access.
import Foundation
import CoreGraphics
import CoreText

struct Example: Codable {
    let kind: String
    let title: String
    let dark: Bool
    let size: Int
    let ax: [String]
    let rects: [[Float]]
    let image: [String]
    let boxes: [OcrBoxPayload]
}

@main
struct Run {
    static func main() throws {
        let examples: [(String, String, [String], [String])] = [
            ("code","js",[
                "function accept(file, maxBytes) {",
                "    const size = file.size ?? 0;",
                "    if (size <= maxBytes && size > 0) {",
                "        return upload(file.name, size);",
                "    } else {",
                "        throw new Error('invalid file');",
                "    }",
                "}"
            ],[]),
            ("code","py",[
                "from pathlib import Path",
                "def load_config(root: Path) -> str:",
                "    path = root / 'settings.toml'",
                "    if not path.is_file():",
                "        return ''",
                "    data = path.read_text(encoding='utf-8')",
                "    return data.strip()",
                "print(load_config(Path.cwd()))"
            ],[]),
            ("code","sql",[
                "SELECT item_id, COUNT(*) AS total",
                "FROM orders AS o",
                "WHERE o.user_id = :user_id",
                "  AND o.status != 'cancelled'",
                "  AND o.amount >= 99.50",
                "GROUP BY item_id",
                "ORDER BY total DESC",
                "LIMIT 25;"
            ],[]),
            ("prose","zh",[
                "本周计划：修复订单列表的分页问题。",
                "将默认展示条数从 20 调整为 50。",
                "新增按日期筛选和按名称搜索的功能。",
                "验收时重点检查空列表、重复结果和加载状态。",
                "旧版客户端仍可正常读取历史记录。",
                "请在周五下午三点前提交测试报告。"
            ],[]),
            ("prose","en",[
                "The next release will include offline search.",
                "Files are indexed locally after import.",
                "The settings page shows the last sync time.",
                "Users can pause updates at any time.",
                "Please test this with a new account.",
                "Send feedback before Friday afternoon."
            ],[]),
            ("prose","mixed",[
                "Capy 支持跨窗口搜索和本地记录回放。",
                "macOS 14 及以上版本可使用 Apple Vision。",
                "运行 capy mode balanced 切换到纯文本模式。",
                "默认保留 7 天截图，文字记录单独管理。",
                "测试环境：M1，8 GB RAM，版本 v0.4.8。",
                "最后检查 README.zh-CN.md 的描述。"
            ],[]),
            ("mixed","chart",[
                "December performance report",
                "The chart shows the latest search results.",
                "All durations are measured in milliseconds.",
                "The blue line represents the median."
            ],["Search latency P50: 3.2 ms","Search latency P99: 11.8 ms","Throughput: 1950 QPS"]),
            ("mixed","issue",[
                "上传功能回归测试",
                "附件中的日志来自本地测试环境。",
                "请检查文件大小上限的判断条件。",
                "修改后重新执行两组测试。"
            ],["shipping.js FAIL","Expected: 200","Received: 413","Limit: 5242880 bytes"])
        ]
        var all: [Example] = []
        for (kind,title,ax,image) in examples {
            for size in [16,24] {
                for dark in [false,true] {
                    let ctx = CGContext(data:nil,width:1280,height:640,bitsPerComponent:8,bytesPerRow:0,space:CGColorSpaceCreateDeviceGray(),bitmapInfo:CGImageAlphaInfo.none.rawValue)!
                    ctx.setFillColor(gray:dark ? 0.09 : 1, alpha:1)
                    ctx.fill(CGRect(x:0,y:0,width:1280,height:640))
                    var rects: [[Float]] = []
                    for (i,line) in (ax+image).enumerated() {
                        let name = kind == "code" ? "Menlo" : "Helvetica"
                        let font = CTFontCreateWithName(name as CFString, CGFloat(size), nil)
                        let attr = NSAttributedString(string:line, attributes:[
                            NSAttributedString.Key(kCTFontAttributeName as String):font,
                            NSAttributedString.Key(kCTForegroundColorAttributeName as String):CGColor(gray:dark ? 0.95 : 0.05, alpha:1)
                        ])
                        ctx.textPosition = CGPoint(x:i >= ax.count ? 100 : 48,y:570 - i * (size + 14) - (i >= ax.count ? 55 : 0))
                        let row = CTLineCreateWithAttributedString(attr)
                        if i < ax.count {
                            let width = CTLineGetTypographicBounds(row, nil, nil, nil)
                            rects.append([Float(48)/1280, Float(70+i*(size+14)-size)/640,
                                          Float(width)/1280, Float(size+5)/640])
                        }
                        CTLineDraw(row,ctx)
                    }
                    let boxes = runVisionOCR(image:ctx.makeImage()!,useFastMode:false)
                    all.append(Example(kind:kind,title:title,dark:dark,size:size,ax:ax,rects:rects,image:image,boxes:boxes))
                }
            }
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        for example in all {
            print(String(decoding: try encoder.encode(example), as: UTF8.self))
        }
    }
}
