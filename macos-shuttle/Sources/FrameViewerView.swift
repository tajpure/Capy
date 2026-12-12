import SwiftUI
import AppKit

/// Captures macOS Trackpad two-finger horizontal swipe events over the visual canvas
struct TrackpadScrollCatcher: NSViewRepresentable {
    let onHorizontalStep: (Int) -> Void

    func makeNSView(context: Context) -> ScrollCatcherNSView {
        let v = ScrollCatcherNSView()
        v.onHorizontalStep = onHorizontalStep
        return v
    }

    func updateNSView(_ nsView: ScrollCatcherNSView, context: Context) {
        nsView.onHorizontalStep = onHorizontalStep
    }

    final class ScrollCatcherNSView: NSView {
        var onHorizontalStep: ((Int) -> Void)?
        private var accumX: CGFloat = 0

        override func scrollWheel(with event: NSEvent) {
            let dx = event.scrollingDeltaX
            let dy = event.scrollingDeltaY
            if abs(dx) > abs(dy) && abs(dx) > 0.5 {
                accumX += dx
                let threshold: CGFloat = event.hasPreciseScrollingDeltas ? 18.0 : 1.0
                if abs(accumX) >= threshold {
                    let steps = Int(accumX / threshold)
                    accumX -= CGFloat(steps) * threshold
                    onHorizontalStep?(-steps)
                }
            } else {
                super.scrollWheel(with: event)
            }
        }
    }
}

struct FrameViewerView: View {
    @ObservedObject var store: ShuttleStore
    @State private var hoveredBoxId: String? = nil
    @State private var dragStartIndex: Int? = nil

    var body: some View {
        ZStack {
            Color.black.opacity(0.14)

            TrackpadScrollCatcher { delta in
                store.stopPlayback()
                store.stepFrame(delta: delta)
            }

            if let image = store.currentImage {
                GeometryReader { geo in
                    let fitted = aspectFitRect(imageSize: image.size, containerSize: geo.size)

                    ZStack(alignment: .topLeading) {
                        Image(nsImage: image)
                            .resizable()
                            .interpolation(.medium)
                            .aspectRatio(contentMode: .fit)
                            .frame(width: fitted.width, height: fitted.height)
                            .cornerRadius(8)
                            .shadow(color: .black.opacity(0.28), radius: 14, y: 4)
                            .position(x: fitted.midX, y: fitted.midY)

                        // Minimal OCR click-to-copy overlay (invisible until hovered!)
                        if !store.isScrubbing && store.showOcrOverlay && !store.currentOcrBoxes.isEmpty {
                            ForEach(store.currentOcrBoxes) { box in
                                let bx = fitted.minX + CGFloat(box.x) * fitted.width
                                let by = fitted.minY + CGFloat(box.y) * fitted.height
                                let bw = max(8, CGFloat(box.w) * fitted.width)
                                let bh = max(8, CGFloat(box.h) * fitted.height)
                                let isHovered = hoveredBoxId == box.id

                                RoundedRectangle(cornerRadius: 3)
                                    .fill(isHovered ? Color.accentColor.opacity(0.28) : Color.clear)
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 3)
                                            .strokeBorder(
                                                isHovered ? Color.accentColor.opacity(0.9) : Color.clear,
                                                lineWidth: 1.2
                                            )
                                    )
                                    .frame(width: bw, height: bh)
                                    .position(x: bx + bw / 2, y: by + bh / 2)
                                    .contentShape(Rectangle())
                                    .onHover { inside in
                                        hoveredBoxId = inside ? box.id : (hoveredBoxId == box.id ? nil : hoveredBoxId)
                                    }
                                    .onTapGesture {
                                        store.copyToClipboard(box.text)
                                    }
                                    .help("点击复制：\(box.text)")
                            }
                        }
                    }
                }
                .padding(18)
            } else if let sess = store.currentSession {
                VStack(spacing: 8) {
                    Image(systemName: sess.sourceType == "audio" ? "waveform" : "clock.arrow.circlepath")
                        .font(.system(size: 28, weight: .light))
                        .foregroundColor(.secondary.opacity(0.6))
                    Text(sess.sourceType == "audio" ? "语音转写记录" : "纯文本记录（无视觉快照）")
                        .font(.system(size: 12))
                        .foregroundColor(.secondary)
                }
            } else {
                Text("暂无记录")
                    .font(.system(size: 13))
                    .foregroundColor(.secondary.opacity(0.6))
            }

            // Minimal floating OCR toggle button in top-right corner of canvas
            if !store.currentOcrBoxes.isEmpty && !store.isScrubbing {
                VStack {
                    HStack {
                        Spacer()
                        Button(action: { store.showOcrOverlay.toggle() }) {
                            Image(systemName: "text.viewfinder")
                                .font(.system(size: 11))
                                .foregroundColor(store.showOcrOverlay ? .accentColor : .secondary)
                                .padding(6)
                                .background(.ultraThinMaterial)
                                .cornerRadius(6)
                        }
                        .buttonStyle(.plain)
                        .help(store.showOcrOverlay ? "划词复制已开启（悬停文字点击复制）" : "开启截图划词复制")
                    }
                    Spacer()
                }
                .padding(12)
            }

            // Minimal Scrubbing HUD Pill
            if store.isScrubbing, let pt = store.currentPoint {
                VStack {
                    Spacer()
                    HStack(spacing: 6) {
                        Circle()
                            .fill(appBrandColor(for: pt.session.appName))
                            .frame(width: 6, height: 6)
                        Text(formatTimeHMS(pt.timestamp))
                            .font(.system(size: 12, weight: .semibold, design: .monospaced))
                        Text(pt.session.appName)
                            .font(.system(size: 11))
                            .foregroundColor(.secondary)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(.ultraThickMaterial)
                    .cornerRadius(14)
                    .shadow(color: .black.opacity(0.22), radius: 6, y: 2)
                    .padding(.bottom, 16)
                }
                .allowsHitTesting(false)
            }
        }
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 6)
                .onChanged { val in
                    if dragStartIndex == nil {
                        dragStartIndex = store.currentPointIndex
                        store.beginScrubbing()
                    }
                    guard let startIdx = dragStartIndex, !store.shuttlePoints.isEmpty else { return }
                    let deltaFrames = Int((val.translation.width / 14.0).rounded())
                    store.setCurrentIndex(startIdx + deltaFrames, hapticOnSessionChange: true)
                }
                .onEnded { _ in
                    dragStartIndex = nil
                    store.endScrubbing()
                }
        )
    }

    private func aspectFitRect(imageSize: NSSize, containerSize: CGSize) -> CGRect {
        guard imageSize.width > 0 && imageSize.height > 0 && containerSize.width > 0 && containerSize.height > 0 else {
            return .zero
        }
        let scale = min(containerSize.width / imageSize.width, containerSize.height / imageSize.height)
        let w = imageSize.width * scale
        let h = imageSize.height * scale
        let x = (containerSize.width - w) / 2
        let y = (containerSize.height - h) / 2
        return CGRect(x: x, y: y, width: w, height: h)
    }
}
