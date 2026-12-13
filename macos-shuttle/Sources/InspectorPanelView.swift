import SwiftUI
import AppKit

struct InspectorPanelView: View {
    @ObservedObject var store: ShuttleStore
    private var selected: ShuttleStore.InspectorText { store.inspectorText }
    private var isPreviewing: Bool { store.isScrubbing || store.isPlaying }

    var body: some View {
        VStack(spacing: 0) {
            toolbar
            Divider().opacity(0.45)
            GeometryReader { area in
                VStack(spacing: 0) {
                    if isPreviewing {
                        livePreview
                    } else {
                        sessionDetailView
                    }
                    if store.showsRecordList {
                        Divider()
                        recordList
                            .frame(height: min(320, area.size.height * 0.38))
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private var toolbar: some View {
        HStack(spacing: 8) {
            TextRangePicker(store: store)
                .frame(maxWidth: .infinity)
                .help(store.hasFrameText ? Text("Choose text range") : Text("No text available for this screen"))

            Button {
                store.showsRecordList.toggle()
            } label: {
                Image(systemName: "list.bullet")
                    .frame(width: 24, height: 22)
                    .foregroundStyle(store.showsRecordList ? Color.accentColor : Color.secondary)
                    .background(store.showsRecordList ? Color.accentColor.opacity(0.14) : Color.clear,
                                in: RoundedRectangle(cornerRadius: 5))
            }
            .buttonStyle(.plain)
            .accessibilityLabel(store.showsRecordList ? Text("Hide records") : Text("Show records"))
            .help(store.showsRecordList ? Text("Hide records") : Text("Show records"))

            Menu {
                if selected == .original {
                    Button("Return to reading") { store.inspectorText = .session }
                } else {
                    Button("View original session text") { store.inspectorText = .original }
                }
            } label: {
                Image(systemName: "ellipsis")
                    .frame(width: 24, height: 22)
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .accessibilityLabel("More options")
            .help("More options")
            .disabled(isPreviewing || store.inspectorSession == nil)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    // Keep the preview lightweight while dragging or playing.
    @ViewBuilder
    private var livePreview: some View {
        if let point = store.currentPoint {
            VStack(alignment: .leading, spacing: 10) {
                Text(verbatim: point.session.appName + " · " + formatTimeHMS(point.timestamp))
                    .font(.headline)
                Text(verbatim: point.session.displayTitle).lineLimit(2)
                Text("Session excerpt").foregroundStyle(.secondary)
                Text(verbatim: String(point.session.content.suffix(480)))
                    .lineLimit(14)
                    .truncationMode(.head)
            }
            .font(.system(size: 12))
            .padding()
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }

    @ViewBuilder
    private var sessionDetailView: some View {
        if let sess = store.inspectorSession {
            let reading = selected == .frame ? store.frameReading : store.sessionReading
            let time = selected == .frame ? formatTimeHMS(store.inspectorFrameTime ?? sess.startedAt)
                : formatTimeHMS(sess.startedAt) + "–" + formatTimeHMS(sess.endedAt)
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(appBrandColor(for: sess.appName))
                            .frame(width: 7, height: 7)
                        Text(sess.appName)
                            .font(.system(size: 12, weight: .semibold))
                            .lineLimit(1)
                        Text(time)
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundColor(.secondary)

                        Spacer()

                        Button(action: {
                            let value = selected == .original ? sess.content : reading.text
                            store.copyToClipboard(value, label: "Copied text")
                        }) {
                            Image(systemName: "doc.on.doc")
                                .font(.system(size: 11))
                                .foregroundColor(.secondary)
                        }
                        .buttonStyle(.borderless)
                        .disabled(store.isScrubbing || (selected == .frame && store.isReadingFrame))
                        .help("Copy displayed text")

                        if selected != .frame {
                            Button(action: {
                                let aiPayload = """
                                [Memory #\(sess.id)] \(store.selectedDate) \(formatTimeHMS(sess.startedAt))–\(formatTimeHMS(sess.endedAt)) | \(sess.appName) | \(sess.displayTitle)\(sess.url.map { " | \($0)" } ?? "")
                                ---
                                \(sess.content)
                                """
                                store.copyToClipboard(aiPayload, label: "Copied as AI context")
                            }) {
                                Image(systemName: "sparkles")
                                    .font(.system(size: 11))
                                    .foregroundColor(.accentColor)
                            }
                            .buttonStyle(.borderless)
                            .help("Copy original session as AI context")
                            .disabled(store.isScrubbing)
                        }
                    }

                    if !sess.windowTitle.isEmpty && sess.windowTitle != sess.appName {
                        Text(sess.windowTitle)
                            .font(.system(size: 11))
                            .foregroundColor(.secondary)
                            .lineLimit(1)
                    }

                    if let urlStr = sess.url, let urlObj = URL(string: urlStr) {
                        Button(action: { NSWorkspace.shared.open(urlObj) }) {
                            HStack(spacing: 4) {
                                Image(systemName: "link")
                                    .font(.system(size: 10))
                                Text(urlStr)
                                    .font(.system(size: 10.5))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                            .foregroundColor(.accentColor)
                        }
                        .buttonStyle(.plain)
                        .help("Open in browser")
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 10)

                Divider().opacity(0.45)

                if selected == .original {
                    HStack {
                        Text("Original session text").foregroundStyle(.secondary)
                        Spacer()
                        Button("Return to reading") { store.inspectorText = .session }
                            .buttonStyle(.link)
                    }
                    .font(.caption)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(Color.primary.opacity(0.04))
                }

                ScrollView {
                    if selected == .frame && store.isReadingFrame {
                        ProgressView().controlSize(.small).padding(16)
                    } else if selected == .original {
                        Text(verbatim: sess.content)
                            .font(.system(size: 12))
                            .lineSpacing(4)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                            .padding(14)
                    } else {
                        ReadingBody(reading: reading, terms: sess.searchTerms) { text in
                            store.copyToClipboard(text, label: "Copied block")
                        }
                    }
                }
                .id("\(sess.id)-\(selected)-\(selected == .frame ? time : "")")
            }
        } else {
            Text("No content")
                .font(.system(size: 12))
                .foregroundColor(.secondary.opacity(0.6))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var recordList: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Records").fontWeight(.medium)
                Text(verbatim: String(store.filteredSessions.count)).monospacedDigit()
                Spacer()
                Button { store.showsRecordList = false } label: {
                    Image(systemName: "xmark").frame(width: 20, height: 20)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Hide records")
                .help("Hide records")
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            .padding(.horizontal, 12)
            .padding(.vertical, 4)

            if store.filteredSessions.isEmpty {
                Text("No records")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                recordRows
            }
        }
    }

    private var recordRows: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(store.filteredSessions.reversed()) { sess in
                        let isSelected = store.currentSession?.id == sess.id
                        Button(action: {
                            store.jumpToSession(id: sess.id)
                        }) {
                            HStack(spacing: 8) {
                                Circle()
                                    .fill(appBrandColor(for: sess.appName))
                                    .frame(width: 6, height: 6)

                                VStack(alignment: .leading, spacing: 2) {
                                    HStack {
                                        Text(sess.appName)
                                            .font(.system(size: 11.5, weight: .medium))
                                        Spacer()
                                        Text(formatTimeHMS(sess.startedAt))
                                            .font(.system(size: 10, design: .monospaced))
                                            .foregroundColor(.secondary.opacity(0.75))
                                    }
                                    if !sess.windowTitle.isEmpty && sess.windowTitle != sess.appName {
                                        Text(sess.windowTitle)
                                            .font(.system(size: 10.5))
                                            .foregroundColor(.secondary)
                                            .lineLimit(1)
                                    }
                                }
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .contentShape(Rectangle())
                            .background(
                                RoundedRectangle(cornerRadius: 6)
                                    .fill(isSelected ? Color.accentColor.opacity(0.14) : Color.clear)
                            )
                        }
                        .buttonStyle(.plain)
                        .id(sess.id)
                    }
                }
                .padding(8)
            }
            .onChange(of: store.inspectorSession?.id, initial: true) { _, newId in
                if let target = newId, !store.isScrubbing {
                    proxy.scrollTo(target, anchor: .center)
                }
            }
        }
    }
}


// SwiftUI's segmented Picker on macOS 14 ignores .disabled on individual segments.
private struct TextRangePicker: NSViewRepresentable {
    @ObservedObject var store: ShuttleStore

    func makeCoordinator() -> Coordinator { Coordinator(store: store) }

    func makeNSView(context: Context) -> NSSegmentedControl {
        let picker = NSSegmentedControl(
            labels: [String(localized: "Current screen"), String(localized: "Full session")],
            trackingMode: .selectOne, target: context.coordinator, action: #selector(Coordinator.selectRange(_:))
        )
        picker.setAccessibilityLabel(String(localized: "Text range"))
        picker.controlSize = .small
        picker.segmentDistribution = .fillEqually
        picker.setContentHuggingPriority(.defaultLow, for: .horizontal)
        return picker
    }

    func updateNSView(_ picker: NSSegmentedControl, context: Context) {
        picker.isEnabled = !store.isScrubbing && !store.isPlaying && store.inspectorSession != nil
        picker.setEnabled(store.hasFrameText, forSegment: 0)
        picker.selectedSegment = store.inspectorText == .frame ? 0 : 1
    }

    final class Coordinator: NSObject {
        let store: ShuttleStore
        init(store: ShuttleStore) { self.store = store }

        @objc func selectRange(_ sender: NSSegmentedControl) {
            store.inspectorText = sender.selectedSegment == 0 ? .frame : .session
        }
    }
}

struct ReadingBody: View {
    let reading: OCRReading
    let terms: [String]
    let copyBlock: (String) -> Void

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 13) {
            ForEach(reading.blocks.indices, id: \.self) { i in
                let block = reading.blocks[i]
                let code = block.style == .code
                let heading = block.style == .heading
                Text(highlight(block.text))
                    .font(heading ? .system(size: 15, weight: .semibold)
                        : .system(size: code ? 12 : 13, design: code ? .monospaced : .default))
                    .foregroundStyle(.primary)
                    .lineSpacing(code ? 3 : 5)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(code ? 10 : 0)
                    .background {
                        if code {
                            RoundedRectangle(cornerRadius: 7).fill(Color.primary.opacity(0.06))
                        }
                    }
                    .padding(.top, heading && i > 0 ? 5 : 0)
                    .contextMenu {
                        Button("Copy block") { copyBlock(block.text) }
                    }
            }
        }
        .padding(15)
    }

    private func highlight(_ value: String) -> AttributedString {
        var result = AttributedString(value)
        for term in terms where !term.isEmpty {
            var start = result.startIndex
            while start < result.endIndex,
                  let range = result[start...].range(of: term, options: .caseInsensitive),
                  range.upperBound > start {
                result[range].backgroundColor = Color.teal.opacity(0.36)
                start = range.upperBound
            }
        }
        return result
    }
}
