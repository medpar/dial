import AppKit
import SwiftUI

// MARK: - Ink

extension Color {
    /// A color with its own light and dark steps (sRGB hex).
    init(light: UInt32, dark: UInt32) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            let v = isDark ? dark : light
            return NSColor(srgbRed: CGFloat((v >> 16) & 0xFF) / 255,
                           green: CGFloat((v >> 8) & 0xFF) / 255,
                           blue: CGFloat(v & 0xFF) / 255,
                           alpha: 1)
        })
    }
}

/// Chart colors. Categorical slots are used in this fixed order (validated
/// for adjacent pairs under color-vision deficiency in both modes); color
/// follows the entity, never its rank in the current view.
enum ChartInk {
    static let slots: [Color] = [
        Color(light: 0x257DE0, dark: 0x338CED), // blue
        Color(light: 0xF47230, dark: 0xE76624), // orange
        Color(light: 0x00B894, dark: 0x00A888), // aqua
        Color(light: 0xF2A600, dark: 0xD28E05), // yellow
        Color(light: 0xEE7FAC, dark: 0xE24D8B), // magenta
        Color(light: 0x008A17, dark: 0x0AAC23), // green
        Color(light: 0x6A4CE2, dark: 0x9887EF), // violet
        Color(light: 0xEC4647, dark: 0xEB6263), // red
    ]
    static let other = Color(light: 0xB8B8B8, dark: 0x5C5C5C)
    static let grid = Color.primary.opacity(0.08)
    static let baseline = Color.primary.opacity(0.22)
    static let empty = Color.primary.opacity(0.07)
    /// Sequential blue for magnitude; the step nearest "nothing" recedes into each surface.
    static let heat: [Color] = [
        Color(light: 0xCCE3FD, dark: 0x0F4A96),
        Color(light: 0x9DC8F7, dark: 0x1B64BE),
        Color(light: 0x519CED, dark: 0x257DE0),
        Color(light: 0x2370CD, dark: 0x519CED),
        Color(light: 0x0F4A96, dark: 0x9DC8F7),
    ]

    static func series(_ slot: Int?) -> Color {
        guard let slot, slot >= 0, slot < slots.count else { return other }
        return slots[slot]
    }
}

enum TokChart {
    static func niceStep(_ maxV: Double, ticks: Int) -> Double {
        guard maxV > 0 else { return 1 }
        let raw = maxV / Double(max(ticks, 1))
        let mag = pow(10, floor(log10(raw)))
        let norm = raw / mag
        let nice: Double = norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 2.5 ? 2.5 : norm <= 5 ? 5 : 10
        return nice * mag
    }

    static func axisText(_ v: Double, _ m: TokMetric, _ d: TokenDashboard) -> String {
        if v == 0 { return "0" }
        if m == .tokens { return TokFmt.axisTokens(v) }
        let x = d.money(v)
        let sym = d.currencySymbol
        if x >= 1000 { return sym + String(format: x >= 10_000 ? "%.0fK" : "%.1fK", x / 1000) }
        if x >= 10 { return sym + String(format: "%.0f", x) }
        return sym + String(format: x >= 1 ? "%.1f" : "%.2f", x)
    }

    /// A bar with a 4px rounded data end and a square baseline end.
    static func topRounded(_ r: CGRect, _ radius: CGFloat) -> Path {
        let rad = min(radius, r.width / 2, r.height)
        guard rad > 0.5 else { return Path(r) }
        var p = Path()
        p.move(to: CGPoint(x: r.minX, y: r.maxY))
        p.addLine(to: CGPoint(x: r.minX, y: r.minY + rad))
        p.addArc(tangent1End: CGPoint(x: r.minX, y: r.minY), tangent2End: CGPoint(x: r.minX + rad, y: r.minY), radius: rad)
        p.addLine(to: CGPoint(x: r.maxX - rad, y: r.minY))
        p.addArc(tangent1End: CGPoint(x: r.maxX, y: r.minY), tangent2End: CGPoint(x: r.maxX, y: r.minY + rad), radius: rad)
        p.addLine(to: CGPoint(x: r.maxX, y: r.maxY))
        p.closeSubpath()
        return p
    }
}

/// Quantile bins so one huge day doesn't wash the rest of the calendar out.
struct HeatScale {
    let cuts: [Double]

    init(_ values: [Double]) {
        let nz = values.filter { $0 > 0 }.sorted()
        guard !nz.isEmpty else { cuts = [1, 2, 3, 4]; return }
        func q(_ p: Double) -> Double { nz[min(nz.count - 1, Int(Double(nz.count - 1) * p))] }
        cuts = [q(0.2), q(0.4), q(0.6), q(0.8)]
    }

    func color(_ v: Double) -> Color {
        guard v > 0 else { return ChartInk.empty }
        var level = 0
        for c in cuts where v > c { level += 1 }
        return ChartInk.heat[min(level, ChartInk.heat.count - 1)]
    }
}

// MARK: - Tooltip

struct ChartTooltip: View {
    struct Row: Identifiable {
        var id: Int
        var color: Color?
        var name: String
        var value: String
    }

    let title: String
    var subtitle: String?
    let rows: [Row]

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(TypeScale.smallStrong)
            if let subtitle {
                Text(subtitle).font(TypeScale.small).foregroundStyle(.secondary)
            }
            ForEach(rows) { r in
                HStack(spacing: 6) {
                    if let c = r.color {
                        RoundedRectangle(cornerRadius: 2, style: .continuous).fill(c).frame(width: 8, height: 8)
                    }
                    Text(r.name).font(TypeScale.small).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 8)
                    Text(r.value).font(TypeScale.small.monospacedDigit())
                }
            }
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 7)
        .frame(width: 228, alignment: .leading)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.1)))
        .shadow(color: .black.opacity(0.14), radius: 8, y: 3)
        .allowsHitTesting(false)
    }
}

// MARK: - Stacked bars over time

struct StackedBarChart: View {
    let buckets: [TokBucket]
    let series: [TokSeries] // bottom to top
    let unit: TokBucketUnit
    let metric: TokMetric
    let dashboard: TokenDashboard
    var height: CGFloat = 196

    @State private var hover: Int?

    private struct Geo {
        var plot: CGRect
        var slot: CGFloat
        var bar: CGFloat
        var top: Double
        var ticks: [Double]

        func x(_ i: Int) -> CGFloat { plot.minX + slot * (CGFloat(i) + 0.5) }
        func y(_ v: Double) -> CGFloat { plot.maxY - CGFloat(v / top) * plot.height }

        func index(_ px: CGFloat, count: Int) -> Int? {
            guard count > 0, px >= plot.minX - 4, px <= plot.maxX + 4 else { return nil }
            return min(max(Int((px - plot.minX) / slot), 0), count - 1)
        }
    }

    private func geo(_ size: CGSize) -> Geo {
        let maxV = buckets.map(\.total).max() ?? 0
        let step = TokChart.niceStep(maxV, ticks: 3)
        let top = max(step * ceil(maxV / step), step)
        var ticks: [Double] = []
        var t = 0.0
        while t <= top + step * 0.001 {
            ticks.append(t)
            t += step
        }
        let labelW = (ticks.map { CGFloat(TokChart.axisText($0, metric, dashboard).count) }.max() ?? 3) * 6.4 + 8
        let plot = CGRect(x: labelW, y: 6, width: max(size.width - labelW - 2, 10), height: max(size.height - 6 - 20, 10))
        let slot = plot.width / CGFloat(max(buckets.count, 1))
        let bar = slot >= 5 ? min(24, slot * 0.66) : max(slot - 1, 0.8)
        return Geo(plot: plot, slot: slot, bar: bar, top: top, ticks: ticks)
    }

    var body: some View {
        GeometryReader { proxy in
            let g = geo(proxy.size)
            ZStack(alignment: .topLeading) {
                Canvas { ctx, _ in draw(&ctx, g) }
                Color.clear
                    .contentShape(Rectangle())
                    .onContinuousHover { phase in
                        switch phase {
                        case .active(let p): hover = g.index(p.x, count: buckets.count)
                        case .ended: hover = nil
                        }
                    }
                if let i = hover, let b = buckets[safe: i] {
                    let x = g.x(i)
                    tooltip(b)
                        .offset(x: x > g.plot.midX ? max(x - 228 - 12, 0) : min(x + 12, proxy.size.width - 228), y: 0)
                }
            }
        }
        .frame(height: height)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilitySummary)
    }

    private var accessibilitySummary: String {
        let total = buckets.map(\.total).reduce(0, +)
        let peak = buckets.max { $0.total < $1.total }
        var s = "\(metric.title) over time, \(TokFmt.value(total, metric, dashboard)) in total"
        if let peak, peak.total > 0 { s += ", highest \(TokFmt.value(peak.total, metric, dashboard)) on \(TokFmt.bucketLabel(peak, unit))" }
        return s
    }

    private func tooltip(_ b: TokBucket) -> some View {
        let rows = series.compactMap { s -> (TokSeries, Double)? in
            guard let v = b.values[s.id], v > 0 else { return nil }
            return (s, v)
        }
        .sorted { $0.1 > $1.1 }
        .prefix(8)
        .enumerated()
        .map { ChartTooltip.Row(id: $0.offset, color: ChartInk.series($0.element.0.slot), name: $0.element.0.name, value: TokFmt.value($0.element.1, metric, dashboard)) }
        return ChartTooltip(title: TokFmt.bucketLabel(b, unit),
                            subtitle: b.total > 0 ? "\(TokFmt.value(b.total, metric, dashboard)) in total" : "No usage",
                            rows: Array(rows))
    }

    private func draw(_ ctx: inout GraphicsContext, _ g: Geo) {
        let labelFont = Font.system(size: 10).monospacedDigit()
        for t in g.ticks {
            let y = (g.y(t)).rounded() - 0.5
            var p = Path()
            p.move(to: CGPoint(x: g.plot.minX, y: y))
            p.addLine(to: CGPoint(x: g.plot.maxX, y: y))
            ctx.stroke(p, with: .color(t == 0 ? ChartInk.baseline : ChartInk.grid), lineWidth: 1)
            ctx.draw(Text(TokChart.axisText(t, metric, dashboard)).font(labelFont).foregroundColor(.secondary),
                     at: CGPoint(x: g.plot.minX - 6, y: y), anchor: .trailing)
        }
        let maxLabels = max(Int(g.plot.width / 68), 2)
        let stride = max(Int(ceil(Double(buckets.count) / Double(maxLabels))), 1)
        for (i, b) in buckets.enumerated() where i % stride == 0 {
            var x = g.x(i)
            x = min(max(x, g.plot.minX + 14), g.plot.maxX - 14)
            ctx.draw(Text(TokFmt.axisLabel(b.start, unit)).font(.system(size: 10)).foregroundColor(.secondary),
                     at: CGPoint(x: x, y: g.plot.maxY + 5), anchor: .top)
        }
        for (i, b) in buckets.enumerated() where b.total > 0 {
            let x = g.x(i) - g.bar / 2
            let dim = hover != nil && hover != i
            let present = series.filter { (b.values[$0.id] ?? 0) > 0 }
            var acc = 0.0
            for (k, s) in present.enumerated() {
                let v = b.values[s.id] ?? 0
                let y0 = g.y(acc), y1 = g.y(acc + v)
                acc += v
                var rect = CGRect(x: x, y: y1, width: g.bar, height: y0 - y1)
                // 2px surface gap between stacked segments.
                if k > 0 && rect.height > 3 { rect.size.height -= 2 }
                guard rect.height >= 0.4 else { continue }
                let path = k == present.count - 1 ? TokChart.topRounded(rect, 4) : Path(rect)
                ctx.fill(path, with: .color(ChartInk.series(s.slot).opacity(dim ? 0.45 : 1)))
            }
        }
    }
}

/// Swatch + name legend that wraps.
struct SeriesLegend: View {
    let series: [TokSeries]

    var body: some View {
        FlowLayout(spacing: 14, lineSpacing: 6) {
            ForEach(series) { s in
                HStack(spacing: 6) {
                    RoundedRectangle(cornerRadius: 2, style: .continuous)
                        .fill(ChartInk.series(s.slot))
                        .frame(width: 9, height: 9)
                    Text(s.name).font(TypeScale.small).foregroundStyle(.secondary).lineLimit(1)
                }
            }
        }
    }
}

struct FlowLayout: Layout {
    var spacing: CGFloat = 12
    var lineSpacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxW = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, lineH: CGFloat = 0, w: CGFloat = 0
        for s in subviews {
            let sz = s.sizeThatFits(.unspecified)
            if x > 0 && x + sz.width > maxW {
                x = 0
                y += lineH + lineSpacing
                lineH = 0
            }
            x += sz.width + spacing
            lineH = max(lineH, sz.height)
            w = max(w, x - spacing)
        }
        return CGSize(width: min(w, maxW), height: y + lineH)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, lineH: CGFloat = 0
        for s in subviews {
            let sz = s.sizeThatFits(.unspecified)
            if x > bounds.minX && x + sz.width > bounds.maxX {
                x = bounds.minX
                y += lineH + lineSpacing
                lineH = 0
            }
            s.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(sz))
            x += sz.width + spacing
            lineH = max(lineH, sz.height)
        }
    }
}

// MARK: - Calendar

/// A year of days, one column per week (Monday on top). Cells grow or
/// shrink so the full 53 weeks always fit the width.
struct CalendarHeatmap: View {
    let values: [Double] // by day offset
    let costs: [Double]
    let dashboard: TokenDashboard
    let metric: TokMetric

    @State private var hover: Int?
    @State private var width: CGFloat = 640

    private let gap: CGFloat = 2
    private let left: CGFloat = 28
    private let top: CGFloat = 15

    private struct Grid {
        var cell: CGFloat
        var weeks: Int
        var firstOffset: Int // offset of Monday in column 0
        var originX: CGFloat
    }

    private func cellSize(_ width: CGFloat) -> CGFloat {
        min(max((width - left + gap) / 53 - gap, 6), 13)
    }

    private func grid(_ width: CGFloat) -> Grid {
        let cell = cellSize(width)
        let weeks = max(min(Int((width - left + gap) / (cell + gap)), 53), 4)
        let today = dashboard.todayOffset
        let wd = (Calendar.current.component(.weekday, from: dashboard.date(today)) + 5) % 7
        let firstMonday = today - wd - (weeks - 1) * 7
        let used = CGFloat(weeks) * (cell + gap) - gap
        return Grid(cell: cell, weeks: weeks, firstOffset: firstMonday, originX: left + max(width - left - used, 0))
    }

    var body: some View {
        GeometryReader { proxy in
            let g = grid(proxy.size.width)
            let visible = (0..<(g.weeks * 7)).compactMap { i -> Double? in
                let o = g.firstOffset + i
                return o >= 0 && o < values.count ? values[o] : nil
            }
            let scale = HeatScale(visible)
            ZStack(alignment: .topLeading) {
                Canvas { ctx, _ in draw(&ctx, g, scale) }
                Color.clear
                    .contentShape(Rectangle())
                    .onContinuousHover { phase in
                        switch phase {
                        case .active(let p):
                            let col = Int((p.x - g.originX) / (g.cell + gap))
                            let row = Int((p.y - top) / (g.cell + gap))
                            if p.x >= g.originX, p.y >= top, col >= 0, col < g.weeks, row >= 0, row < 7 {
                                let o = g.firstOffset + col * 7 + row
                                hover = (o >= 0 && o <= dashboard.todayOffset) ? o : nil
                            } else {
                                hover = nil
                            }
                        case .ended:
                            hover = nil
                        }
                    }
                if let o = hover {
                    let col = (o - g.firstOffset) / 7
                    let x = g.originX + CGFloat(col) * (g.cell + gap)
                    ChartTooltip(title: TokFmt.dayLong(dashboard.date(o)),
                                 subtitle: values[safe: o].map { v in v > 0 ? "\(TokFmt.tokens(v)) tokens · \(TokFmt.money(dashboard, costs[safe: o] ?? 0))" : "No usage" },
                                 rows: [])
                        .offset(x: x > proxy.size.width / 2 ? max(x - 228 - 10, 0) : x + g.cell + 10, y: 4)
                }
            }
            .onAppear { width = proxy.size.width }
            .onChange(of: proxy.size.width) { _, w in width = w }
        }
        .frame(height: top + 7 * (cellSize(width) + gap))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Daily \(metric.title.lowercased()) for the last year")
    }

    private func draw(_ ctx: inout GraphicsContext, _ g: Grid, _ scale: HeatScale) {
        let cal = Calendar.current
        let symbols = cal.shortWeekdaySymbols // Sunday first
        let radius = max(g.cell * 0.22, 1.5)
        for (row, wd) in [(0, 2), (2, 4), (4, 6)] {
            let y = top + CGFloat(row) * (g.cell + gap) + g.cell / 2
            ctx.draw(Text(symbols[wd - 1]).font(.system(size: 9)).foregroundColor(.secondary),
                     at: CGPoint(x: 0, y: y), anchor: .leading)
        }
        var lastMonth = -1
        var lastLabelX: CGFloat = -100
        for col in 0..<g.weeks {
            let x = g.originX + CGFloat(col) * (g.cell + gap)
            let monday = g.firstOffset + col * 7
            let m = cal.component(.month, from: dashboard.date(monday))
            if m != lastMonth {
                if lastMonth != -1 && x - lastLabelX > 26 {
                    ctx.draw(Text(TokFmt.monthShortFormatter.string(from: dashboard.date(monday)))
                        .font(.system(size: 9)).foregroundColor(.secondary),
                             at: CGPoint(x: x, y: 0), anchor: .topLeading)
                    lastLabelX = x
                }
                lastMonth = m
            }
            for row in 0..<7 {
                let o = monday + row
                guard o <= dashboard.todayOffset else { continue }
                let r = CGRect(x: x, y: top + CGFloat(row) * (g.cell + gap), width: g.cell, height: g.cell)
                let v = (o >= 0 && o < values.count) ? values[o] : 0
                ctx.fill(Path(roundedRect: r, cornerRadius: radius, style: .continuous), with: .color(scale.color(v)))
                if hover == o {
                    ctx.stroke(Path(roundedRect: r.insetBy(dx: -1, dy: -1), cornerRadius: radius + 0.5, style: .continuous),
                               with: .color(.primary.opacity(0.7)), lineWidth: 1)
                }
            }
        }
    }
}

struct HeatLegend: View {
    var body: some View {
        HStack(spacing: 3) {
            Text("Less").font(.system(size: 9)).foregroundStyle(.secondary)
            RoundedRectangle(cornerRadius: 2.5).fill(ChartInk.empty).frame(width: 10, height: 10)
            ForEach(0..<ChartInk.heat.count, id: \.self) { i in
                RoundedRectangle(cornerRadius: 2.5).fill(ChartInk.heat[i]).frame(width: 10, height: 10)
            }
            Text("More").font(.system(size: 9)).foregroundStyle(.secondary)
        }
        .accessibilityHidden(true)
    }
}

// MARK: - Hour × weekday

struct HourHeatmap: View {
    let grid: [[Double]] // Monday first × 24 hours
    let metric: TokMetric
    let dashboard: TokenDashboard

    @State private var hover: (Int, Int)?

    private let left: CGFloat = 28
    private let rowH: CGFloat = 13
    private let gap: CGFloat = 2

    var body: some View {
        GeometryReader { proxy in
            let cellW = max((proxy.size.width - left - gap * 23) / 24, 4)
            let scale = HeatScale(grid.flatMap { $0 })
            ZStack(alignment: .topLeading) {
                Canvas { ctx, _ in
                    let symbols = Calendar.current.shortWeekdaySymbols
                    for row in 0..<7 {
                        let y = CGFloat(row) * (rowH + gap)
                        if row % 2 == 0 {
                            ctx.draw(Text(symbols[(row + 1) % 7]).font(.system(size: 9)).foregroundColor(.secondary),
                                     at: CGPoint(x: 0, y: y + rowH / 2), anchor: .leading)
                        }
                        for h in 0..<24 {
                            let r = CGRect(x: left + CGFloat(h) * (cellW + gap), y: y, width: cellW, height: rowH)
                            ctx.fill(Path(roundedRect: r, cornerRadius: 2.5, style: .continuous), with: .color(scale.color(grid[row][h])))
                            if let hv = hover, hv.0 == row, hv.1 == h {
                                ctx.stroke(Path(roundedRect: r.insetBy(dx: -1, dy: -1), cornerRadius: 3, style: .continuous),
                                           with: .color(.primary.opacity(0.7)), lineWidth: 1)
                            }
                        }
                    }
                    for h in stride(from: 0, to: 24, by: 6) {
                        let x = left + CGFloat(h) * (cellW + gap)
                        ctx.draw(Text(String(format: "%02d:00", h)).font(.system(size: 9).monospacedDigit()).foregroundColor(.secondary),
                                 at: CGPoint(x: x, y: 7 * (rowH + gap) + 2), anchor: .topLeading)
                    }
                }
                Color.clear
                    .contentShape(Rectangle())
                    .onContinuousHover { phase in
                        switch phase {
                        case .active(let p):
                            let h = Int((p.x - left) / (cellW + gap))
                            let row = Int(p.y / (rowH + gap))
                            hover = (p.x >= left && h >= 0 && h < 24 && row >= 0 && row < 7) ? (row, h) : nil
                        case .ended:
                            hover = nil
                        }
                    }
                if let (row, h) = hover {
                    let x = left + CGFloat(h) * (cellW + gap)
                    let symbols = Calendar.current.weekdaySymbols
                    ChartTooltip(title: "\(symbols[(row + 1) % 7]) \(String(format: "%02d:00–%02d:00", h, (h + 1) % 24))",
                                 subtitle: grid[row][h] > 0 ? "\(TokFmt.value(grid[row][h], metric, dashboard)) in this range" : "No usage",
                                 rows: [])
                        .offset(x: x > proxy.size.width / 2 ? max(x - 228 - 8, 0) : x + cellW + 8,
                                y: min(CGFloat(row) * (rowH + gap), 7 * (rowH + gap) - 40))
                }
            }
        }
        .frame(height: 7 * (rowH + gap) + 14)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(peakDescription)
    }

    private var peakDescription: String {
        var best = (0, 0, 0.0)
        for r in 0..<7 { for h in 0..<24 where grid[r][h] > best.2 { best = (r, h, grid[r][h]) } }
        guard best.2 > 0 else { return "No usage by hour yet" }
        let day = Calendar.current.weekdaySymbols[(best.0 + 1) % 7]
        return "Busiest hour: \(day) at \(best.1):00"
    }
}

// MARK: - Small figures

struct Sparkline: View {
    let values: [Double]
    var color: Color = ChartInk.slots[0]

    var body: some View {
        Canvas { ctx, size in
            let maxV = values.max() ?? 0
            var base = Path()
            base.move(to: CGPoint(x: 0, y: size.height - 0.5))
            base.addLine(to: CGPoint(x: size.width, y: size.height - 0.5))
            ctx.stroke(base, with: .color(ChartInk.grid), lineWidth: 1)
            guard values.count > 1, maxV > 0 else { return }
            let step = size.width / CGFloat(values.count - 1)
            var line = Path()
            for (i, v) in values.enumerated() {
                let p = CGPoint(x: CGFloat(i) * step, y: size.height - 1.5 - CGFloat(v / maxV) * (size.height - 4))
                if i == 0 { line.move(to: p) } else { line.addLine(to: p) }
            }
            var area = line
            area.addLine(to: CGPoint(x: size.width, y: size.height))
            area.addLine(to: CGPoint(x: 0, y: size.height))
            area.closeSubpath()
            ctx.fill(area, with: .color(color.opacity(0.12)))
            ctx.stroke(line, with: .color(color), style: StrokeStyle(lineWidth: 2, lineCap: .round, lineJoin: .round))
        }
        .accessibilityHidden(true)
    }
}

/// Thin segmented bar: one whole split into parts, no text (the rows beside it carry the figures).
struct SegmentedBar: View {
    struct Part: Identifiable {
        var id: Int
        var value: Double
        var color: Color
    }

    let parts: [Part]
    var height: CGFloat = 8

    var body: some View {
        GeometryReader { g in
            let shown = parts.filter { $0.value > 0 }
            let total = shown.map(\.value).reduce(0, +)
            let avail = g.size.width - CGFloat(max(shown.count - 1, 0)) * 2
            HStack(spacing: 2) {
                ForEach(shown) { p in
                    Capsule(style: .continuous)
                        .fill(p.color)
                        .frame(width: total > 0 ? max(avail * CGFloat(p.value / total), 3) : 0)
                }
            }
        }
        .frame(height: height)
        .accessibilityHidden(true)
    }
}

/// Share bar for a ranked row: a thin track with the part filled.
struct ShareBar: View {
    let fraction: Double
    let color: Color

    var body: some View {
        GeometryReader { g in
            ZStack(alignment: .leading) {
                Capsule(style: .continuous).fill(ChartInk.empty)
                Capsule(style: .continuous).fill(color)
                    .frame(width: max(g.size.width * CGFloat(min(max(fraction, 0), 1)), fraction > 0 ? 3 : 0))
            }
        }
        .frame(height: 5)
        .accessibilityHidden(true)
    }
}
