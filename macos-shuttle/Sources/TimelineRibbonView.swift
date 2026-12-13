import SwiftUI

// The background is independent of the playhead. Repaint only after a
// reload/filter or resize, with at most one tiny session per pixel column.
private struct RibbonBackground: View, Equatable {
    let revision: Int
    let count: Int
    let segments: [RibbonSegment]

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.revision == rhs.revision }

    var body: some View {
        Canvas { context, size in
            let scale = TimelineScale(count: count, width: size.width)
            // Dark tracks absorb more of the color behind translucent segments.
            let opacity = context.environment.colorScheme == .dark ? 0.90 : 0.80
            var lastColumn = -1
            for segment in segments {
                let x = scale.edge(segment.points.lowerBound)
                let right = scale.edge(segment.points.upperBound)
                if Int(x) == lastColumn && right - x < 1 { continue }
                lastColumn = Int(x)
                let w = right - x
                let rect = CGRect(x: x, y: (size.height - 16) / 2,
                                  width: max(1, w - min(1.5, w / 6)), height: 16)
                context.fill(Path(roundedRect: rect, cornerRadius: min(4, w / 4)),
                             with: .color(segment.color.opacity(opacity)))
            }
        }
    }
}

struct TimelineRibbonView: View {
    @ObservedObject var store: ShuttleStore
    @State private var isHoveringTrack: Bool = false

    var body: some View {
        VStack(spacing: 6) {
            GeometryReader { geo in
                let width = max(geo.size.width, 1)
                let count = store.shuttlePoints.count
                let scale = TimelineScale(count: count, width: width)
                let needleX = scale.center(store.currentPointIndex)

                ZStack(alignment: .leading) {
                    RoundedRectangle(cornerRadius: 9)
                        .fill(Color.primary.opacity(0.05))
                        .overlay(
                            RoundedRectangle(cornerRadius: 9)
                                .strokeBorder(
                                    (store.isScrubbing || isHoveringTrack)
                                        ? RibbonPalette.accent.opacity(0.45)
                                        : Color.primary.opacity(0.12),
                                    lineWidth: 1
                                )
                        )

                    // Subtle played-progress highlight up to playhead
                    if count > 0 {
                        RoundedRectangle(cornerRadius: 9)
                            .fill(RibbonPalette.accent.opacity(0.07))
                            .frame(width: max(0, needleX))
                            .allowsHitTesting(false)
                    }

                    if count > 0 {
                        RibbonBackground(revision: store.timelineRevision, count: count, segments: store.segments)
                            .equatable()
                            .allowsHitTesting(false)
                        if let point = store.currentPoint {
                            let segment = store.segments[point.sessionIndex]
                            let x = scale.edge(segment.points.lowerBound)
                            let w = scale.edge(segment.points.upperBound) - x
                            RoundedRectangle(cornerRadius: min(4, w / 4))
                                .fill(segment.color)
                                .frame(width: max(1, w - min(1.5, w / 6)), height: 26)
                                .offset(x: x)
                                .allowsHitTesting(false)
                        }
                    } else {
                        Text("No records")
                            .font(.system(size: 11))
                            .foregroundColor(.secondary)
                            .frame(maxWidth: .infinity)
                    }

                    // Prominent Playhead Needle + Accent Grabber Knob + Floating Time Tooltip
                    if count > 0 {
                        ZStack {
                            Capsule()
                                .fill(Color.white)
                                .frame(width: 3.5, height: 36)
                                .shadow(color: .black.opacity(0.45), radius: 3)

                            Circle()
                                .fill(RibbonPalette.accent)
                                .frame(width: store.isScrubbing || isHoveringTrack ? 13 : 11, height: store.isScrubbing || isHoveringTrack ? 13 : 11)
                                .overlay(
                                    Circle()
                                        .strokeBorder(Color.white, lineWidth: 2)
                                )
                                .shadow(color: .black.opacity(0.4), radius: 3, y: 1)
                                .offset(y: -15)

                            if store.isScrubbing, let pt = store.currentPoint {
                                Text("\(formatTimeHMS(pt.timestamp)) · \(pt.session.appName)")
                                    .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                                    .padding(.horizontal, 9)
                                    .padding(.vertical, 4)
                                    .background(.ultraThickMaterial)
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 8)
                                            .strokeBorder(RibbonPalette.accent.opacity(0.5), lineWidth: 1)
                                    )
                                    .cornerRadius(8)
                                    .shadow(color: .black.opacity(0.25), radius: 4, y: 2)
                                    .offset(x: min(width - 96, max(96, needleX)) - needleX, y: -34)
                                    .fixedSize()
                            }
                        }
                        .position(x: needleX, y: geo.size.height / 2)
                        .allowsHitTesting(false)
                    }
                }
                .contentShape(Rectangle())
                .onHover { inside in
                    isHoveringTrack = inside
                }
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { val in
                            store.beginScrubbing()
                            guard count > 0 else { return }
                            store.setCurrentIndex(scale.index(at: val.location.x))
                        }
                        .onEnded { val in
                            store.setCurrentIndex(scale.index(at: val.location.x))
                            store.endScrubbing()
                        }
                )
            }
            .frame(height: 40)

            // Clean time-range bounds + live playback status badge
            HStack(spacing: 10) {
                if let first = store.shuttlePoints.first {
                    Text(formatTimeHM(first.timestamp))
                        .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                        .foregroundColor(.secondary)
                }

                Spacer()

                if store.isPlaying {
                    HStack(spacing: 5) {
                        Circle()
                            .fill(RibbonPalette.accent)
                            .frame(width: 6, height: 6)
                        Text("Playing · \(store.playbackSpeedLabel)")
                            .font(.system(size: 10.5, weight: .semibold))
                            .foregroundColor(RibbonPalette.accent)
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2)
                    .background(Capsule().fill(RibbonPalette.accent.opacity(0.10)))
                } else if store.isScrubbing, let pt = store.currentPoint {
                    Text("Scrubbing · \(formatTimeHMS(pt.timestamp))")
                        .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                        .foregroundColor(RibbonPalette.accent)
                } else if !store.shuttlePoints.isEmpty {
                    Text("Drag timeline or press Space to play")
                        .font(.system(size: 10))
                        .foregroundColor(.secondary)
                }

                Spacer()

                if let last = store.shuttlePoints.last {
                    Text(formatTimeHM(last.timestamp))
                        .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                        .foregroundColor(.secondary)
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 9)
    }
}
