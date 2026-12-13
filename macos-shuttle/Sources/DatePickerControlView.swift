import SwiftUI

// MARK: - Top-Right Compact Date Picker Control

struct DatePickerControlView: View {
    @ObservedObject var store: ShuttleStore
    @State private var showPopover: Bool = false

    var body: some View {
        HStack(spacing: 2) {
            Button(action: {
                store.stepDay(delta: -1)
            }) {
                Image(systemName: "chevron.left")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundColor(.secondary)
                    .frame(width: 20, height: 22)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Previous Day")

            Button(action: {
                showPopover.toggle()
            }) {
                HStack(spacing: 5) {
                    Image(systemName: "calendar")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundColor(.secondary)
                    Text(store.selectedDate)
                        .font(.system(size: 11.5, weight: .medium, design: .monospaced))
                        .foregroundColor(.primary)
                }
                .padding(.horizontal, 6)
                .frame(height: 22)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Select Date")
            .popover(isPresented: $showPopover, arrowEdge: .bottom) {
                CalendarPopoverView(store: store, isPresented: $showPopover)
            }

            Button(action: {
                store.stepDay(delta: 1)
            }) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundColor(store.canStepNextDay ? .secondary : .secondary.opacity(0.3))
                    .frame(width: 20, height: 22)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!store.canStepNextDay)
            .help("Next Day")
        }
        .padding(.horizontal, 3)
        .background(Color.primary.opacity(0.055))
        .cornerRadius(7)
    }
}

// MARK: - Calendar Popover

private struct CalendarPopoverView: View {
    @ObservedObject var store: ShuttleStore
    @Binding var isPresented: Bool

    @State private var displayedMonth: Date = Date()
    @State private var hoveredYMD: String? = nil

    private let calendar = Calendar.current
    private let columns = Array(repeating: GridItem(.flexible(), spacing: 2), count: 7)

    private static let monthTitleFormatter: DateFormatter = {
        let df = DateFormatter()
        df.dateFormat = "MMMM yyyy"
        return df
    }()

    private var todayStart: Date {
        calendar.startOfDay(for: Date())
    }

    private var todayYMD: String {
        ShuttleStore.formatDateYMD(todayStart)
    }

    private var currentMonthStart: Date {
        startOfMonth(for: todayStart)
    }

    private var canGoNextMonth: Bool {
        startOfMonth(for: displayedMonth) < currentMonthStart
    }

    private var orderedWeekdaySymbols: [String] {
        let symbols = calendar.veryShortWeekdaySymbols
        let offset = max(0, min(symbols.count - 1, calendar.firstWeekday - 1))
        return Array(symbols[offset...]) + Array(symbols[..<offset])
    }

    private struct DayCell: Identifiable {
        let id: String
        let date: Date?
        let dayNumber: Int
        let ymd: String
    }

    private var monthCells: [DayCell] {
        let monthStart = startOfMonth(for: displayedMonth)
        guard let range = calendar.range(of: .day, in: .month, for: monthStart) else {
            return []
        }

        let firstWeekday = calendar.component(.weekday, from: monthStart)
        let leadingEmpty = (firstWeekday - calendar.firstWeekday + 7) % 7

        var cells: [DayCell] = []
        cells.reserveCapacity(leadingEmpty + range.count)

        for i in 0..<leadingEmpty {
            cells.append(DayCell(id: "empty-\(i)", date: nil, dayNumber: 0, ymd: ""))
        }

        for day in range {
            if let date = calendar.date(byAdding: .day, value: day - 1, to: monthStart) {
                let ymd = ShuttleStore.formatDateYMD(date)
                cells.append(DayCell(id: ymd, date: date, dayNumber: day, ymd: ymd))
            }
        }

        return cells
    }

    var body: some View {
        let availableSet = store.availableDateSet

        VStack(spacing: 10) {
            // Month Navigation Header
            HStack {
                Button(action: { shiftMonth(by: -1) }) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundColor(.secondary)
                        .frame(width: 24, height: 24)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("Previous Month")

                Spacer()

                Text(Self.monthTitleFormatter.string(from: displayedMonth))
                    .font(.system(size: 12.5, weight: .semibold))
                    .foregroundColor(.primary)

                Spacer()

                Button(action: { shiftMonth(by: 1) }) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundColor(canGoNextMonth ? .secondary : .secondary.opacity(0.3))
                        .frame(width: 24, height: 24)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!canGoNextMonth)
                .help("Next Month")
            }

            // Weekday Labels
            LazyVGrid(columns: columns, spacing: 2) {
                ForEach(Array(orderedWeekdaySymbols.enumerated()), id: \.offset) { _, symbol in
                    Text(symbol)
                        .font(.system(size: 10, weight: .medium))
                        .foregroundColor(.secondary.opacity(0.75))
                        .frame(maxWidth: .infinity)
                }
            }

            // Days Grid
            LazyVGrid(columns: columns, spacing: 4) {
                ForEach(monthCells) { cell in
                    if let date = cell.date {
                        let isSelected = (cell.ymd == store.selectedDate)
                        let isToday = (cell.ymd == todayYMD)
                        let isFuture = (date > todayStart)
                        let hasRecords = availableSet.contains(cell.ymd)
                        let isHovered = (hoveredYMD == cell.ymd)

                        Button(action: {
                            store.selectDate(cell.ymd)
                            isPresented = false
                        }) {
                            VStack(spacing: 2) {
                                Text("\(cell.dayNumber)")
                                    .font(.system(size: 11.5, weight: (isSelected || isToday) ? .semibold : .regular))
                                    .foregroundColor(
                                        isSelected ? .white :
                                        isFuture ? .secondary.opacity(0.3) :
                                        hasRecords ? .primary : .secondary.opacity(0.75)
                                    )

                                Circle()
                                    .fill(
                                        hasRecords
                                            ? (isSelected ? Color.white.opacity(0.9) : Color.accentColor)
                                            : Color.clear
                                    )
                                    .frame(width: 4, height: 4)
                            }
                            .frame(maxWidth: .infinity)
                            .frame(height: 30)
                            .background(
                                Group {
                                    if isSelected {
                                        RoundedRectangle(cornerRadius: 6)
                                            .fill(Color.accentColor)
                                    } else if isHovered && !isFuture {
                                        RoundedRectangle(cornerRadius: 6)
                                            .fill(Color.primary.opacity(0.08))
                                    } else if isToday {
                                        RoundedRectangle(cornerRadius: 6)
                                            .strokeBorder(Color.accentColor.opacity(0.55), lineWidth: 1)
                                    } else {
                                        Color.clear
                                    }
                                }
                            )
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(isFuture)
                        .onHover { inside in
                            hoveredYMD = inside ? cell.ymd : (hoveredYMD == cell.ymd ? nil : hoveredYMD)
                        }
                    } else {
                        Color.clear
                            .frame(height: 30)
                    }
                }
            }

            Divider().opacity(0.45)

            // Footer: Legend + Quick Jump Buttons
            HStack(spacing: 8) {
                HStack(spacing: 4) {
                    Circle()
                        .fill(Color.accentColor)
                        .frame(width: 5, height: 5)
                    Text("Recorded")
                        .font(.system(size: 10))
                        .foregroundColor(.secondary)
                }

                Spacer()

                if let latest = store.availableDates.first,
                   latest != todayYMD,
                   latest != store.selectedDate {
                    Button("Latest") {
                        store.selectDate(latest)
                        isPresented = false
                    }
                    .buttonStyle(.plain)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundColor(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(Color.primary.opacity(0.06))
                    .cornerRadius(5)
                }

                Button("Today") {
                    store.selectToday()
                    isPresented = false
                }
                .buttonStyle(.plain)
                .font(.system(size: 11, weight: .medium))
                .foregroundColor(store.selectedDate == todayYMD ? .secondary.opacity(0.45) : .accentColor)
                .padding(.horizontal, 7)
                .padding(.vertical, 3)
                .background(Color.primary.opacity(0.06))
                .cornerRadius(5)
                .disabled(store.selectedDate == todayYMD)
            }
        }
        .padding(12)
        .frame(width: 264)
        .onAppear {
            displayedMonth = startOfMonth(for: store.selectedDateValue)
        }
    }

    private func startOfMonth(for date: Date) -> Date {
        let comps = calendar.dateComponents([.year, .month], from: date)
        return calendar.date(from: comps) ?? date
    }

    private func shiftMonth(by delta: Int) {
        if let next = calendar.date(byAdding: .month, value: delta, to: displayedMonth) {
            let nextStart = startOfMonth(for: next)
            if delta > 0 && nextStart > currentMonthStart {
                displayedMonth = currentMonthStart
            } else {
                displayedMonth = nextStart
            }
        }
    }
}
