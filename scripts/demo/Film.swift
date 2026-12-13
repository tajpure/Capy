// Offline 1080p motion design. No live screen capture or AI service required.
import AppKit
import Foundation

struct Evidence: Decodable {
    let goal, file, expr, failure, tool: String
    let tests: [String]
}
let e = try JSONDecoder().decode(Evidence.self, from: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))
let logo = NSImage(contentsOfFile: CommandLine.arguments[2])!
let w = 1920, h = 1080
let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w*4,
    space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
ctx.translateBy(x:0,y:CGFloat(h))
ctx.scaleBy(x:1,y:-1)
NSGraphicsContext.current = NSGraphicsContext(cgContext:ctx,flipped:true)
func rgb(_ n: Int) -> NSColor {
    NSColor(srgbRed: CGFloat(n >> 16)/255, green: CGFloat(n >> 8 & 255)/255, blue: CGFloat(n & 255)/255, alpha:1)
}
let paper=rgb(0xF8F4EB), ink=rgb(0x282620), sub=rgb(0x746E63), orange=rgb(0xBE542A), 
    dark=rgb(0x252722), light=rgb(0xFCF9F1), green=rgb(0xB4E8BE), peach=rgb(0xFFB17F), gray=rgb(0xBABFB1)
func ease(_ x:Double) -> Double { let u=max(0,min(1,x)); return u*u*(3-2*u) }
func layer(_ alpha:Double, _ y:Double=0, _ dx:Double=0, _ draw:()->Void) {
    if alpha <= 0 { return }
    ctx.saveGState()
    ctx.translateBy(x:dx,y:y)
    if alpha < 1 { ctx.setAlpha(alpha);ctx.beginTransparencyLayer(auxiliaryInfo:nil) }
    draw()
    if alpha < 1 {ctx.endTransparencyLayer()}
    ctx.restoreGState()
}
func box(_ x:Double,_ y:Double,_ width:Double,_ height:Double,_ radius:Double,_ c:NSColor){
    c.setFill()
    NSBezierPath(roundedRect:NSRect(x:x,y:y,width:width,height:height),xRadius:radius,yRadius:radius).fill()
}
@discardableResult func label(_ s:String,_ x:Double,_ y:Double,_ size:Double,_ color:NSColor,
    _ weight:NSFont.Weight = .regular,_ mono:Bool=false,_ center:Bool=false) -> Double {
    let font = mono ? NSFont.monospacedSystemFont(ofSize:size,weight:weight) : NSFont.systemFont(ofSize:size,weight:weight)
    let str=NSAttributedString(string:s,attributes:[.font:font,.foregroundColor:color])
    let width=str.size().width
    str.draw(at:NSPoint(x:center ? x-width/2 : x,y:y))
    return width
}
func icon(_ x:Double,_ y:Double,_ side:Double){
    logo.draw(in:NSRect(x:x,y:y,width:side,height:side),from:.zero,operation:.sourceOver,fraction:1,respectFlipped:true,hints:[.interpolation:NSImageInterpolation.high])
}
func type(_ s:String,_ t:Double,_ x:Double,_ y:Double,_ size:Double,_ ink:NSColor,_ mono:Bool=false) {
    let part=String(s.prefix(Int(max(0,min(1,t))*Double(s.count))))
    let len=label(part,x,y,size,ink,.medium,mono)
    if t<1.2 {box(x+len+5,y+5,4,size+1,2,peach)}
}
func window(_ title:String, _ darkMode:Bool=true) {
    ctx.saveGState()
    ctx.setShadow(offset:CGSize(width:0,height:-17),blur:48,color:rgb(0x492709).withAlphaComponent(0.14).cgColor)
    box(232,316,1456,544,34,darkMode ? dark : light)
    ctx.restoreGState()
    for (k,c) in [0xF58472,0xFAC86E,0x82C89B].enumerated() {
        box(279+Double(k)*34,357,19,19,10,rgb(c))
    }
    label(title,960,348,29,darkMode ? gray : sub,.medium,true,true)
    box(232,410,1456,2,0,darkMode ? rgb(0x40433B) : rgb(0xEAE3D6))
}
func reveal(_ t:Double,_ start:Double,_ body:()->Void) {
    let f=ease((t-start)/0.44)
    layer(f,20*(1-f),0,body)
}
func scene(_ id:Int,_ t:Double,_ title:String){
    label(title,960,153,72,ink,.semibold,false,true)
    window(["Claude   /   Store","Codex   /   New chat","Capy   /   "+e.tool,"Codex   /   "+e.file][id],id != 2)
    switch id {
    case 0:
        label("满 50 美元就包邮，为什么还收了 5 美元？",306,467,46,light,.medium)
        reveal(t,0.8){
            label("shipping.js",306,570,35,gray,.medium,true)
            label("return total > 50 ? 0 : 5",626,566,39,peach,.medium,true)
        }
        reveal(t,2.25){
            box(303,681,1314,108,20,rgb(0x46362D))
            label("Claude 额度已用完",347,706,40,peach,.medium)
            label("Usage limit reached",1157,716,32,peach,.regular,true)
        }
    case 1:
        label("›",305,464,62,peach,.medium,true)
        type("用 Capy 接着 Claude 刚才的任务做。",(t-0.4)/2.25,370,475,49,light)
        reveal(t,2.95){
            icon(302,643,89)
            label("Capy",410,640,37,light,.semibold)
            label(e.tool+"   ·   source_app = Claude",410,704,34,green,.regular,true)
            for i in 0..<3 {
                let offset=sin(t*6-Double(i)*0.8)*6
                box(1470+Double(i)*30,694+offset,14,14,7,green)
            }
        }
    case 2:
        reveal(t,0.15){
            label("Claude",300,462,34,orange,.semibold)
            label(e.goal,558,458,42,ink,.medium,true)
            label("Found in "+e.file+": "+e.expr,558,529,38,sub,.regular,true)
        }
        reveal(t,1.6){
            box(299,622,1314,2,0,rgb(0xDED9CD))
            label("Terminal",300,668,34,orange,.semibold)
            label(e.file+"   FAIL",558,663,39,orange,.medium,true)
            label(String(e.failure.split(separator:"  ").last ?? ""),558,735,38,ink,.medium,true)
        }
    default:
        label("−  return total > 50 ? 0 : 5",315,449,40,peach,.medium,true)
        type("+  return total >= 50 ? 0 : 5",(t-0.55)/1.0,315,521,40,green,true)
        reveal(t,1.92){
            box(310,619,1298,2,0,rgb(0x434639))
            label("订单金额  →  运费",315,650,30,gray,.regular)
        }
        for i in 0..<3 {
            reveal(t,2.4+Double(i)*0.5) {
                label("✓  "+e.tests[i],315+Double(i)*440,724,41,green,.medium,true)
            }
        }
    }
}
func draw(_ t:Double){
    paper.setFill()
    NSRect(x:0,y:0,width:w,height:h).fill()
    let points=[0.0,5.4,10.4,17.1,24.9,30.0]
    let titles=["刚找到问题，Claude 额度用完了。","换到 Codex，只说一句。","Capy 找回了代码和报错。","包邮条件里少了一个等号。"]
    let foot=["包邮条件里，刚好 50 美元的订单被漏掉了。","不用来回复制聊天记录。","按来源查找，用文件名关联终端里的测试结果。","改完再跑一遍，三个边界用例全部通过。"]
    let id=(0..<5).first(where:{t < points[$0+1]})!
    let u=t-points[id], left=points[id+1]-t
    if id < 4 {
        layer(ease((24.9-t)/0.4)) {
            icon(98,51,78)
            label("Capy",187,67,42,ink,.bold)
            label("示例数据   /   场景演示",1488,77,28,sub,.medium)
            for k in 0..<4 {
                let x=104.0+Double(k)*435
                box(x,1016,408,7,4,rgb(0xE6DFD2))
                let f=min(1,max(0,(t-points[k])/(points[k+1]-points[k])))
                if f>0 {box(x,1016,408*f,7,4,orange)}
            }
        }
        let enter=id==0 ? 1.0 : ease(u/0.35)
        let exit=ease(left/0.31)
        layer(enter*exit,0,80*(1-enter)-80*(1-exit)) {
            scene(id,u,titles[id])
            reveal(u,[1.2,1.9,2.2,3.65][id]) {
                label(foot[id],960,910,39,sub,.medium,false,true)
            }
        }
    } else {
        let f=ease(u/0.52)
        layer(f,40*(1-f)){
            icon(833,150+4*sin(3*u),254)
            label("Capy",960,410,110,ink,.bold,false,true)
        }
        reveal(u,0.38) {label("Your memory. Any AI.",960,570,73,ink,.medium,false,true)}
        reveal(u,1.05){
            box(697,754,526,108,54,dark)
            label("$ capy setup",960,780,44,light,.medium,true,true)
            label("先查看保存范围，再决定是否开启采集。",960,903,32,sub,.medium,false,true)
        }
    }
}
let selected=CommandLine.arguments.dropFirst(3).compactMap{Int($0)}
let frames=selected.isEmpty ? Array(0..<900) : selected
for i in frames {
    autoreleasepool{
        draw(Double(i)/30)
        FileHandle.standardOutput.write(Data(bytesNoCopy:ctx.data!,count:w*h*4,deallocator:.none))
    }
}
