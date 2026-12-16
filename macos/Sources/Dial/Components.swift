import SwiftUI

struct UsageMeterRow: View {
    var provider: String
    var window: UsageWindow
    var showFullLabel: Bool = false

    private var pct: Int { Int(window.usedPercent.rounded()) }
    private var barColor: Color { Theme.level(window.usedPercent, provider) }

    var body: some View {
        let labelWidth: CGFloat = showFullLabel ? 112 : (provider == "antigravity" ? 48 : 38)
        HStack(spacing: 8) {
            Text(showFullLabel ? window.label : Fmt.shortWindow(window.label))
                .font(.system(size: showFullLabel ? 12 : 11, weight: .regular))
                .foregroundStyle(.secondary)
                .frame(width: labelWidth, alignment: .leading)
                .lineLimit(1)

            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule()
                        .fill(Color.primary.opacity(0.08))
                    Capsule()
                        .fill(barColor)
                        .frame(width: max(window.usedPercent > 0 ? 4 : 0, geo.size.width * min(max(window.usedPercent, 0), 100) / 100))
                }
            }
            .frame(height: showFullLabel ? 7 : 6)

            Text("\(pct)%")
                .font(.system(size: showFullLabel ? 12 : 11, weight: .semibold).monospacedDigit())
                .foregroundStyle(Theme.levelText(window.usedPercent))
                .frame(width: 36, alignment: .trailing)

            Text(window.resetsAt.map { Fmt.untilShort($0) } ?? "—")
                .font(.system(size: showFullLabel ? 11.5 : 10.5).monospacedDigit())
                .foregroundStyle(.tertiary)
                .frame(width: showFullLabel ? 64 : 38, alignment: .trailing)
        }
        .help(window.resetsAt.map { "\(window.label): \(pct)% used · resets \(Fmt.when.string(from: $0))" } ?? "\(window.label): \(pct)% used")
    }
}

struct CompactUsagePills: View {
    var provider: String
    var windows: [UsageWindow]

    var body: some View {
        HStack(spacing: 4) {
            ForEach(windows.prefix(2)) { w in
                let pct = Int(w.usedPercent.rounded())
                let c = Theme.level(w.usedPercent, provider)
                HStack(spacing: 3) {
                    Text(Fmt.shortWindow(w.label))
                        .foregroundStyle(.secondary)
                    Text("\(pct)%")
                        .fontWeight(.semibold)
                        .foregroundStyle(w.usedPercent >= 75 ? c : .primary)
                }
                .font(.system(size: 10.5).monospacedDigit())
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .fill(w.usedPercent >= 75 ? c.opacity(0.14) : Color.primary.opacity(0.06))
                )
            }
        }
    }
}

struct StatusPill: View {
    var text: String
    var symbol: String? = nil
    var tint: Color = .secondary
    var filled: Bool = false

    var body: some View {
        HStack(spacing: 3.5) {
            if let symbol {
                Image(systemName: symbol)
                    .font(.system(size: 9.5, weight: .semibold))
            }
            Text(text)
                .font(.system(size: 10.5, weight: .medium))
                .lineLimit(1)
        }
        .foregroundStyle(filled ? Color.white : tint)
        .padding(.horizontal, 7)
        .padding(.vertical, 2.5)
        .background(
            Capsule()
                .fill(filled ? tint : tint.opacity(0.13))
        )
    }
}

struct BannerBar: View {
    var symbol: String
    var tint: Color
    var text: String
    var actionTitle: String? = nil
    var action: (() -> Void)? = nil

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: symbol)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(tint)
            Text(text)
                .font(.system(size: 11.5))
                .foregroundStyle(.primary)
                .lineLimit(2)
            Spacer(minLength: 4)
            if let actionTitle, let action {
                Button(actionTitle, action: action)
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .tint(tint)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(tint.opacity(0.10))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(tint.opacity(0.24), lineWidth: 0.75)
                )
        )
    }
}

struct SearchBox: View {
    @Binding var text: String
    var placeholder: String = "Filter accounts…"
    var focused: FocusState<Bool>.Binding? = nil

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
            Group {
                if let focused {
                    TextField(placeholder, text: $text).focused(focused)
                } else {
                    TextField(placeholder, text: $text)
                }
            }
            .textFieldStyle(.plain)
            .font(.system(size: 12.5))
            if !text.isEmpty {
                Button { text = "" } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5.5)
        .background(
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .fill(Color(nsColor: .textBackgroundColor).opacity(0.75))
                .overlay(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.12), lineWidth: 0.75)
                )
        )
    }
}

struct FlowLayout: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxW = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, rowH: CGFloat = 0, usedW: CGFloat = 0
        for s in subviews {
            let sz = s.sizeThatFits(.unspecified)
            if x > 0 && x + sz.width > maxW {
                usedW = max(usedW, x - spacing)
                x = 0
                y += rowH + spacing
                rowH = 0
            }
            x += sz.width + spacing
            rowH = max(rowH, sz.height)
        }
        usedW = max(usedW, x > 0 ? x - spacing : 0)
        return CGSize(width: min(maxW, usedW), height: y + rowH)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, rowH: CGFloat = 0
        for s in subviews {
            let sz = s.sizeThatFits(.unspecified)
            if x > bounds.minX && x + sz.width > bounds.maxX {
                x = bounds.minX
                y += rowH + spacing
                rowH = 0
            }
            s.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(sz))
            x += sz.width + spacing
            rowH = max(rowH, sz.height)
        }
    }
}
