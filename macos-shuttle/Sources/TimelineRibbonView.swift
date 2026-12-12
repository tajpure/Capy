import SwiftUI

struct TimelineRibbonView: View {
    @ObservedObject var store: ShuttleStore

    var body: some View {
        VStack(spacing: 6) {
            // Sleek Single-Bar 120fps Time Shuttle Ribbon
            GeometryReader { geo in
                let width = max(geo.size.width, 1)
                let count = store.shuttlePoints.count
                let progress: CGFloat = count > 1
                    ? CGFloat(store.currentPointIndex) / CGFloat(count - 1)
                    : (count == 1 ? 1.0 : 0.0)
                let needleX = max(4, min(width - 4, progress * width))

                ZStack(alignment: .leading) {
                    RoundedRectangle(cornerRadius: 8)
                        .fill(Color.primary.opacity(0.055))

                    if count > 0 {
                        Canvas { context, size in
                            let usableW = max(1, size.width - 8)
                            var cursorX: CGFloat = 4
                            let activeSessionId = store.currentSession?.id

                            for sess in store.filteredSessions {
                                let pts = max(1, sess.frames.count)
                                let segW = max(2.5, (CGFloat(pts) / CGFloat(count)) * usableW - 1.5)
                                let isActive = (sess.id == activeSessionId)
                                let h: CGFloat = isActive ? 22 : 14
                                let y = (size.height - h) / 2
                                let rect = CGRect(x: cursorX, y: y, width: segW, height: h)
                                let path = Path(roundedRect: rect, cornerRadius: 3.5)
                                let baseColor = appBrandColor(for: sess.appName)

                                context.fill(path, with: .color(baseColor.opacity(isActive ? 0.95 : 0.45)))
                                cursorX += segW + 1.5
                            }
                        }
                        .allowsHitTesting(false)
                    } else {
                        Text("暂无记录")
                            .font(.system(size: 11))
                            .foregroundColor(.secondary.opacity(0.6))
                            .frame(maxWidth: .infinity)
                    }

                    // Razor-clean Playhead Needle + Floating Time Tooltip while scrubbing
                    if count > 0 {
                        ZStack {
                            Capsule()
                                .fill(Color.white)
                                .frame(width: 3, height: 32)
                                .shadow(color: .black.opacity(0.35), radius: 3)

                            if store.isScrubbing, let pt = store.currentPoint {
                                Text("\(formatTimeHMS(pt.timestamp)) · \(pt.session.appName)")
                                    .font(.system(size: 10, weight: .medium, design: .monospaced))
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .background(.ultraThickMaterial)
                                    .cornerRadius(8)
                                    .offset(y: -26)
                                    .fixedSize()
                            }
                        }
                        .position(x: needleX, y: geo.size.height / 2)
                        .allowsHitTesting(false)
                    }
                }
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { val in
                            store.beginScrubbing()
                            guard count > 0 else { return }
                            let ratio = max(0.0, min(1.0, val.location.x / width))
                            let idx = Int(round(ratio * CGFloat(max(0, count - 1))))
                            store.setCurrentIndex(idx, hapticOnSessionChange: true)
                        }
                        .onEnded { _ in
                            store.endScrubbing()
                        }
                )
            }
            .frame(height: 34)

            // Whisper-quiet time + active context footer
            HStack(spacing: 10) {
                if let first = store.shuttlePoints.first {
                    Text(formatTimeHM(first.timestamp))
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundColor(.secondary.opacity(0.65))
                }

                Spacer()

                HStack(spacing: 10) {
                    Button(action: { store.stepFrame(delta: -1) }) {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 10, weight: .medium))
                            .foregroundColor(.secondary)
                    }
                    .buttonStyle(.plain)

                    Button(action: { store.togglePlayback() }) {
                        Image(systemName: store.isPlaying ? "pause.fill" : "play.fill")
                            .font(.system(size: 10))
                            .foregroundColor(.primary.opacity(0.85))
                    }
                    .buttonStyle(.plain)

                    Button(action: { store.stepFrame(delta: 1) }) {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .medium))
                            .foregroundColor(.secondary)
                    }
                    .buttonStyle(.plain)

                    if let pt = store.currentPoint {
                        HStack(spacing: 5) {
                            Circle()
                                .fill(appBrandColor(for: pt.session.appName))
                                .frame(width: 6, height: 6)
                            Text(formatTimeHMS(pt.timestamp))
                                .font(.system(size: 11, weight: .medium, design: .monospaced))
                            Text(pt.session.appName)
                                .font(.system(size: 11))
                                .foregroundColor(.secondary)
                        }
                        .padding(.leading, 4)
                    }
                }

                Spacer()

                if let last = store.shuttlePoints.last {
                    Text(formatTimeHM(last.timestamp))
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundColor(.secondary.opacity(0.65))
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
    }
}
