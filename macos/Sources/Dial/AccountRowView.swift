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

    @State private var hover = false

    private var accent: Color { Theme.accent(provider) }
    private var busy: Bool { store.busyRef == "\(provider):\(profile.id)" }
    private var showActions: Bool { hover || isSelected }

    var body: some View {
        Group {
            if compact { compactBody } else { comfortableBody }
        }
        .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .onHover { hover = $0 }
        .contextMenu { contextMenuItems }
        .opacity(profile.isPaused && !profile.active ? 0.68 : 1.0)
    }

    // MARK: Comfortable Card (Default)

    private var comfortableBody: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                indicator
                    .padding(.top, 2)

                VStack(alignment: .leading, spacing: 2.5) {
                    HStack(spacing: 5) {
                        if let dot = Theme.customDot(profile.color) {
                            Circle().fill(dot).frame(width: 7, height: 7)
                        }
                        Text(profile.label)
                            .font(.system(size: 13.5, weight: profile.active ? .semibold : .medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        if profile.isPinned {
                            Image(systemName: "pin.fill")
                                .font(.system(size: 9))
                                .foregroundStyle(.secondary)
                        }
                    }

                    if !profile.subtitle.isEmpty {
                        Text(profile.subtitle)
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }

                    if let note = profile.note, !note.isEmpty {
                        Text(note)
                            .font(.system(size: 11))
                            .foregroundStyle(.tertiary)
                            .lineLimit(1)
                    }
                }

                Spacer(minLength: 6)

                if busy {
                    ProgressView().controlSize(.small)
                } else {
                    trailingPrimaryBadge
                }
            }

            // Explicit status pills (never disappear on hover)
            let pills = statusPills
            if !pills.isEmpty {
                HStack(spacing: 5) {
                    ForEach(Array(pills.enumerated()), id: \.offset) { _, pill in pill }
                }
                .padding(.leading, 26)
            }

            // Usage meters or honest health note
            usageSection
                .padding(.leading, 26)

            // Predictable, spacious native macOS buttons (no tiny jumping icons)
            if showActions && !busy {
                actionRow
                    .padding(.leading, 26)
                    .padding(.top, 1)
            }
        }
        .padding(.horizontal, 11)
        .padding(.vertical, 10)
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
        HStack(spacing: 9) {
            indicator
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 4) {
                    if let dot = Theme.customDot(profile.color) {
                        Circle().fill(dot).frame(width: 6, height: 6)
                    }
                    Text(profile.label)
                        .font(.system(size: 12.5, weight: profile.active ? .semibold : .regular))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if profile.isPinned {
                        Image(systemName: "pin.fill").font(.system(size: 8.5)).foregroundStyle(.tertiary)
                    }
                }
                if let plan = profile.plan, !plan.isEmpty {
                    Text(plan)
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 4)

            if busy {
                ProgressView().controlSize(.small)
            } else if profile.isExpired {
                Button("Sign In") { store.startRenewAccount(provider, profile) }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .tint(.orange)
            } else if showActions && !profile.active {
                Button("Switch") { Task { await store.use(provider, profile) } }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .tint(accent)
            } else {
                HStack(spacing: 5) {
                    if desktopInstalled && (profile.desktop == "main" || profile.desktop == "window") {
                        Image(systemName: profile.desktop == "window" ? "macwindow.on.rectangle" : "macwindow")
                            .font(.system(size: 10.5))
                            .foregroundStyle(profile.desktopRunning == true ? accent : Color.secondary)
                            .help(profile.desktopRunning == true ? "Window open" : "Main window account")
                    }
                    if profile.isPaused, let u = profile.cooldownUntil {
                        StatusPill(text: "Paused \(Fmt.untilShort(u))", tint: .orange)
                    } else if let ws = profile.usage?.windows, !ws.isEmpty {
                        CompactUsagePills(provider: provider, windows: ws)
                    }
                    if profile.active {
                        StatusPill(text: "Active", tint: accent, filled: true)
                    }
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(cardBackground)
        .onTapGesture {
            if profile.isExpired {
                store.startRenewAccount(provider, profile)
            } else if !profile.active {
                Task { await store.use(provider, profile) }
            }
        }
    }

    // MARK: Subviews

    private var indicator: some View {
        ZStack {
            if profile.active {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 16))
                    .foregroundStyle(accent)
            } else if profile.isExpired {
                Image(systemName: "exclamationmark.circle.fill")
                    .font(.system(size: 16))
                    .foregroundStyle(.orange)
            } else if profile.isPaused {
                Image(systemName: "pause.circle.fill")
                    .font(.system(size: 16))
                    .foregroundStyle(.secondary)
            } else {
                Circle()
                    .strokeBorder(Color.secondary.opacity(0.35), lineWidth: 1.5)
                    .frame(width: 15, height: 15)
            }
        }
        .frame(width: 16, height: 16)
    }

    @ViewBuilder
    private var trailingPrimaryBadge: some View {
        if profile.active {
            StatusPill(text: "Active", symbol: "checkmark", tint: accent, filled: true)
        } else if profile.isExpired {
            if let pa = profile.pruneAt {
                StatusPill(text: "Removes in \(Fmt.untilShort(pa))", symbol: "clock", tint: .red)
            } else {
                StatusPill(text: "Expired", symbol: "exclamationmark.triangle.fill", tint: .orange)
            }
        } else if profile.isPaused, let until = profile.cooldownUntil {
            StatusPill(text: "Paused \(Fmt.untilShort(until))", symbol: "pause.fill", tint: .orange)
        } else if let peak = profile.maxUsed {
            let rem = max(0, 100 - Int(peak.rounded()))
            Text("\(rem)% left")
                .font(.system(size: 11, weight: .medium).monospacedDigit())
                .foregroundStyle(peak >= 90 ? .red : (peak >= 75 ? .orange : .secondary))
        }
    }

    private var statusPills: [StatusPill] {
        var out: [StatusPill] = []
        if profile.active {
            out.append(StatusPill(text: "CLI", symbol: "terminal", tint: accent))
        }
        if desktopInstalled {
            switch profile.desktop {
            case "main":
                out.append(StatusPill(
                    text: provider == "claude" ? "Main window" : "Desktop app",
                    symbol: "macwindow",
                    tint: profile.desktopRunning == true ? .green : .secondary
                ))
            case "window":
                out.append(StatusPill(text: "Window open", symbol: "macwindow.on.rectangle", tint: .green))
            case "saved":
                out.append(StatusPill(text: "Desktop saved", symbol: "macwindow", tint: .secondary))
            default:
                break
            }
        }
        if profile.authState == "error", let err = profile.authError, !err.isEmpty {
            out.append(StatusPill(text: err.lowercased().contains("rate limit") ? "Rate limited" : "Check failed", symbol: "wifi.exclamationmark", tint: .orange))
        }
        return out
    }

    @ViewBuilder
    private var usageSection: some View {
        if profile.isExpired {
            Text(profile.authError ?? "Session expired — sign in again to keep using this account.")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .lineLimit(2)
        } else if let u = profile.usage {
            VStack(alignment: .leading, spacing: 4) {
                if u.windows.isEmpty, let err = u.error, !err.isEmpty {
                    Text(err)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                } else {
                    ForEach(u.windows) { w in
                        UsageMeterRow(provider: provider, window: w)
                    }
                }
                if let extras = u.extra, !extras.isEmpty {
                    Text(extras.map { "\($0.label): \($0.value)" }.joined(separator: " · "))
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                }
            }
        } else {
            Text("Usage will refresh shortly…")
                .font(.system(size: 11))
                .foregroundStyle(.tertiary)
        }
    }

    private var actionRow: some View {
        HStack(spacing: 6) {
            if profile.isExpired {
                Button("Sign In Again") { store.startRenewAccount(provider, profile) }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .tint(.orange)
                Button("Remove", role: .destructive) { Task { await store.removeAccount(provider, profile) } }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            } else {
                if !profile.active {
                    Button("Switch") { Task { await store.use(provider, profile) } }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        .tint(accent)
                }
                if desktopInstalled {
                    if provider == "claude" && profile.desktop == nil {
                        Button("Sign In App") { store.startClaudeDesktopSignin(forProfile: profile) }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                    } else if provider == "claude" || provider == "codex" || profile.active {
                        let running = profile.desktopRunning == true
                        Button(running ? "Focus" : "Open Window") {
                            Task { await store.focusOrOpen(provider, profile) }
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
                if provider != "antigravity" {
                    Button("Terminal") { store.openTerminalSession(provider, profile) }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                }
                Spacer(minLength: 0)
                Menu {
                    contextMenuItems
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 24, height: 20)
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
                .help("More actions")
            }
        }
    }

    private var cardBackground: some View {
        let fill: Color
        let stroke: Color
        if profile.active {
            fill = accent.opacity(hover ? 0.14 : 0.09)
            stroke = accent.opacity(0.45)
        } else if isSelected || hover {
            fill = Color.primary.opacity(0.055)
            stroke = Color.primary.opacity(0.14)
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
