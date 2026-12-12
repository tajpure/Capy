import SwiftUI
import AppKit

struct InspectorPanelView: View {
    @ObservedObject var store: ShuttleStore
    @State private var selectedTab: Int = 0 // 0 = 原文, 1 = 时间线

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Picker("", selection: $selectedTab) {
                    Text("原文").tag(0)
                    Text("时间线").tag(1)
                }
                .pickerStyle(.segmented)
                .controlSize(.small)
                .labelsHidden()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)

            Divider().opacity(0.45)

            if selectedTab == 0 {
                sessionDetailView
            } else {
                sessionStreamListView
            }
        }
    }

    @ViewBuilder
    private var sessionDetailView: some View {
        if let sess = store.inspectorSession ?? store.currentSession {
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(appBrandColor(for: sess.appName))
                            .frame(width: 7, height: 7)
                        Text(sess.appName)
                            .font(.system(size: 12, weight: .semibold))
                        Text("\(formatTimeHMS(sess.startedAt))–\(formatTimeHMS(sess.endedAt))")
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundColor(.secondary)

                        Spacer()

                        Button(action: {
                            store.copyToClipboard(sess.content, label: "已复制原文")
                        }) {
                            Image(systemName: "doc.on.doc")
                                .font(.system(size: 11))
                                .foregroundColor(.secondary)
                        }
                        .buttonStyle(.borderless)
                        .help("复制原文")

                        Button(action: {
                            let aiPayload = """
                            [Memory #\(sess.id)] \(store.selectedDate) \(formatTimeHMS(sess.startedAt))–\(formatTimeHMS(sess.endedAt)) | \(sess.appName) | \(sess.displayTitle)\(sess.url.map { " | \($0)" } ?? "")
                            ---
                            \(sess.content)
                            """
                            store.copyToClipboard(aiPayload, label: "已复制为 AI 上下文")
                        }) {
                            Image(systemName: "sparkles")
                                .font(.system(size: 11))
                                .foregroundColor(.accentColor)
                        }
                        .buttonStyle(.borderless)
                        .help("复制为 AI 上下文")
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
                        .help("在浏览器中打开")
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 10)

                Divider().opacity(0.45)

                ScrollView {
                    Text(sess.content)
                        .font(.system(size: 12))
                        .lineSpacing(4)
                        .foregroundColor(.primary.opacity(0.9))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .textSelection(.enabled)
                        .padding(12)
                }
            }
        } else {
            Text("暂无内容")
                .font(.system(size: 12))
                .foregroundColor(.secondary.opacity(0.6))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var sessionStreamListView: some View {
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
                            .background(
                                RoundedRectangle(cornerRadius: 6)
                                    .fill(isSelected ? Color.primary.opacity(0.09) : Color.clear)
                            )
                        }
                        .buttonStyle(.plain)
                        .id(sess.id)
                    }
                }
                .padding(8)
            }
            .onChange(of: store.currentSession?.id) { _, newId in
                if let target = newId, !store.isScrubbing {
                    withAnimation(.easeOut(duration: 0.15)) {
                        proxy.scrollTo(target, anchor: .center)
                    }
                }
            }
        }
    }
}
