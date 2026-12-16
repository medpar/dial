import AppKit
import SwiftUI

struct AccountRowView: View {
    @ObservedObject var store: Store
    var provider: String
    var profile: ProfileStatus
    var desktopInstalled: Bool
    var compact: Bool
    var isSelected: Bool
    var onInspect: () -> Void

    private var accent: Color { Theme.accent(provider) }
    private var busy: Bool { store.busyRef == "\(provider):\(profile.id)" }

    private enum IconTone {
        case neutral
        case tinted(Color)
    }

    var body: some View {
        Group {
            if compact { compactBody } else { comfortableBody }
        }
        .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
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
        let size: CGFloat = isCompact ? 22 : 24
        if busy {
            ProgressView()
                .controlSize(isCompact ? .mini : .small)
                .frame(width: size, height: size)
        } else if profile.isExpired {
            HStack(spacing: 3) {
                iconButton("arrow.clockwise", tone: .tinted(.orange), size: size, help: "Sign in again") {
                    store.startRenewAccount(provider, profile)
                }
                iconButton("trash", tone: .neutral, size: size, help: "Remove account") {
                    Task { await store.removeAccount(provider, profile) }
                }
                moreMenuButton(size: size)
            }
        } else {
            HStack(spacing: 3) {
                if !profile.active {
                    iconButton("arrow.left.arrow.right", tone: .tinted(accent), size: size, help: "Switch to \(profile.label)") {
                        Task { await store.use(provider, profile) }
                    }
                }
                if desktopInstalled {
                    if provider == "claude" && profile.desktop == nil {
                        iconButton("person.badge.plus", tone: .neutral, size: size, help: "Sign in to Claude Desktop") {
                            store.startClaudeDesktopSignin(forProfile: profile)
                        }
                    } else if provider == "claude" || provider == "codex" || profile.active {
                        let running = profile.desktopRunning == true
                        iconButton(
                            running ? "macwindow" : "macwindow.badge.plus",
                            tone: running ? .tinted(accent) : .neutral,
                            size: size,
                            help: running ? "Focus window" : "Open window"
                        ) {
                            Task { await store.focusOrOpen(provider, profile) }
                        }
                    }
                }
                if !isCompact && provider != "antigravity" {
                    iconButton("terminal", tone: .neutral, size: size, help: "Open isolated terminal") {
                        store.openTerminalSession(provider, profile)
                    }
                }
                moreMenuButton(size: size)
            }
        }
    }

    private func iconButton(
        _ symbol: String,
        tone: IconTone,
        size: CGFloat,
        help: String,
        action: @escaping () -> Void
    ) -> some View {
        let fg: Color
        let bg: Color
        switch tone {
        case .neutral:
            fg = Color.primary.opacity(0.68)
            bg = Color.primary.opacity(0.055)
        case .tinted(let c):
            fg = c
            bg = c.opacity(0.14)
        }
        return Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: size >= 24 ? 11.5 : 10.5, weight: .medium))
                .foregroundStyle(fg)
                .frame(width: size, height: size)
                .background(
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .fill(bg)
                )
                .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain)
        .help(help)
    }

    private var compactActionWidth: CGFloat {
        // Reserve room for up to 3 compact icon tiles (e.g. Switch/Desktop/More or Renew/Trash/More)
        // so usage pills stay vertically aligned across every row.
        3 * 22 + 2 * 3
    }

    private func moreMenuButton(size: CGFloat) -> some View {
        ZStack {
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(Color.primary.opacity(0.055))
            Menu {
                contextMenuItems
            } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: size >= 24 ? 11 : 10, weight: .semibold))
                    .foregroundStyle(Color.primary.opacity(0.68))
                    .frame(width: size, height: size)
                    .contentShape(Rectangle())
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .frame(width: size, height: size)
        }
        .frame(width: size, height: size)
        .help("More actions")
    }

    private var cardBackground: some View {
        let fill: Color
        let stroke: Color
        if profile.active {
            fill = accent.opacity(0.09)
            stroke = accent.opacity(0.42)
        } else if isSelected {
            fill = Color.primary.opacity(0.06)
            stroke = Color.primary.opacity(0.16)
        } else {
            fill = Color(nsColor: .controlBackgroundColor).opacity(0.45)
            stroke = Color.primary.opacity(0.07)
        }
        return RoundedRectangle(cornerRadius: 10, style: .continuous)
            .fill(fill)
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(stroke, lineWidth: profile.active ? 1.1 : 0.75)
            )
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
