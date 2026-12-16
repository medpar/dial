import AppKit
import SwiftUI

/// One account in the menu bar popover: a card with usage meters, or a single
/// compact row. Click to switch; the tiles give its other quick actions.
struct AccountRowView: View {
    @ObservedObject var store: Store
    var provider: String
    var profile: ProfileStatus
    var desktopInstalled: Bool
    var compact: Bool
    var isSelected: Bool
    var onInspect: () -> Void

    @State private var hovered = false
    @Environment(\.colorScheme) private var colorScheme

    private var kind: ProviderKind { ProviderKind(provider) }
    private var accent: Color { kind.accent }
    private var busy: Bool { store.busyRef == "\(provider):\(profile.id)" }

    var body: some View {
        Group {
            if compact { compactBody } else { cardBody }
        }
        .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .onHover { hovered = $0 }
        .onTapGesture(perform: primaryAction)
        .contextMenu {
            AccountMenu(store: store, kind: kind, profile: profile, showDetails: onInspect)
        }
        .opacity(profile.isPaused && !profile.active ? 0.7 : 1)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(profile.label + (profile.active ? ", active" : ""))
    }

    private func primaryAction() {
        if profile.isExpired {
            store.startRenewAccount(provider, profile)
        } else if !profile.active {
            Task { await store.use(provider, profile) }
        }
    }

    // MARK: Card

    private var cardBody: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                indicator

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(profile.label)
                            .font(.system(size: 13, weight: profile.active ? .semibold : .medium))
                            .lineLimit(1)
                            .truncationMode(.middle)
                        TagDot(color: profile.color)
                        if profile.isPinned {
                            Image(systemName: "pin.fill")
                                .font(.system(size: 8.5))
                                .foregroundStyle(.tertiary)
                                .accessibilityLabel("Pinned")
                        }
                    }
                    if let meta = metaLine {
                        meta
                            .font(TypeScale.small)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
                .layoutPriority(1)
                .help(tooltip)

                Spacer(minLength: 4)

                actionTiles(size: 26).fixedSize()
            }

            if !profile.isExpired {
                usageSection.padding(.leading, 26)
            }
        }
        .padding(.horizontal, 11)
        .padding(.vertical, 10)
        .background(cardBackground)
    }

    // MARK: Compact row

    private var compactBody: some View {
        HStack(spacing: 8) {
            indicator
            Text(profile.label)
                .font(.system(size: 13, weight: profile.active ? .semibold : .regular))
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
                .help(tooltip)
            TagDot(color: profile.color)
            if profile.isPinned {
                Image(systemName: "pin.fill")
                    .font(.system(size: 8))
                    .foregroundStyle(.tertiary)
            }

            Spacer(minLength: 4)

            if profile.isExpired {
                StatusPill(text: profile.pruneAt.flatMap { $0 > Date() ? Fmt.untilShort($0) : nil } ?? "Expired", tint: Level.caution)
                    .fixedSize()
            } else if profile.isPaused, let u = profile.cooldownUntil {
                StatusPill(text: Fmt.untilShort(u), tint: .secondary).fixedSize()
            } else if let ws = profile.usage?.windows, !ws.isEmpty {
                CompactUsagePills(kind: kind, windows: ws).fixedSize()
            }

            actionTiles(size: 23)
                .frame(width: 3 * 23 + 2 * 3, alignment: .trailing)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(cardBackground)
    }

    // MARK: Pieces

    /// Plan, email and state on one quiet line, set apart by weight and tone.
    private var metaLine: Text? {
        var parts: [Text] = []
        if let plan = Fmt.plan(profile.plan) {
            parts.append(Text(plan).fontWeight(.medium).foregroundColor(.secondary))
        }
        if let email = profile.secondaryEmail {
            parts.append(Text(email).foregroundColor(.secondary))
        }
        if let state = shortStatus {
            parts.append(Text(state.text).foregroundColor(state.color))
        }
        guard var line = parts.first else { return nil }
        for p in parts.dropFirst() { line = line + Text("   ") + p }
        return line
    }

    private var shortStatus: (text: String, color: Color)? {
        if profile.isExpired {
            if let at = profile.pruneAt {
                return (at > Date() ? "Removed in \(Fmt.untilShort(at))" : "Removing soon", Level.caution)
            }
            return ("Sign in again", Level.caution)
        }
        if profile.isPaused, let until = profile.cooldownUntil {
            return ("Paused \(Fmt.untilShort(until))", .secondary)
        }
        if profile.isOffline {
            let err = (profile.authError ?? "").lowercased()
            return (err.contains("rate limit") ? "Rate limited" : "Offline", .secondary)
        }
        return nil
    }

    private var tooltip: String {
        [profile.email, profile.org.flatMap { $0.lowercased().contains("organization") ? nil : $0 },
         Fmt.plan(profile.plan), profile.note, profile.authError]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "\n")
    }

    private var indicator: some View {
        let size: CGFloat = compact ? 14.5 : 16
        return ZStack {
            if busy {
                ProgressView().controlSize(.mini)
            } else if profile.active {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: size))
                    .foregroundStyle(accent)
            } else if profile.isExpired {
                Image(systemName: "exclamationmark.circle.fill")
                    .font(.system(size: size))
                    .foregroundStyle(Level.caution)
            } else if profile.isPaused {
                Image(systemName: "pause.circle.fill")
                    .font(.system(size: size))
                    .foregroundStyle(.secondary)
            } else {
                Circle()
                    .strokeBorder(Color.secondary.opacity(hovered ? 0.6 : 0.35), lineWidth: 1.5)
                    .frame(width: size - 1.5, height: size - 1.5)
            }
        }
        .frame(width: 16, height: 16)
    }

    @ViewBuilder
    private var usageSection: some View {
        if let u = profile.usage {
            VStack(alignment: .leading, spacing: 5) {
                if u.windows.isEmpty, let err = u.error, !err.isEmpty {
                    Text(err)
                        .font(TypeScale.small)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                } else {
                    ForEach(cardWindows(u.windows)) { w in
                        UsageMeterRow(kind: kind, window: w)
                    }
                }
            }
        } else {
            Text("Checking usage…")
                .font(TypeScale.small)
                .foregroundStyle(.tertiary)
        }
    }

    /// The card keeps to the two main limits; a model limit joins them only
    /// when it is the one about to stop you. The rest is in the Dial window.
    private func cardWindows(_ all: [UsageWindow]) -> [UsageWindow] {
        all.enumerated().filter { $0.offset < 2 || $0.element.usedPercent >= 90 }.map(\.element)
    }

    // MARK: Action tiles

    @ViewBuilder
    private func actionTiles(size: CGFloat) -> some View {
        let gap: CGFloat = 3
        if busy {
            ProgressView()
                .controlSize(compact ? .mini : .small)
                .frame(width: size, height: size)
        } else if profile.isExpired {
            HStack(spacing: gap) {
                Tile(symbol: "arrow.clockwise", tone: .tinted(Level.caution), size: size, weight: .semibold, help: "Sign in again") {
                    store.startRenewAccount(provider, profile)
                }
                Tile(symbol: "trash", tone: .destructive, size: size, help: "Remove account") {
                    store.confirmRemove(kind, profile)
                }
                MoreTile(size: size) {
                    AccountMenu(store: store, kind: kind, profile: profile, showDetails: onInspect)
                }
            }
        } else {
            HStack(spacing: gap) {
                if !profile.active {
                    Tile(symbol: "checkmark", tone: .tinted(accent), size: size, weight: .bold, help: "Switch to \(profile.label)") {
                        Task { await store.use(provider, profile) }
                    }
                }
                if desktopInstalled {
                    if provider == "claude" && profile.desktop == nil {
                        Tile(symbol: "person.badge.key", tone: .neutral, size: size, help: "Sign in to the Claude app") {
                            store.startClaudeDesktopSignin(forProfile: profile)
                        }
                    } else if provider == "claude" || provider == "codex" || profile.active {
                        let running = profile.desktopRunning == true
                        Tile(
                            symbol: running ? "macwindow" : "arrow.up.forward.app",
                            tone: running ? .tinted(accent) : .neutral,
                            size: size,
                            help: running ? "Show its \(kind.desktopName) window" : "Open in \(kind.desktopName)"
                        ) {
                            Task { await store.focusOrOpen(provider, profile) }
                        }
                    }
                }
                MoreTile(size: size) {
                    AccountMenu(store: store, kind: kind, profile: profile, showDetails: onInspect)
                }
            }
        }
    }

    @ViewBuilder
    private var cardBackground: some View {
        let shape = RoundedRectangle(cornerRadius: compact ? 8 : 10, style: .continuous)
        if profile.active {
            shape
                .fill(accent.opacity(hovered ? 0.14 : 0.10))
                .overlay(shape.strokeBorder(accent.opacity(hovered ? 0.55 : 0.4), lineWidth: 1))
        } else if isSelected {
            shape
                .fill(Color.primary.opacity(hovered ? 0.09 : 0.07))
                .overlay(shape.strokeBorder(Color.primary.opacity(0.18), lineWidth: 0.75))
        } else {
            shape
                .fill(Color.primary.opacity(colorScheme == .dark ? (hovered ? 0.075 : 0.045) : (hovered ? 0.055 : 0.03)))
                .overlay(shape.strokeBorder(Color.primary.opacity(hovered ? 0.12 : 0.06), lineWidth: 0.75))
        }
    }
}

// MARK: Tiles

private enum TileTone {
    case neutral
    case tinted(Color)
    case destructive

    func colors(hovered: Bool) -> (fg: Color, bg: Color) {
        switch self {
        case .neutral:
            return (Color.primary.opacity(hovered ? 0.95 : 0.7), Color.primary.opacity(hovered ? 0.12 : 0.055))
        case .tinted(let c):
            return (c, c.opacity(hovered ? 0.26 : 0.14))
        case .destructive:
            let red = Color(nsColor: .systemRed)
            return (hovered ? red : Color.primary.opacity(0.66), hovered ? red.opacity(0.16) : Color.primary.opacity(0.055))
        }
    }
}

private struct Tile: View {
    var symbol: String
    var tone: TileTone
    var size: CGFloat
    var weight: Font.Weight = .medium
    var help: String
    var action: () -> Void

    @State private var hovered = false

    var body: some View {
        let style = tone.colors(hovered: hovered)
        let shape = RoundedRectangle(cornerRadius: size >= 25 ? 7 : 6, style: .continuous)
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: size >= 25 ? 12.5 : 11, weight: weight))
                .foregroundStyle(style.fg)
                .frame(width: size, height: size)
                .background(shape.fill(style.bg))
                .contentShape(shape)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .help(help)
        .accessibilityLabel(help)
    }
}

private struct MoreTile<Content: View>: View {
    var size: CGFloat
    @ViewBuilder var content: () -> Content

    @State private var hovered = false

    var body: some View {
        let style = TileTone.neutral.colors(hovered: hovered)
        ZStack {
            RoundedRectangle(cornerRadius: size >= 25 ? 7 : 6, style: .continuous).fill(style.bg)
            Menu(content: content) {
                Image(systemName: "ellipsis")
                    .font(.system(size: size >= 25 ? 11.5 : 10, weight: .semibold))
                    .foregroundStyle(style.fg)
                    .frame(width: size, height: size)
                    .contentShape(Rectangle())
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .frame(width: size, height: size)
        }
        .frame(width: size, height: size)
        .onHover { hovered = $0 }
        .help("More actions")
        .accessibilityLabel("More actions")
    }
}
