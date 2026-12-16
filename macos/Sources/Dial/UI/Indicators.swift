import SwiftUI

/// Leading state symbol for an account row: in use, expired, paused or idle.
/// The same marks the popover uses, so one look means the same thing in both.
struct AccountGlyph: View {
    var profile: ProfileStatus
    var busy: Bool = false
    var size: CGFloat = 14

    var body: some View {
        Group {
            if busy {
                ProgressView().controlSize(.mini)
            } else if profile.isExpired {
                Image(systemName: "exclamationmark.circle.fill")
                    .foregroundStyle(Level.caution)
                    .accessibilityLabel("Expired")
            } else if profile.isPaused {
                Image(systemName: "pause.circle")
                    .foregroundStyle(.secondary)
                    .accessibilityLabel("Paused")
            } else if profile.active {
                Image(systemName: "checkmark.circle.fill")
                    .foregroundStyle(Color.accentColor)
                    .accessibilityLabel("In use")
            } else {
                Image(systemName: "circle")
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
        }
        .font(.system(size: size))
        .frame(width: size + 2, height: size + 2)
    }
}

/// Small Finder-style color tag after an account name.
struct TagDot: View {
    var color: String?

    var body: some View {
        if let c = TagColor.color(color) {
            Circle().fill(c).frame(width: 7, height: 7)
        }
    }
}
