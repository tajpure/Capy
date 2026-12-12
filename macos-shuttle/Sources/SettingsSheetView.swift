import SwiftUI
import AppKit
import Foundation

// MARK: - Capy Settings Model (Config TOML + SIGHUP Hot-Reload)

struct CapyUserSettings: Equatable {
    var retentionDays: Int = 7
    var scheduleEnabled: Bool = false
    var weekdaysOnly: Bool = true
    var startTime: String = "09:00"
    var endTime: String = "18:00"

    static var configURL: URL {
        if let envPath = ProcessInfo.processInfo.environment["CAPY_CONFIG_PATH"], !envPath.isEmpty {
            return URL(fileURLWithPath: envPath)
        }
        return FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".config/capy/config.toml")
    }

    static var dataDirURL: URL {
        if let envDir = ProcessInfo.processInfo.environment["CAPY_DATA_DIR"], !envDir.isEmpty {
            return URL(fileURLWithPath: envDir)
        }
        return FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".local/share/capy")
    }

    static func load() -> CapyUserSettings {
        var settings = CapyUserSettings()
        guard let raw = try? String(contentsOf: configURL, encoding: .utf8) else {
            return settings
        }

        var inWorkSchedule = false
        for rawLine in raw.components(separatedBy: .newlines) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            if line.isEmpty || line.hasPrefix("#") { continue }
            if line.hasPrefix("[") && line.hasSuffix("]") {
                inWorkSchedule = (line == "[work_schedule]")
                continue
            }
            guard let eqIdx = line.firstIndex(of: "=") else { continue }
            let key = line[..<eqIdx].trimmingCharacters(in: .whitespaces)
            var val = line[line.index(after: eqIdx)...].trimmingCharacters(in: .whitespaces)
            // Strip inline comments outside quotes
            if !val.hasPrefix("\""), let hashIdx = val.firstIndex(of: "#") {
                val = val[..<hashIdx].trimmingCharacters(in: .whitespaces)
            }
            val = val.trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))

            if !inWorkSchedule {
                if key == "retention_days", let days = Int(val), days >= 0 {
                    settings.retentionDays = days
                }
            } else {
                switch key {
                case "enabled":
                    settings.scheduleEnabled = (val.lowercased() == "true")
                case "weekdays_only":
                    settings.weekdaysOnly = (val.lowercased() == "true")
                case "start_time":
                    if Self.isValidHHMM(val) { settings.startTime = val }
                case "end_time":
                    if Self.isValidHHMM(val) { settings.endTime = val }
                default:
                    break
                }
            }
        }
        return settings
    }

    static func isValidHHMM(_ s: String) -> Bool {
        let parts = s.split(separator: ":")
        guard parts.count == 2,
              let h = Int(parts[0]), let m = Int(parts[1]),
              (0...23).contains(h), (0...59).contains(m) else {
            return false
        }
        return true
    }

    /// Save via sibling `capy config set` if present, otherwise update `config.toml` in-place + SIGHUP `capyd`.
    func save() -> Bool {
        if saveViaSiblingCLI() {
            return true
        }
        let ok = saveTomlDirectly()
        if ok {
            Self.signalDaemonReload()
        }
        return ok
    }

    private func saveViaSiblingCLI() -> Bool {
        let bundleDir = Bundle.main.bundleURL.deletingLastPathComponent()
        let cliURL = bundleDir.appendingPathComponent("capy")
        guard FileManager.default.isExecutableFile(atPath: cliURL.path) else {
            return false
        }
        let proc = Process()
        proc.executableURL = cliURL
        proc.arguments = [
            "--config", Self.configURL.path,
            "--data-dir", Self.dataDirURL.path,
            "config", "set",
            "--retention-days", String(retentionDays),
            "--schedule", scheduleEnabled ? "on" : "off",
            "--start", startTime,
            "--end", endTime,
            "--weekdays-only", weekdaysOnly ? "true" : "false"
        ]
        proc.standardOutput = Pipe()
        proc.standardError = Pipe()
        do {
            try proc.run()
            proc.waitUntilExit()
            return proc.terminationStatus == 0
        } catch {
            return false
        }
    }

    private func saveTomlDirectly() -> Bool {
        let url = Self.configURL
        do {
            try FileManager.default.createDirectory(
                at: url.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            let existing = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
            var lines = existing.isEmpty ? [] : existing.components(separatedBy: .newlines)

            var foundRetention = false
            var inWorkSchedule = false
            var foundWorkScheduleSection = false
            var foundEnabled = false
            var foundWeekdays = false
            var foundStart = false
            var foundEnd = false

            for i in 0..<lines.count {
                let trimmed = lines[i].trimmingCharacters(in: .whitespaces)
                if trimmed.hasPrefix("[") && trimmed.hasSuffix("]") {
                    if inWorkSchedule {
                        // Append any missing keys before leaving [work_schedule]
                        var extra: [String] = []
                        if !foundEnabled { extra.append("enabled = \(scheduleEnabled ? "true" : "false")") }
                        if !foundWeekdays { extra.append("weekdays_only = \(weekdaysOnly ? "true" : "false")") }
                        if !foundStart { extra.append("start_time = \"\(startTime)\"") }
                        if !foundEnd { extra.append("end_time = \"\(endTime)\"") }
                        if !extra.isEmpty {
                            lines[i] = extra.joined(separator: "\n") + "\n\n" + lines[i]
                        }
                        foundEnabled = true; foundWeekdays = true; foundStart = true; foundEnd = true
                    }
                    inWorkSchedule = (trimmed == "[work_schedule]")
                    if inWorkSchedule { foundWorkScheduleSection = true }
                    continue
                }
                guard let eqIdx = trimmed.firstIndex(of: "="), !trimmed.hasPrefix("#") else { continue }
                let key = trimmed[..<eqIdx].trimmingCharacters(in: .whitespaces)

                if !inWorkSchedule && key == "retention_days" {
                    lines[i] = "retention_days = \(retentionDays)"
                    foundRetention = true
                } else if inWorkSchedule {
                    switch key {
                    case "enabled":
                        lines[i] = "enabled = \(scheduleEnabled ? "true" : "false")"
                        foundEnabled = true
                    case "weekdays_only":
                        lines[i] = "weekdays_only = \(weekdaysOnly ? "true" : "false")"
                        foundWeekdays = true
                    case "start_time":
                        lines[i] = "start_time = \"\(startTime)\""
                        foundStart = true
                    case "end_time":
                        lines[i] = "end_time = \"\(endTime)\""
                        foundEnd = true
                    default:
                        break
                    }
                }
            }

            if !foundRetention {
                lines.insert("retention_days = \(retentionDays)", at: 0)
            }
            if !foundWorkScheduleSection {
                lines.append("")
                lines.append("[work_schedule]")
                lines.append("enabled = \(scheduleEnabled ? "true" : "false")")
                lines.append("weekdays_only = \(weekdaysOnly ? "true" : "false")")
                lines.append("start_time = \"\(startTime)\"")
                lines.append("end_time = \"\(endTime)\"")
            } else if inWorkSchedule {
                if !foundEnabled { lines.append("enabled = \(scheduleEnabled ? "true" : "false")") }
                if !foundWeekdays { lines.append("weekdays_only = \(weekdaysOnly ? "true" : "false")") }
                if !foundStart { lines.append("start_time = \"\(startTime)\"") }
                if !foundEnd { lines.append("end_time = \"\(endTime)\"") }
            }

            let out = lines.joined(separator: "\n") + "\n"
            try out.write(to: url, atomically: true, encoding: .utf8)
            return true
        } catch {
            return false
        }
    }

    static func signalDaemonReload() {
        let pidURL = dataDirURL.appendingPathComponent("capyd.pid")
        guard let raw = try? String(contentsOf: pidURL, encoding: .utf8),
              let pid = Int32(raw.trimmingCharacters(in: .whitespacesAndNewlines)),
              pid > 0 else {
            return
        }
        _ = kill(pid, SIGHUP)
    }
}

// MARK: - Native SwiftUI Settings Sheet

struct SettingsSheetView: View {
    let onSaved: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var retentionDays: Int = 7
    @State private var scheduleEnabled: Bool = false
    @State private var weekdaysOnly: Bool = true
    @State private var startDate: Date = Self.dateFromHHMM("09:00")
    @State private var endDate: Date = Self.dateFromHHMM("18:00")

    private let quickRetentionPresets: [(label: String, days: Int)] = [
        ("纯文本", 0),
        ("1 天", 1),
        ("3 天", 3),
        ("7 天", 7),
        ("14 天", 14),
        ("30 天", 30)
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            // Header
            HStack {
                Text("Capy 偏好设置")
                    .font(.system(size: 14, weight: .semibold))
                Spacer()
                Button(action: { dismiss() }) {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 14))
                        .foregroundColor(.secondary.opacity(0.7))
                }
                .buttonStyle(.plain)
            }

            Divider().opacity(0.5)

            // Section 1: Visual Snapshot Retention
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Label("图片存储过期时间", systemImage: "photo.stack")
                        .font(.system(size: 12.5, weight: .medium))
                    Spacer()
                    Text(retentionDays == 0 ? "不保存图片（纯文本）" : "\(retentionDays) 天后自动销毁")
                        .font(.system(size: 11.5))
                        .foregroundColor(.secondary)
                }

                // Preset chips
                HStack(spacing: 6) {
                    ForEach(quickRetentionPresets, id: \.days) { preset in
                        Button(action: { retentionDays = preset.days }) {
                            Text(preset.label)
                                .font(.system(size: 11, weight: retentionDays == preset.days ? .semibold : .regular))
                                .padding(.horizontal, 9)
                                .padding(.vertical, 4)
                                .background(
                                    retentionDays == preset.days
                                        ? Color.accentColor.opacity(0.22)
                                        : Color.primary.opacity(0.06)
                                )
                                .foregroundColor(retentionDays == preset.days ? .accentColor : .primary)
                                .cornerRadius(6)
                        }
                        .buttonStyle(.plain)
                    }
                }

                // Custom stepper
                HStack(spacing: 8) {
                    Text("自定义天数：")
                        .font(.system(size: 11.5))
                        .foregroundColor(.secondary)
                    Stepper(value: $retentionDays, in: 0...365) {
                        Text("\(retentionDays) 天")
                            .font(.system(size: 12, design: .monospaced))
                            .frame(minWidth: 46, alignment: .leading)
                    }
                    .controlSize(.small)
                }

                Text("过期画面与 OCR 坐标会自动物理清理，提纯后的纯文本记忆永久保留在本地 SQLite 中。")
                    .font(.system(size: 10.5))
                    .foregroundColor(.secondary.opacity(0.85))
            }

            Divider().opacity(0.5)

            // Section 2: Monitoring Time Schedule
            VStack(alignment: .leading, spacing: 10) {
                Toggle(isOn: $scheduleEnabled) {
                    Label("仅在指定时间段内监控", systemImage: "clock")
                        .font(.system(size: 12.5, weight: .medium))
                }
                .toggleStyle(.switch)
                .controlSize(.small)

                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 12) {
                        Text("生效周期：")
                            .font(.system(size: 11.5))
                            .foregroundColor(.secondary)
                        Picker("", selection: $weekdaysOnly) {
                            Text("仅工作日（周一至周五）").tag(true)
                            Text("每天").tag(false)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .controlSize(.small)
                    }

                    HStack(spacing: 12) {
                        Text("时间范围：")
                            .font(.system(size: 11.5))
                            .foregroundColor(.secondary)
                        DatePicker("", selection: $startDate, displayedComponents: .hourAndMinute)
                            .labelsHidden()
                            .controlSize(.small)
                        Text("至")
                            .font(.system(size: 11.5))
                            .foregroundColor(.secondary)
                        DatePicker("", selection: $endDate, displayedComponents: .hourAndMinute)
                            .labelsHidden()
                            .controlSize(.small)
                        Spacer()
                    }
                }
                .disabled(!scheduleEnabled)
                .opacity(scheduleEnabled ? 1.0 : 0.45)

                Text(scheduleEnabled
                     ? "非监控时间段内将自动暂停截屏并落盘当前会话（支持跨午夜，如 22:00 至 06:00）。"
                     : "关闭后将全天候按需监控（仍受锁屏、隐私窗口与敏感应用熔断保护）。")
                    .font(.system(size: 10.5))
                    .foregroundColor(.secondary.opacity(0.85))
            }

            Spacer(minLength: 4)

            // Footer buttons
            HStack {
                Text(CapyUserSettings.configURL.path)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundColor(.secondary.opacity(0.7))
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer()
                Button("取消") {
                    dismiss()
                }
                .keyboardShortcut(.cancelAction)

                Button("保存并生效") {
                    let s = CapyUserSettings(
                        retentionDays: retentionDays,
                        scheduleEnabled: scheduleEnabled,
                        weekdaysOnly: weekdaysOnly,
                        startTime: Self.hhmmFromDate(startDate),
                        endTime: Self.hhmmFromDate(endDate)
                    )
                    if s.save() {
                        onSaved("设置已保存并热生效")
                        dismiss()
                    } else {
                        onSaved("保存失败，请检查配置权限")
                    }
                }
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(18)
        .frame(width: 440)
        .onAppear {
            let loaded = CapyUserSettings.load()
            retentionDays = loaded.retentionDays
            scheduleEnabled = loaded.scheduleEnabled
            weekdaysOnly = loaded.weekdaysOnly
            startDate = Self.dateFromHHMM(loaded.startTime)
            endDate = Self.dateFromHHMM(loaded.endTime)
        }
    }

    private static func dateFromHHMM(_ hhmm: String) -> Date {
        let parts = hhmm.split(separator: ":")
        let h = parts.count == 2 ? (Int(parts[0]) ?? 9) : 9
        let m = parts.count == 2 ? (Int(parts[1]) ?? 0) : 0
        var comps = Calendar.current.dateComponents([.year, .month, .day], from: Date())
        comps.hour = h
        comps.minute = m
        return Calendar.current.date(from: comps) ?? Date()
    }

    private static func hhmmFromDate(_ date: Date) -> String {
        let comps = Calendar.current.dateComponents([.hour, .minute], from: date)
        return String(format: "%02d:%02d", comps.hour ?? 9, comps.minute ?? 0)
    }
}
