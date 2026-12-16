import SwiftUI

enum ProviderKind: String, CaseIterable, Identifiable {
    case claude
    case codex
    case antigravity

    var id: String { rawValue }

    var title: String {
        switch self {
        case .claude: return "Claude"
        case .codex: return "Codex"
        case .antigravity: return "Antigravity"
        }
    }

    var shortTitle: String {
        switch self {
        case .claude: return "Claude"
        case .codex: return "Codex"
        case .antigravity: return "Agy"
        }
    }

    var cliName: String {
        switch self {
        case .claude: return "claude"
        case .codex: return "codex"
        case .antigravity: return "agy"
        }
    }

    var desktopName: String {
        switch self {
        case .claude: return "Claude Desktop"
        case .codex: return "Codex / ChatGPT"
        case .antigravity: return "Antigravity"
        }
    }

    var symbol: String {
        switch self {
        case .claude: return "sparkle"
        case .codex: return "chevron.left.forwardslash.chevron.right"
        case .antigravity: return "atom"
        }
    }

    var accent: Color {
        switch self {
        case .claude: return Color(red: 0.85, green: 0.45, blue: 0.30)
        case .codex: return Color(red: 0.13, green: 0.65, blue: 0.56)
        case .antigravity: return Color(red: 0.25, green: 0.52, blue: 0.96)
        }
    }
}

enum Theme {
    static func kind(_ provider: String) -> ProviderKind {
        ProviderKind(rawValue: provider) ?? .claude
    }

    static func accent(_ provider: String) -> Color {
        kind(provider).accent
    }

    static func level(_ pct: Double, _ provider: String) -> Color {
        if pct >= 90 { return Color(nsColor: .systemRed) }
        if pct >= 75 { return Color(nsColor: .systemOrange) }
        return accent(provider)
    }

    static func levelText(_ pct: Double) -> Color {
        if pct >= 90 { return Color(nsColor: .systemRed) }
        if pct >= 75 { return Color(nsColor: .systemOrange) }
        return .primary
    }

    static func customDot(_ name: String?) -> Color? {
        switch name?.lowercased() {
        case "red": return .red
        case "orange": return .orange
        case "yellow": return .yellow
        case "green": return .green
        case "teal": return .teal
        case "blue": return .blue
        case "purple": return .purple
        case "pink": return .pink
        default: return nil
        }
    }

    static let colorChoices = ["", "blue", "teal", "green", "orange", "red", "purple", "pink", "yellow"]
}

enum Fmt {
    static func until(_ date: Date) -> String {
        let s = Int(date.timeIntervalSinceNow)
        if s <= 0 { return "now" }
        if s < 3600 { return "\(s / 60 + 1)m" }
        if s < 86400 { return "\(s / 3600)h \(String(format: "%02d", (s % 3600) / 60))m" }
        let d = s / 86400
        let h = (s % 86400) / 3600
        return h > 0 ? "\(d)d \(h)h" : "\(d)d"
    }

    static func untilShort(_ date: Date) -> String {
        let s = Int(date.timeIntervalSinceNow)
        if s <= 0 { return "now" }
        if s < 3600 { return "\(s / 60 + 1)m" }
        if s < 86400 { return "\(s / 3600)h" }
        return "\(s / 86400)d"
    }

    static func ago(_ date: Date) -> String {
        let s = Int(-date.timeIntervalSinceNow)
        if s < 45 { return "just now" }
        if s < 3600 { return "\(s / 60)m ago" }
        if s < 172_800 { return "\(s / 3600)h ago" }
        return "\(s / 86400)d ago"
    }

    static let when: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "EEE HH:mm"
        return f
    }()

    static let fullDate: DateFormatter = {
        let f = DateFormatter()
        f.dateStyle = .medium
        f.timeStyle = .short
        return f
    }()

    static func shortWindow(_ label: String) -> String {
        switch label {
        case "5h session": return "5h"
        case "Weekly": return "Week"
        case "Monthly": return "Month"
        default:
            if label.hasPrefix("Weekly · ") { return String(label.dropFirst(9)) }
            if label.hasPrefix("Code review") { return "Review" }
            if label == "Gemini · 5h" { return "Gem 5h" }
            if label == "Gemini · Weekly" { return "Gem wk" }
            if label == "Claude/GPT · 5h" { return "3P 5h" }
            if label == "Claude/GPT · Weekly" { return "3P wk" }
            return label
        }
    }
}
