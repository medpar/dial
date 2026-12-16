import AppKit
import SwiftUI

/// The three providers Dial manages, in sidebar and segment order.
enum ProviderKind: String, CaseIterable, Identifiable {
    case claude
    case codex
    case antigravity

    var id: String { rawValue }

    init(_ provider: String) {
        self = ProviderKind(rawValue: provider) ?? .claude
    }

    var title: String {
        switch self {
        case .claude: return "Claude"
        case .codex: return "Codex"
        case .antigravity: return "Antigravity"
        }
    }

    /// Name of the desktop app the account opens in.
    var appName: String {
        switch self {
        case .claude: return "Claude"
        case .codex: return "Codex"
        case .antigravity: return "Antigravity"
        }
    }
}

/// Type scale: one display size for headers and gauge readouts, then body and
/// small. Everything else is differentiated by weight and color.
enum TypeScale {
    static let display = Font.system(size: 20, weight: .semibold)
    static let body = Font.system(size: 13)
    static let bodyStrong = Font.system(size: 13, weight: .semibold)
    static let small = Font.system(size: 11)
    static let smallStrong = Font.system(size: 11, weight: .medium)

    static func readout(_ size: CGFloat) -> Font {
        .system(size: size, weight: .semibold, design: .rounded).monospacedDigit()
    }
}

/// Color only ever encodes state: neutral ink until a limit gets close.
enum Level {
    static let caution = Color(nsColor: .systemOrange)
    static let limit = Color(nsColor: .systemRed)

    static func color(_ pct: Double?) -> Color {
        guard let pct else { return .primary }
        if pct >= 90 { return limit }
        if pct >= 75 { return caution }
        return .primary
    }
}

/// User-assigned account colors (Finder-style tags).
enum TagColor {
    static let choices = ["", "blue", "teal", "green", "yellow", "orange", "red", "pink", "purple"]

    static func color(_ name: String?) -> Color? {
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
}

enum Motion {
    /// Brisk ease-out for state changes the user caused.
    static func quick(_ reduce: Bool) -> Animation? {
        reduce ? nil : .timingCurve(0.22, 1, 0.36, 1, duration: 0.2)
    }
}

enum Fmt {
    static func percent(_ v: Double) -> String { "\(Int(v.rounded()))%" }

    /// Compact time until a date: 35m, 2h 10m, 4d.
    static func countdown(_ date: Date) -> String {
        let s = Int(date.timeIntervalSinceNow)
        if s <= 60 { return "1m" }
        if s < 3600 { return "\(s / 60)m" }
        if s < 10 * 3600 {
            let m = (s % 3600) / 60
            return m > 0 ? "\(s / 3600)h \(m)m" : "\(s / 3600)h"
        }
        if s < 86400 { return "\(s / 3600)h" }
        return "\(Int((Double(s) / 86400).rounded()))d"
    }

    static func ago(_ date: Date) -> String {
        let s = Int(-date.timeIntervalSinceNow)
        if s < 60 { return "just now" }
        if s < 3600 { return "\(s / 60)m ago" }
        if s < 86400 { return "\(s / 3600)h ago" }
        return "\(s / 86400)d ago"
    }

    static let clock: DateFormatter = {
        let f = DateFormatter()
        f.setLocalizedDateFormatFromTemplate("EEE jj:mm")
        return f
    }()

    static let date: DateFormatter = {
        let f = DateFormatter()
        f.dateStyle = .medium
        f.timeStyle = .short
        f.doesRelativeDateFormatting = true
        return f
    }()

    /// Human name for a usage window label coming from the engine.
    /// "5h session" → "5-hour", "Weekly · Opus" → "Opus weekly",
    /// "Gemini · 5h" → "Gemini 5-hour".
    static func windowName(_ label: String) -> String {
        func base(_ s: String) -> String {
            let t = s.trimmingCharacters(in: .whitespaces)
            if t.hasSuffix("h session") { return t.replacingOccurrences(of: "h session", with: "-hour") }
            if t.count <= 3, t.hasSuffix("h"), Int(t.dropLast()) != nil { return "\(t.dropLast())-hour" }
            return t
        }
        func isWindow(_ s: String) -> Bool {
            let t = s.trimmingCharacters(in: .whitespaces).lowercased()
            return t.hasSuffix("h session") || t == "weekly" || t == "monthly" || t.hasSuffix("days")
                || (t.count <= 3 && t.hasSuffix("h"))
        }
        let parts = label.components(separatedBy: " · ")
        guard parts.count == 2 else { return base(label) }
        let (group, window) = isWindow(parts[0]) ? (parts[1], parts[0]) : (parts[0], parts[1])
        let name = "\(group) \(base(window).lowercased())"
        return name.prefix(1).uppercased() + name.dropFirst()
    }

    /// "team · max 5x" → "Team Max 5x"; hides plans that carry no meaning.
    static func plan(_ raw: String?) -> String? {
        guard let raw, !raw.isEmpty else { return nil }
        let words = raw.replacingOccurrences(of: " · ", with: " ").split(separator: " ")
        let out = words.map { w -> String in
            let s = String(w)
            if s.first?.isNumber == true { return s }
            return s.prefix(1).uppercased() + s.dropFirst()
        }.joined(separator: " ")
        return out.lowercased() == "consumer" ? nil : out
    }
}

extension ProfileStatus {
    /// Email shown under the name, only when the name isn't already the email.
    var secondaryEmail: String? {
        guard let e = email, !e.isEmpty, e.caseInsensitiveCompare(label) != .orderedSame else { return nil }
        return e
    }

    var isOffline: Bool { authState == "error" }
}

extension DialStatus {
    func desktop(_ kind: ProviderKind) -> DesktopStatus {
        switch kind {
        case .claude: return desktop.claude
        case .codex: return desktop.codex
        case .antigravity: return desktop.antigravity
        }
    }

    /// Providers worth showing: they have accounts, a CLI, or an unsaved login.
    var visibleKinds: [ProviderKind] {
        ProviderKind.allCases.filter { k in
            guard let ps = provider(k.rawValue) else { return false }
            return !ps.profiles.isEmpty || ps.cliInstalled || ps.liveState == "unsaved"
        }
    }
}

/// Native confirmation for destructive actions.
@MainActor
enum Confirm {
    static func ask(_ title: String, detail: String, action: String) -> Bool {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = detail
        alert.alertStyle = .warning
        let button = alert.addButton(withTitle: action)
        button.hasDestructiveAction = true
        alert.addButton(withTitle: "Cancel")
        NSApp.activate(ignoringOtherApps: true)
        return alert.runModal() == .alertFirstButtonReturn
    }

    static func removeAccount(_ p: ProfileStatus, kind: ProviderKind) -> Bool {
        ask("Remove \(p.label)?",
            detail: "Dial forgets this login. It stays valid at \(kind.title) until it expires.",
            action: "Remove")
    }
}

extension View {
    /// Hairline-separated tinted surface used for inline notices.
    func noticeSurface() -> some View {
        padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}
