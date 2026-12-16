import AppKit
import SwiftUI

/// One desktop-window action for an account, when its app can show it.
struct WindowAction {
    let title: String
    let symbol: String
    let run: () -> Void
}

@MainActor
extension Store {
    func windowAction(_ kind: ProviderKind, _ p: ProfileStatus) -> WindowAction? {
        guard let desk = status?.desktop(kind), desk.installed, !p.isExpired else { return nil }
        switch kind {
        case .claude where p.desktop == nil, .antigravity:
            return nil
        default:
            let running = p.desktopRunning == true
            return WindowAction(
                title: running ? "Show \(kind.appName) Window" : "Open in \(kind.appName)",
                symbol: running ? "macwindow" : "macwindow.badge.plus"
            ) { [weak self] in
                Task { await self?.focusOrOpen(kind.rawValue, p) }
            }
        }
    }

    func confirmRemove(_ kind: ProviderKind, _ p: ProfileStatus) {
        guard Confirm.removeAccount(p, kind: kind) else { return }
        Task { await removeAccount(kind.rawValue, p) }
    }
}

/// Every action for an account. Used for context menus and "more" menus in both
/// the menu bar popover and the Dial window, so they always match.
struct AccountMenu: View {
    let store: Store
    let kind: ProviderKind
    let profile: ProfileStatus
    var showDetails: (() -> Void)? = nil
    var editLabel: (() -> Void)? = nil

    private var provider: String { kind.rawValue }
    private var desk: DesktopStatus? { store.status?.desktop(kind) }

    var body: some View {
        if !profile.isExpired {
            if !profile.active {
                Button("Use Account") { Task { await store.use(provider, profile) } }
                if kind == .claude {
                    Button("Use for Claude Code Only") { Task { await store.use(provider, profile, flags: ["--cli"]) } }
                }
            }
            desktopItems
            if kind != .antigravity {
                Button("Open in Terminal") { store.openTerminalSession(provider, profile) }
            }
            Divider()
            pauseMenu
        }
        if let editLabel {
            Button("Edit Label…", action: editLabel)
        }
        Button(profile.isPinned ? "Unpin" : "Pin to Top") {
            Task { await store.editAccount(provider, profile.id, pin: !profile.isPinned) }
        }
        if let showDetails {
            Button("Show Details", action: showDetails)
        }
        Divider()
        Button("Renew Sign-In…") { store.startRenewAccount(provider, profile) }
        if kind == .claude, desk?.installed == true {
            Button(profile.desktop == nil ? "Sign In to Claude App…" : "Renew Claude App Sign-In…") {
                store.startClaudeDesktopSignin(forProfile: profile)
            }
        }
        Button("Copy Account ID") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString("\(provider):\(profile.id)", forType: .string)
        }
        Divider()
        Button("Remove Account…", role: .destructive) { store.confirmRemove(kind, profile) }
    }

    @ViewBuilder
    private var desktopItems: some View {
        if let action = store.windowAction(kind, profile) {
            Button(action.title, action: action.run)
        }
        if kind == .claude, desk?.installed == true, profile.desktop != nil, profile.desktop != "main" {
            Button("Make Main Claude Window") { Task { await store.makeClaudeMain(profile) } }
        }
        if kind != .antigravity, profile.desktopRunning == true {
            Button("Close \(kind.appName) Window") { Task { await store.closeWindow(provider, profile) } }
        }
        if kind == .antigravity, profile.active, desk?.running == true {
            Button("Reload Antigravity") { Task { await store.reloadAntigravity() } }
        }
    }

    private var pauseMenu: some View {
        Menu(profile.isPaused ? "Paused" : "Pause") {
            if profile.isPaused {
                Button("Resume") { pause("clear") }
                Divider()
            }
            Button("For 1 Hour") { pause("1h") }
            Button("For 3 Hours") { pause("3h") }
            Button("For 5 Hours") { pause("5h") }
            Button("Until the Limit Resets") { pause("reset") }
        }
    }

    private func pause(_ value: String) {
        Task { await store.setCooldown(provider, profile.id, value: value) }
    }
}
