import SwiftUI
import AppKit

/// Captures macOS Trackpad scroll/zoom events over the visual canvas
struct TrackpadScrollCatcher: NSViewRepresentable {
    let isZoomed: Bool
    let onHorizontalStep: (Int) -> Void
    let onPanDelta: (CGSize) -> Void
    let onZoomFactor: (CGFloat) -> Void

    func makeNSView(context: Context) -> ScrollCatcherNSView {
        let v = ScrollCatcherNSView()
        v.isZoomed = isZoomed
        v.onHorizontalStep = onHorizontalStep
        v.onPanDelta = onPanDelta
        v.onZoomFactor = onZoomFactor
        return v
    }

    func updateNSView(_ nsView: ScrollCatcherNSView, context: Context) {
        nsView.isZoomed = isZoomed
        nsView.onHorizontalStep = onHorizontalStep
        nsView.onPanDelta = onPanDelta
        nsView.onZoomFactor = onZoomFactor
    }

    final class ScrollCatcherNSView: NSView {
        var isZoomed: Bool = false
        var onHorizontalStep: ((Int) -> Void)?
        var onPanDelta: ((CGSize) -> Void)?
        var onZoomFactor: ((CGFloat) -> Void)?
        private var accumX: CGFloat = 0

        override func scrollWheel(with event: NSEvent) {
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            let dx = event.scrollingDeltaX
            let dy = event.scrollingDeltaY

            // Command/Option + Scroll zooms the image
            if flags.contains(.command) || flags.contains(.option) {
                guard abs(dy) > 0.01 else { return }
                let factor: CGFloat
                if event.hasPreciseScrollingDeltas {
                    factor = max(0.85, min(1.18, 1.0 + dy * 0.012))
                } else {
                    factor = dy > 0 ? 1.15 : (1.0 / 1.15)
                }
                onZoomFactor?(factor)
                return
            }

            // When zoomed in, two-finger scroll pans the image
            if isZoomed {
                let scale: CGFloat = event.hasPreciseScrollingDeltas ? 1.0 : 12.0
                onPanDelta?(CGSize(width: dx * scale, height: dy * scale))
                return
            }

            // At 100%, two-finger horizontal swipe scrubs frames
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
    @State private var panStartOffset: CGSize? = nil
    @State private var pinchStartScale: CGFloat? = nil
    @State private var canvasContainerSize: CGSize = .zero
    @State private var currentFittedSize: CGSize = .zero

    var body: some View {
        ZStack {
            Color.black.opacity(0.14)

            TrackpadScrollCatcher(
                isZoomed: store.isZoomed,
                onHorizontalStep: { delta in
                    store.stopPlayback()
                    store.stepFrame(delta: delta)
                },
                onPanDelta: { delta in
                    let next = CGSize(
                        width: store.zoomOffset.width + delta.width,
                        height: store.zoomOffset.height + delta.height
                    )
                    store.zoomOffset = clampOffset(next, scale: store.zoomScale)
                },
                onZoomFactor: { factor in
                    store.setZoom(store.zoomScale * factor)
                    store.zoomOffset = clampOffset(store.zoomOffset, scale: store.zoomScale)
                }
            )

            if let image = store.currentImage {
                GeometryReader { geo in
                    let fitted = aspectFitRect(imageSize: image.size, containerSize: geo.size)
                    let activeOffset = clampOffset(
                        store.zoomOffset,
                        scale: store.zoomScale,
                        fittedSize: fitted.size,
                        containerSize: geo.size
                    )

                    ZStack(alignment: .topLeading) {
                        Image(nsImage: image)
                            .resizable()
                            .interpolation(store.isZoomed ? .high : .medium)
                            .aspectRatio(contentMode: .fit)
                            .frame(width: fitted.width, height: fitted.height)
                            .cornerRadius(store.isZoomed ? 2 : 8)
                            .shadow(color: .black.opacity(0.28), radius: 14, y: 4)
                            .position(x: fitted.midX, y: fitted.midY)

                        // A captured app may already have its own search highlights.
                        if !store.isScrubbing && !store.isPlaying && !store.isLoadingImage && store.showOcrOverlay && !store.currentOcrBoxes.isEmpty {
                            ForEach(store.currentOcrBoxes) { box in
                                let bx = fitted.minX + CGFloat(box.x) * fitted.width
                                let by = fitted.minY + CGFloat(box.y) * fitted.height
                                let bw = max(8, CGFloat(box.w) * fitted.width)
                                let bh = max(8, CGFloat(box.h) * fitted.height)
                                let isHovered = hoveredBoxId == box.id
                                let isMatch = store.currentSession?.searchTerms.contains(where: box.matches) == true
                                let tint = isMatch ? Color.teal : Color.accentColor

                                RoundedRectangle(cornerRadius: 3)
                                    .fill(tint.opacity(isHovered ? 0.28 : isMatch ? 0.18 : 0))
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 3)
                                            .stroke(
                                                isMatch || isHovered ? tint : Color.clear,
                                                lineWidth: (isMatch ? 2 : 1.2) / store.zoomScale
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
                                    .help("Click to copy: \(box.text)")
                            }
                        }
                    }
                    .frame(width: geo.size.width, height: geo.size.height)
                    .scaleEffect(store.zoomScale)
                    .offset(activeOffset)
                    .clipped()
                    .onAppear {
                        canvasContainerSize = geo.size
                        currentFittedSize = fitted.size
                    }
                    .onChange(of: geo.size) { _, newSize in
                        canvasContainerSize = newSize
                        currentFittedSize = aspectFitRect(imageSize: image.size, containerSize: newSize).size
                        store.zoomOffset = clampOffset(store.zoomOffset, scale: store.zoomScale)
                    }
                    .onChange(of: store.zoomScale) { _, newScale in
                        store.zoomOffset = clampOffset(store.zoomOffset, scale: newScale)
                    }
                }
                .padding(.top, 14)
                .padding(.horizontal, 18)
                .padding(.bottom, store.shuttlePoints.isEmpty ? 18 : 78)
            } else if store.isLoadingImage {
                ProgressView().controlSize(.small)
            } else if let sess = store.currentSession {
                VStack(spacing: 8) {
                    Image(systemName: sess.sourceType == "audio" ? "waveform" : "clock.arrow.circlepath")
                        .font(.system(size: 28, weight: .light))
                        .foregroundColor(.secondary.opacity(0.6))
                    Group {
                        if sess.sourceType == "audio" {
                            Text("Audio transcript")
                        } else if !store.appliedQuery.isEmpty && store.currentFrame == nil {
                            Text("Text match · No matching screenshot")
                        } else {
                            Text(store.currentFrame?.imagePath.isEmpty == false ? "Snapshot unavailable" : "Text-only record")
                        }
                    }
                        .font(.system(size: 12))
                        .foregroundColor(.secondary)
                    Text(verbatim: sess.displayTitle)
                        .font(.headline)
                        .lineLimit(1)
                    Text(verbatim: sess.searchExcerpt ?? String(sess.content.suffix(800)))
                        .font(.system(size: 13, design: .monospaced))
                        .lineLimit(10)
                        .truncationMode(.head)
                        .frame(maxWidth: 600, alignment: .leading)
                        .padding()
                        .background(.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
                }
                .padding(.horizontal, 28)
                .padding(.bottom, 64)
            } else {
                Text("No records")
                    .font(.system(size: 13))
                    .foregroundColor(.secondary.opacity(0.6))
            }

            if store.isLoadingImage && store.currentImage != nil && !store.isScrubbing && !store.isPlaying {
                Color.black.opacity(0.35)
                ProgressView().controlSize(.small)
            }

            // Minimal floating Zoom + OCR toolbar in top-right corner of canvas
            if store.currentImage != nil && !store.isScrubbing && !store.isPlaying && !store.isLoadingImage {
                VStack {
                    HStack(spacing: 6) {
                        if let matchedTerm = store.currentFrame?.matchedTerm {
                            HStack(spacing: 5) {
                                Image(systemName: "magnifyingglass")
                                    .foregroundStyle(Color.teal)
                                Text("Found “\(matchedTerm)” on this screen")
                            }
                            .font(.system(size: 11, weight: .medium))
                            .lineLimit(1)
                            .padding(.horizontal, 8)
                            .frame(height: 22)
                            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 6))
                            .allowsHitTesting(false)
                        }
                        Spacer()

                        // Zoom Control Pill
                        HStack(spacing: 2) {
                            Button(action: { store.zoomOut() }) {
                                Image(systemName: "minus")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundColor(store.isZoomed ? .primary : .secondary.opacity(0.4))
                                    .frame(width: 22, height: 22)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .disabled(!store.isZoomed)
                            .help("Zoom Out (⌘-)")

                            Button(action: {
                                withAnimation(.easeOut(duration: 0.16)) {
                                    store.resetZoom()
                                }
                            }) {
                                Text(store.zoomPercentLabel)
                                    .font(.system(size: 10.5, weight: .semibold, design: .monospaced))
                                    .foregroundColor(store.isZoomed ? .accentColor : .secondary)
                                    .frame(minWidth: 38, minHeight: 22)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .help("Reset Zoom to 100% (⌘0 or Double-Click)")

                            Button(action: { store.zoomIn() }) {
                                Image(systemName: "plus")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundColor(store.zoomScale < ShuttleStore.maxZoomScale - 0.01 ? .primary : .secondary.opacity(0.4))
                                    .frame(width: 22, height: 22)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .disabled(store.zoomScale >= ShuttleStore.maxZoomScale - 0.01)
                            .help("Zoom In (⌘+)")
                        }
                        .padding(.horizontal, 3)
                        .background(.ultraThinMaterial)
                        .cornerRadius(6)

                        if !store.currentOcrBoxes.isEmpty {
                            Button(action: { store.showOcrOverlay.toggle() }) {
                                Image(systemName: "text.viewfinder")
                                    .font(.system(size: 11))
                                    .foregroundColor(store.showOcrOverlay ? .accentColor : .secondary)
                                    .frame(width: 24, height: 22)
                                    .background(.ultraThinMaterial)
                                    .cornerRadius(6)
                            }
                            .buttonStyle(.plain)
                            .help(store.showOcrOverlay ? "OCR text selection enabled (hover & click to copy)" : "Enable OCR text overlay")
                        }
                    }
                    Spacer()
                }
                .padding(12)
            }

            // Prominent Floating Player Control Dock
            if !store.shuttlePoints.isEmpty {
                VStack {
                    Spacer()
                    PlayerControlBarView(store: store)
                        .padding(.horizontal, 16)
                        .padding(.bottom, 14)
                }
            }
        }
        .contentShape(Rectangle())
        .onTapGesture(count: 2) {
            guard store.currentImage != nil else { return }
            store.toggleDoubleClickZoom()
        }
        .simultaneousGesture(
            MagnificationGesture()
                .onChanged { value in
                    guard store.currentImage != nil else { return }
                    if pinchStartScale == nil {
                        pinchStartScale = store.zoomScale
                    }
                    let base = pinchStartScale ?? 1.0
                    store.setZoom(base * value)
                    store.zoomOffset = clampOffset(store.zoomOffset, scale: store.zoomScale)
                }
                .onEnded { _ in
                    pinchStartScale = nil
                }
        )
        .gesture(
            DragGesture(minimumDistance: 6)
                .onChanged { val in
                    if store.isZoomed {
                        if panStartOffset == nil {
                            panStartOffset = store.zoomOffset
                        }
                        let base = panStartOffset ?? .zero
                        let next = CGSize(
                            width: base.width + val.translation.width,
                            height: base.height + val.translation.height
                        )
                        store.zoomOffset = clampOffset(next, scale: store.zoomScale)
                    } else {
                        if dragStartIndex == nil {
                            dragStartIndex = store.currentPointIndex
                            store.beginScrubbing()
                        }
                        guard let startIdx = dragStartIndex, !store.shuttlePoints.isEmpty else { return }
                        let deltaFrames = Int((val.translation.width / 14.0).rounded())
                        store.setCurrentIndex(startIdx + deltaFrames, hapticOnSessionChange: true)
                    }
                }
                .onEnded { val in
                    if panStartOffset != nil {
                        panStartOffset = nil
                    }
                    if let start = dragStartIndex {
                        store.setCurrentIndex(start + Int((val.translation.width / 14).rounded()))
                        dragStartIndex = nil
                        store.endScrubbing()
                    }
                }
        )
    }

    private func clampOffset(
        _ offset: CGSize,
        scale: CGFloat,
        fittedSize: CGSize? = nil,
        containerSize: CGSize? = nil
    ) -> CGSize {
        guard scale > 1.01 else { return .zero }
        let fit = fittedSize ?? currentFittedSize
        let cont = containerSize ?? canvasContainerSize
        guard fit.width > 0, fit.height > 0, cont.width > 0, cont.height > 0 else {
            return offset
        }
        let maxX = max(0, (fit.width * scale - cont.width) / 2)
        let maxY = max(0, (fit.height * scale - cont.height) / 2)
        return CGSize(
            width: max(-maxX, min(maxX, offset.width)),
            height: max(-maxY, min(maxY, offset.height))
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

// MARK: - Prominent Floating Player Control Dock

private struct PlayerTransportIconButton: View {
    let systemName: String
    let iconSize: CGFloat
    let disabled: Bool
    let helpText: String
    let action: () -> Void

    @State private var isHovered = false

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: iconSize, weight: .semibold))
                .foregroundColor(disabled ? .secondary.opacity(0.35) : (isHovered ? .primary : .primary.opacity(0.82)))
                .frame(width: 30, height: 30)
                .background(
                    Circle()
                        .fill(isHovered && !disabled ? Color.primary.opacity(0.12) : Color.clear)
                )
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .onHover { isHovered = $0 }
        .help(helpText)
    }
}

struct PlayerControlBarView: View {
    @ObservedObject var store: ShuttleStore
    @State private var isPlayHovered = false
    @State private var isSpeedHovered = false

    private var atStart: Bool {
        store.currentPointIndex <= 0
    }

    private var atEnd: Bool {
        store.currentPointIndex >= max(0, store.shuttlePoints.count - 1)
    }

    private var isActiveState: Bool {
        store.isPlaying || store.isScrubbing
    }

    var body: some View {
        HStack(spacing: 12) {
            // Transport Controls
            HStack(spacing: 4) {
                PlayerTransportIconButton(
                    systemName: "backward.end.fill",
                    iconSize: 12,
                    disabled: atStart,
                    helpText: "Previous app segment (⇧←)"
                ) {
                    store.stopPlayback()
                    store.stepSession(delta: -1)
                }

                PlayerTransportIconButton(
                    systemName: "backward.frame.fill",
                    iconSize: 13,
                    disabled: atStart,
                    helpText: "Previous frame (←)"
                ) {
                    store.stopPlayback()
                    store.stepFrame(delta: -1)
                }

                // Prominent Primary Play / Pause Button
                Button(action: { store.togglePlayback() }) {
                    ZStack {
                        Circle()
                            .fill(Color.accentColor)
                            .frame(width: 38, height: 38)
                            .shadow(
                                color: Color.accentColor.opacity(isPlayHovered || store.isPlaying ? 0.55 : 0.35),
                                radius: isPlayHovered || store.isPlaying ? 10 : 6,
                                y: 2
                            )

                        Image(systemName: store.isPlaying ? "pause.fill" : "play.fill")
                            .font(.system(size: 15, weight: .bold))
                            .foregroundColor(.white)
                            .offset(x: store.isPlaying ? 0 : 1)
                    }
                    .scaleEffect(isPlayHovered ? 1.06 : 1.0)
                    .animation(.easeOut(duration: 0.14), value: isPlayHovered)
                }
                .buttonStyle(.plain)
                .onHover { isPlayHovered = $0 }
                .padding(.horizontal, 4)
                .disabled(store.shuttlePoints.count < 2)
                .help(store.isPlaying ? "Pause (Space)" : "Play (Space)")

                PlayerTransportIconButton(
                    systemName: "forward.frame.fill",
                    iconSize: 13,
                    disabled: atEnd,
                    helpText: "Next frame (→)"
                ) {
                    store.stopPlayback()
                    store.stepFrame(delta: 1)
                }

                PlayerTransportIconButton(
                    systemName: "forward.end.fill",
                    iconSize: 12,
                    disabled: atEnd,
                    helpText: "Next app segment (⇧→)"
                ) {
                    store.stopPlayback()
                    store.stepSession(delta: 1)
                }
            }

            Divider()
                .frame(height: 22)
                .opacity(0.4)

            // Playback Speed Toggle Pill
            Button(action: { store.cyclePlaybackSpeed() }) {
                Text(store.playbackSpeedLabel)
                    .font(.system(size: 11.5, weight: .bold, design: .monospaced))
                    .foregroundColor(store.playbackSpeed != 1.0 ? .accentColor : .primary.opacity(0.85))
                    .padding(.horizontal, 9)
                    .padding(.vertical, 5)
                    .background(
                        Capsule()
                            .fill(
                                store.playbackSpeed != 1.0
                                    ? Color.accentColor.opacity(0.16)
                                    : Color.primary.opacity(isSpeedHovered ? 0.12 : 0.07)
                            )
                    )
            }
            .buttonStyle(.plain)
            .onHover { isSpeedHovered = $0 }
            .help("Cycle playback speed (0.5x / 1x / 2x / 4x)")

            if let pt = store.currentPoint {
                Divider()
                    .frame(height: 22)
                    .opacity(0.4)

                // Live Timecode + App Context + Frame Counter
                HStack(spacing: 8) {
                    Circle()
                        .fill(appBrandColor(for: pt.session.appName))
                        .frame(width: 8, height: 8)
                        .shadow(color: appBrandColor(for: pt.session.appName).opacity(0.6), radius: 3)

                    Text(formatTimeHMS(pt.timestamp))
                        .font(.system(size: 13, weight: .bold, design: .monospaced))
                        .foregroundColor(.primary)

                    Text(pt.session.appName)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundColor(.secondary)
                        .lineLimit(1)
                        .frame(maxWidth: 130, alignment: .leading)

                    Text("\(store.currentPointIndex + 1)/\(store.shuttlePoints.count)")
                        .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                        .foregroundColor(.secondary)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(
                            Capsule()
                                .fill(Color.primary.opacity(0.07))
                        )
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(
            Capsule()
                .fill(.ultraThickMaterial)
        )
        .overlay(
            Capsule()
                .strokeBorder(
                    isActiveState ? Color.accentColor.opacity(0.7) : Color.primary.opacity(0.16),
                    lineWidth: isActiveState ? 1.5 : 1.0
                )
        )
        .shadow(color: .black.opacity(0.32), radius: 14, y: 6)
        .animation(.easeOut(duration: 0.16), value: isActiveState)
    }
}
