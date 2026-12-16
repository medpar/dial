import AppKit
import SwiftUI

struct AccountRowView: View {
    @ObservedObject var store: Store
    var provider: String
    var profile: ProfileStatus
    var desktopInstalled: Bool
    var compact: Bool
    var isSelected: Bool
    var previewHovered: Bool = false
    var onInspect: () -> Void

    @State private var hovered = false
    @Environment(\.colorScheme) private var colorScheme

    private var accent: Color { Theme.accent(provider) }
    private var busy: Bool { store.busyRef == "\(provider):\(profile.id)" }
    private var isHovered: Bool { hovered || previewHovered }

    private enum IconTone {
        case neutral
        case tinted(Color)
        case destructive

        func colors(hovered: Bool) -> (fg: Color, bg: Color) {
            switch self {
            case .neutral:
                return (
                    Color.primary.opacity(hovered ? 0.96 : 0.72),
                    Color.primary.opacity(hovered ? 0.13 : 0.055)
                )
            case .tinted(let c):
                return (
                    c,
                    c.opacity(hovered ? 0.26 : 0.14)
                )
            case .destructive:
                let red = Color(nsColor: .systemRed)
                return (
                    hovered ? red : Color.primary.opacity(0.66),
                    hovered ? red.opacity(0.16) : Color.primary.opacity(0.055)
                )
            }
        }
    }

    var body: some View {
        Group {
            if compact { compactBody } else { comfortableBody }
        }
        .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .onHover { hovered = $0 }
        .contextMenu { contextMenuItems }
        .opacity(profile.isPaused && !profile.active ? 0.68 : 1.0)
    }

    // MARK: Comfortable Card (Default)

    private var comfortableBody: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(alignment: .center, spacing: 9) {
                indicator

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 5) {
                        if let dot = Theme.customDot(profile.color) {
                            Circle().fill(dot).frame(width: 6.5, height: 6.5)
                        }
                        Text(profile.label)
                            .font(.system(size: 13, weight: profile.active ? .semibold : .medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                        if profile.isPinned {
                            Image(systemName: "pin.fill")
                                .font(.system(size: 8.5))
                                .foregroundStyle(.tertiary)
                        }
                        if profile.active {
                            StatusPill(text: "Active", tint: accent, filled: true)
                                .fixedSize()
                        } else if profile.isExpired {
                            StatusPill(text: "Expired", tint: .orange)
                                .fixedSize()
                        }
                    }

                    if !metaLine.isEmpty {
                        Text(metaLine)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
                .layoutPriority(1)
                .help(cardTooltip)

                Spacer(minLength: 4)

                actionButtons(compact: false)
                    .fixedSize()
            }

            if !profile.isExpired {
                usageSection
                    .padding(.leading, 25)
            }
        }
        .padding(.horizontal, 11)
        .padding(.vertical, 9)
        .background(cardBackground)
        .onTapGesture {
            if profile.isExpired {
                store.startRenewAccount(provider, profile)
            } else if !profile.active {
                Task { await store.use(provider, profile) }
            }
        }
    }

    // MARK: Compact Row (For Many Accounts)

    private var compactBody: some View {
        HStack(spacing: 8) {
            indicator
            if let dot = Theme.customDot(profile.color) {
                Circle().fill(dot).frame(width: 5.5, height: 5.5)
            }
            Text(profile.label)
                .font(.system(size: 12.5, weight: profile.active ? .semibold : .regular))
                .foregroundStyle(.primary)
                .lineLimit(1)
                .truncationMode(.tail)
                .layoutPriority(1)
                .help(cardTooltip)
            if profile.isPinned {
                Image(systemName: "pin.fill")
                    .font(.system(size: 8))
                    .foregroundStyle(.tertiary)
            }

            Spacer(minLength: 4)

            if profile.isExpired {
                let tag: String = {
                    if let pa = profile.pruneAt, pa > Date() { return Fmt.untilShort(pa) }
                    return "Expired"
                }()
                StatusPill(text: tag, tint: .orange)
                    .fixedSize()
            } else if profile.isPaused, let u = profile.cooldownUntil {
                StatusPill(text: Fmt.untilShort(u), symbol: "pause.fill", tint: .orange)
                    .fixedSize()
            } else if let ws = profile.usage?.windows, !ws.isEmpty {
                CompactUsagePills(provider: provider, windows: ws)
                    .fixedSize()
            }

            actionButtons(compact: true)
                .frame(width: compactActionWidth, alignment: .trailing)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(cardBackground)
        .onTapGesture {
            if profile.isExpired {
                store.startRenewAccount(provider, profile)
            } else if !profile.active {
                Task { await store.use(provider, profile) }
            }
        }
    }

    // MARK: Metadata

    /// Single calm line combining only non-redundant info (plan, email, short state).
    /// Full org, note, and error text live in `cardTooltip` and the Manager inspector.
    private var metaLine: String {
        var parts: [String] = []
        if let plan = profile.plan, !plan.isEmpty {
            parts.append(plan)
        }
        if let email = profile.email, !email.isEmpty,
           email.caseInsensitiveCompare(profile.label) != .orderedSame {
            parts.append(email)
        }
        if let status = shortStatus {
            parts.append(status)
        }
        return parts.joined(separator: " · ")
    }

    private var shortStatus: String? {
        if profile.isExpired {
            if let pa = profile.pruneAt {
                return pa > Date() ? "Removes in \(Fmt.untilShort(pa))" : "Removing soon"
            }
            return "Sign in again"
        }
        if profile.isPaused, let until = profile.cooldownUntil {
            return "Paused \(Fmt.untilShort(until))"
        }
        if profile.authState == "error" {
            let err = (profile.authError ?? "").lowercased()
            return err.contains("rate limit") ? "Rate limited" : "Offline"
        }
        if desktopInstalled {
            switch profile.desktop {
            case "main":
                if provider == "claude" { return "Main window" }
                return profile.desktopRunning == true ? "App open" : nil
            case "window":
                return "Window open"
            case "saved":
                return "App ready"
            default:
                return nil
            }
        }
        return nil
    }

    private var cardTooltip: String {
        var lines: [String] = []
        if let e = profile.email, !e.isEmpty { lines.append(e) }
        if let o = profile.org, !o.isEmpty, !o.lowercased().contains("organization") { lines.append(o) }
        if let pl = profile.plan, !pl.isEmpty { lines.append("Plan: \(pl)") }
        if let n = profile.note, !n.isEmpty { lines.append(n) }
        if let err = profile.authError, !err.isEmpty { lines.append(err) }
        return lines.joined(separator: "\n")
    }

    // MARK: Subviews

    private var indicator: some View {
        ZStack {
            if profile.active {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: compact ? 14.5 : 16))
                    .foregroundStyle(accent)
            } else if profile.isExpired {
                Image(systemName: "exclamationmark.circle.fill")
                    .font(.system(size: compact ? 14.5 : 16))
                    .foregroundStyle(.orange)
            } else if profile.isPaused {
                Image(systemName: "pause.circle.fill")
                    .font(.system(size: compact ? 14.5 : 16))
                    .foregroundStyle(.secondary)
            } else {
                Circle()
                    .strokeBorder(Color.secondary.opacity(0.35), lineWidth: 1.5)
                    .frame(width: compact ? 13.5 : 15, height: compact ? 13.5 : 15)
            }
        }
        .frame(width: 16, height: 16)
    }

    @ViewBuilder
    private var usageSection: some View {
        if let u = profile.usage {
            VStack(alignment: .leading, spacing: 4) {
                if u.windows.isEmpty, let err = u.error, !err.isEmpty {
                    Text(err)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                } else {
                    ForEach(u.windows) { w in
                        UsageMeterRow(provider: provider, window: w)
                    }
                }
                if let extras = u.extra, !extras.isEmpty {
                    Text(extras.map { "\($0.label): \($0.value)" }.joined(separator: " · "))
                        .font(.system(size: 10.5))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                }
            }
        } else {
            Text("Refreshing usage…")
                .font(.system(size: 10.5))
                .foregroundStyle(.tertiary)
        }
    }

    @ViewBuilder
    private func actionButtons(compact isCompact: Bool) -> some View {
        let size: CGFloat = isCompact ? 23 : 26
        let gap: CGFloat = isCompact ? 3 : 4
        if busy {
            ProgressView()
                .controlSize(isCompact ? .mini : .small)
                .frame(width: size, height: size)
        } else if profile.isExpired {
            HStack(spacing: gap) {
                IconTileButton(symbol: "arrow.clockwise", tone: .tinted(.orange), size: size, weight: .semibold, help: "Sign in again") {
                    store.startRenewAccount(provider, profile)
                }
                IconTileButton(symbol: "trash", tone: .destructive, size: size, help: "Remove account") {
                    Task { await store.removeAccount(provider, profile) }
                }
                MoreMenuTile(size: size) { contextMenuItems }
            }
        } else {
            HStack(spacing: gap) {
                if !profile.active {
                    IconTileButton(symbol: "checkmark", tone: .tinted(accent), size: size, weight: .bold, help: "Switch to \(profile.label)") {
                        Task { await store.use(provider, profile) }
                    }
                }
                if desktopInstalled {
                    if provider == "claude" && profile.desktop == nil {
                        IconTileButton(symbol: "person.badge.key", tone: .neutral, size: size, help: "Sign in to Claude Desktop") {
                            store.startClaudeDesktopSignin(forProfile: profile)
                        }
                    } else if provider == "claude" || provider == "codex" || profile.active {
                        let running = profile.desktopRunning == true
                        IconTileButton(
                            symbol: running ? "macwindow" : "arrow.up.forward.app",
                            tone: running ? .tinted(accent) : .neutral,
                            size: size,
                            help: running ? "Focus \(Theme.kind(provider).desktopName) window" : "Open \(Theme.kind(provider).desktopName) window"
                        ) {
                            Task { await store.focusOrOpen(provider, profile) }
                        }
                    }
                }
                if !isCompact && provider != "antigravity" {
                    IconTileButton(symbol: "apple.terminal", tone: .neutral, size: size, help: "Open isolated terminal") {
                        store.openTerminalSession(provider, profile)
                    }
                }
                MoreMenuTile(size: size) { contextMenuItems }
            }
        }
    }

    private var compactActionWidth: CGFloat {
        // Reserve room for up to 3 compact icon tiles (e.g. Switch/Desktop/More or Renew/Trash/More)
        // so usage pills stay vertically aligned across every row.
        3 * 23 + 2 * 3
    }

    private struct IconTileButton: View {
        var symbol: String
        var tone: IconTone
        var size: CGFloat
        var weight: Font.Weight = .medium
        var help: String
        var action: () -> Void

        @State private var hovered = false

        var body: some View {
            let style = tone.colors(hovered: hovered)
            let radius: CGFloat = size >= 25 ? 6.5 : 6
            Button(action: action) {
                Image(systemName: symbol)
                    .font(.system(size: size >= 25 ? 12.5 : 11, weight: weight))
                    .foregroundStyle(style.fg)
                    .frame(width: size, height: size)
                    .background(
                        RoundedRectangle(cornerRadius: radius, style: .continuous)
                            .fill(style.bg)
                    )
                    .contentShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
            }
            .buttonStyle(.plain)
            .onHover { hovered = $0 }
            .help(help)
        }
    }

    private struct MoreMenuTile<MenuContent: View>: View {
        var size: CGFloat
        @ViewBuilder var content: () -> MenuContent

        @State private var hovered = false

        var body: some View {
            let style = IconTone.neutral.colors(hovered: hovered)
            let radius: CGFloat = size >= 25 ? 6.5 : 6
            ZStack {
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .fill(style.bg)
                Menu {
                    content()
                } label: {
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
        }
    }

    @ViewBuilder
    private var cardBackground: some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        if profile.active {
            shape
                .fill(accent.opacity(isHovered ? 0.13 : 0.09))
                .overlay(shape.strokeBorder(accent.opacity(isHovered ? 0.56 : 0.42), lineWidth: 1.1))
        } else if isSelected {
            shape
                .fill(Color.primary.opacity(isHovered ? 0.085 : 0.06))
                .overlay(shape.strokeBorder(Color.primary.opacity(isHovered ? 0.22 : 0.16), lineWidth: 0.75))
        } else {
            shape
                .fill(Color(nsColor: .controlBackgroundColor).opacity(0.45))
                .overlay(
                    shape.fill(isHovered ? Color.white.opacity(colorScheme == .dark ? 0.055 : 0.42) : Color.clear)
                )
                .overlay(shape.strokeBorder(Color.primary.opacity(isHovered ? 0.14 : 0.07), lineWidth: 0.75))
        }
    }

    @ViewBuilder
    private var contextMenuItems: some View {
        if !profile.isExpired {
            Button("Switch Active") { Task { await store.use(provider, profile) } }
            if provider == "claude" {
                Button("Switch CLI Only") { Task { await store.use(provider, profile, flags: ["--cli"]) } }
            }
            if desktopInstalled {
                if provider == "claude" && profile.desktop != nil {
                    Button(profile.desktopRunning == true ? "Focus Window" : "Open in Own Window") {
                        Task { await store.focusOrOpen(provider, profile) }
                    }
                    if profile.desktop != "main" {
                        Button("Set as Main Window") { Task { await store.makeClaudeMain(profile) } }
                    }
                } else if provider == "codex" && !profile.active {
                    Button(profile.desktopRunning == true ? "Focus Window" : "Open in Own Window") {
                        Task { await store.focusOrOpen(provider, profile) }
                    }
                }
                if profile.desktopRunning == true {
                    Button("Close Window") { Task { await store.closeWindow(provider, profile) } }
                }
            }
            if provider != "antigravity" {
                Button("Open Isolated Terminal") { store.openTerminalSession(provider, profile) }
            }
            Divider()
            Menu(profile.isPaused ? "Pause (Active)" : "Pause Account") {
                if profile.isPaused {
                    Button("Resume Now") { Task { await store.setCooldown(provider, profile.id, value: "clear") } }
                    Divider()
                }
                Button("1 hour") { Task { await store.setCooldown(provider, profile.id, value: "1h") } }
                Button("3 hours") { Task { await store.setCooldown(provider, profile.id, value: "3h") } }
                Button("5 hours") { Task { await store.setCooldown(provider, profile.id, value: "5h") } }
                Button("Until next reset") { Task { await store.setCooldown(provider, profile.id, value: "reset") } }
            }
        }
        Button(profile.isPinned ? "Unpin" : "Pin to Top") {
            Task { await store.editAccount(provider, profile.id, pin: !profile.isPinned) }
        }
        Button("Details & Edit…", action: onInspect)
        Divider()
        Button("Renew Sign-In…") { store.startRenewAccount(provider, profile) }
        if provider == "claude" && desktopInstalled {
            Button(profile.desktop == nil ? "Sign In to Claude Desktop…" : "Renew Claude Desktop Sign-In…") {
                store.startClaudeDesktopSignin(forProfile: profile)
            }
        }
        Button("Copy Account ID") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString("\(provider):\(profile.id)", forType: .string)
        }
        Divider()
        Button("Remove Account", role: .destructive) {
            Task { await store.removeAccount(provider, profile) }
        }
    }
}
