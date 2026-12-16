import SwiftUI

/// Provider identity used by the menu bar popover's tabs, cards and meters.
extension ProviderKind {
    var accent: Color {
        switch self {
        case .claude: return Color(red: 0.84, green: 0.46, blue: 0.33)
        case .codex: return Color(red: 0.10, green: 0.62, blue: 0.54)
        case .antigravity: return Color(red: 0.26, green: 0.50, blue: 0.95)
        }
    }

    var symbol: String {
        switch self {
        case .claude: return "sparkle"
        case .codex: return "chevron.left.forwardslash.chevron.right"
        case .antigravity: return "atom"
        }
    }

    var desktopName: String {
        switch self {
        case .claude: return "Claude"
        case .codex: return "Codex"
        case .antigravity: return "Antigravity"
        }
    }
}

enum Theme {
    /// Meter fill: the provider's color until a limit gets close.
    static func level(_ pct: Double, _ kind: ProviderKind) -> Color {
        pct >= 75 ? Level.color(pct) : kind.accent
    }
}

extension Fmt {
    static func untilShort(_ date: Date) -> String {
        let s = Int(date.timeIntervalSinceNow)
        if s <= 0 { return "now" }
        if s < 3600 { return "\(s / 60 + 1)m" }
        if s < 86400 { return "\(s / 3600)h" }
        return "\(s / 86400)d"
    }

    /// Short window names for the narrow meter labels.
    static func shortWindow(_ label: String) -> String {
        switch label {
        case "5h session": return "5h"
        case "Weekly": return "Week"
        case "Monthly": return "Month"
        case "Gemini · 5h": return "Gem 5h"
        case "Gemini · Weekly": return "Gem wk"
        case "Claude/GPT · 5h": return "3P 5h"
        case "Claude/GPT · Weekly": return "3P wk"
        default:
            if label.hasPrefix("Weekly · ") { return String(label.dropFirst(9)) }
            if label.hasPrefix("Code review") { return "Review" }
            return label
        }
    }
}

/// One usage window as a labeled bar: name, fill, percent, time to reset.
struct UsageMeterRow: View {
    var kind: ProviderKind
    var window: UsageWindow

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var pct: Int { Int(window.usedPercent.rounded()) }

    var body: some View {
        HStack(spacing: 8) {
            Text(Fmt.shortWindow(window.label))
                .font(TypeScale.small)
                .foregroundStyle(.secondary)
                .frame(width: kind == .antigravity ? 46 : 40, alignment: .leading)
                .lineLimit(1)

            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.primary.opacity(0.08))
                    Capsule()
                        .fill(Theme.level(window.usedPercent, kind))
                        .frame(width: max(window.usedPercent > 0 ? 4 : 0, geo.size.width * min(max(window.usedPercent, 0), 100) / 100))
                }
            }
            .frame(height: 5)
            .animation(Motion.quick(reduceMotion), value: window.usedPercent)

            Text("\(pct)%")
                .font(TypeScale.smallStrong)
                .monospacedDigit()
                .foregroundStyle(window.usedPercent >= 75 ? Level.color(window.usedPercent) : .primary)
                .frame(width: 36, alignment: .trailing)

            Text(window.resetsAt.map { Fmt.untilShort($0) } ?? "")
                .font(TypeScale.small)
                .monospacedDigit()
                .foregroundStyle(.tertiary)
                .frame(width: 30, alignment: .trailing)
        }
        .help(window.resetsAt.map { "\(Fmt.windowName(window.label)): \(pct)% used, resets \(Fmt.clock.string(from: $0))" }
              ?? "\(Fmt.windowName(window.label)): \(pct)% used")
        .accessibilityElement(children: .combine)
    }
}

/// Up to two usage windows as small pills, for the compact list.
struct CompactUsagePills: View {
    var kind: ProviderKind
    var windows: [UsageWindow]

    var body: some View {
        HStack(spacing: 4) {
            ForEach(windows.prefix(2)) { w in
                let high = w.usedPercent >= 75
                HStack(spacing: 3) {
                    Text(Fmt.shortWindow(w.label)).foregroundStyle(.secondary)
                    Text("\(Int(w.usedPercent.rounded()))%")
                        .fontWeight(.semibold)
                        .foregroundStyle(high ? Level.color(w.usedPercent) : .primary)
                }
                .font(TypeScale.small)
                .monospacedDigit()
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .fill(high ? Level.color(w.usedPercent).opacity(0.14) : Color.primary.opacity(0.06))
                )
            }
        }
    }
}

/// Small state label (Active, Expired, a countdown).
struct StatusPill: View {
    var text: String
    var symbol: String? = nil
    var tint: Color = .secondary
    var filled: Bool = false

    var body: some View {
        HStack(spacing: 3) {
            if let symbol {
                Image(systemName: symbol).font(.system(size: 8.5, weight: .semibold))
            }
            Text(text)
                .font(.system(size: 10, weight: .semibold))
                .lineLimit(1)
        }
        .foregroundStyle(filled ? Color.white : tint)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(Capsule().fill(filled ? tint : tint.opacity(0.14)))
    }
}
