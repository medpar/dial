import AppKit
import SwiftUI

/// Standard macOS settings window with toolbar tabs that resizes to each pane.
@MainActor
final class SettingsWindowController: NSWindowController, NSWindowDelegate {
    private let store: Store

    init(store: Store) {
        self.store = store
        let tabs = SettingsTabController()
        tabs.tabStyle = .toolbar
        tabs.transitionOptions = [.crossfade]
        tabs.addTabViewItem(Self.tab("General", "gearshape", GeneralPane(store: store)))
        tabs.addTabViewItem(Self.tab("Switching", "arrow.left.arrow.right", SwitchingPane(store: store)))
        tabs.addTabViewItem(Self.tab("Maintenance", "clock.arrow.circlepath", MaintenancePane(store: store)))

        let window = NSWindow(contentViewController: tabs)
        window.styleMask = [.titled, .closable]
        window.toolbarStyle = .preference
        window.isReleasedWhenClosed = false
        super.init(window: window)
        window.delegate = self
        window.center()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    private static func tab<V: View>(_ title: String, _ symbol: String, _ view: V) -> NSTabViewItem {
        let host = NSHostingController(rootView: view)
        host.sizingOptions = [.preferredContentSize]
        host.title = title
        let item = NSTabViewItem(viewController: host)
        item.label = title
        item.image = NSImage(systemSymbolName: symbol, accessibilityDescription: title)
        return item
    }

    func show() {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        window?.makeKeyAndOrderFront(nil)
    }

    var onClose: (() -> Void)?

    func windowWillClose(_ notification: Notification) {
        onClose?()
    }
}

/// Resizes the window to the selected pane, keeping its top edge in place.
private final class SettingsTabController: NSTabViewController {
    override func tabView(_ tabView: NSTabView, didSelect item: NSTabViewItem?) {
        super.tabView(tabView, didSelect: item)
        guard let window = view.window, let vc = item?.viewController else { return }
        window.title = item?.label ?? "Settings"
        let size = vc.preferredContentSize
        guard size.width > 0, size.height > 0 else { return }
        let content = window.frameRect(forContentRect: NSRect(origin: .zero, size: size))
        var frame = window.frame
        frame.origin.y += frame.height - content.height
        frame.size = content.size
        window.setFrame(frame, display: true, animate: window.isVisible)
    }
}

// MARK: Panes

private extension Store {
    var config: DialConfig {
        status?.config ?? DialConfig(
            switchDesktop: true,
            restartApps: true,
            autoReloadAntigravity: false,
            claudeClickAction: "cli_and_focus",
            usageTTLSeconds: 180,
            refreshInactive: true,
            keepaliveHours: 3,
            pruneExpiredDays: 5,
            preferredTerminal: "Terminal",
            autoImportExternal: true
        )
    }

    func setting(_ key: String, _ get: Bool) -> Binding<Bool> {
        Binding(get: { get }, set: { v in Task { await self.updateConfig(key, value: v ? "true" : "false") } })
    }

    func setting(_ key: String, _ get: Int) -> Binding<Int> {
        Binding(get: { get }, set: { v in Task { await self.updateConfig(key, value: String(v)) } })
    }

    func setting(_ key: String, _ get: String) -> Binding<String> {
        Binding(get: { get }, set: { v in Task { await self.updateConfig(key, value: v) } })
    }
}

private struct GeneralPane: View {
    @ObservedObject var store: Store
    @State private var launchAtLogin = LoginItem.enabled

    var body: some View {
        Form {
            Section {
                Toggle("Open Dial at login", isOn: $launchAtLogin)
                    .onChange(of: launchAtLogin) { _, on in LoginItem.set(on) }
                LabeledContent("Show the popover") {
                    Text("⌥⌘D").monospacedDigit().foregroundStyle(.secondary)
                }
            }
            Section {
                Picker("Menu bar shows", selection: Binding(
                    get: { store.barReadout },
                    set: { store.barReadout = $0 }
                )) {
                    Text("Dial only").tag(BarReadout.none)
                    Text("Highest usage").tag(BarReadout.peak)
                    Text("Usage per provider").tag(BarReadout.all)
                    Text("Account in use").tag(BarReadout.activeName)
                }
                Picker("Terminal", selection: store.setting("preferred_terminal", store.config.preferredTerminal ?? "Terminal")) {
                    ForEach(TerminalLauncher.options, id: \.id) { Text($0.name).tag($0.id) }
                }
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
        .frame(width: 460, height: 268)
    }
}

private struct SwitchingPane: View {
    @ObservedObject var store: Store

    var body: some View {
        let cfg = store.config
        Form {
            Section {
                Picker("Clicking a Claude account", selection: store.setting("claude_click_action", cfg.claudeClickAction ?? "cli_and_focus")) {
                    Text("Shows its window if open").tag("cli_and_focus")
                    Text("Opens its window").tag("cli_and_show")
                    Text("Switches Claude Code only").tag("cli_only")
                }
                Toggle("Restart Codex after switching", isOn: store.setting("restart_apps", cfg.restartApps))
            }
            Section {
                Toggle("Reload Antigravity after switching", isOn: store.setting("auto_reload_antigravity", cfg.autoReloadAntigravity))
            } footer: {
                Text("When off, Dial asks first so a running conversation isn't cut short.")
                    .font(TypeScale.small)
                    .foregroundStyle(.secondary)
            }
            Section {
                Toggle("Save logins made outside Dial", isOn: store.setting("auto_import_external", cfg.autoImportExternal))
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
        .frame(width: 460, height: 300)
    }
}

private struct MaintenancePane: View {
    @ObservedObject var store: Store

    var body: some View {
        let cfg = store.config
        Form {
            Section {
                Picker("Update usage every", selection: Binding(
                    get: { store.refreshMinutes },
                    set: { store.refreshMinutes = $0; store.schedule() }
                )) {
                    ForEach([2, 5, 10, 15, 30], id: \.self) { Text("\($0) minutes").tag($0) }
                }
                Toggle("Keep unused logins signed in", isOn: store.setting("refresh_inactive", cfg.refreshInactive))
                Picker("Check logins every", selection: store.setting("keepalive_hours", cfg.keepaliveHours)) {
                    ForEach([1, 2, 3, 6, 12], id: \.self) { Text("\($0) hour\($0 == 1 ? "" : "s")").tag($0) }
                }
                .disabled(!cfg.refreshInactive)
            }
            Section {
                Picker("Remove expired accounts", selection: store.setting("prune_expired_days", cfg.pruneExpiredDays)) {
                    Text("Never").tag(0)
                    ForEach([3, 5, 7, 14, 30], id: \.self) { Text("After \($0) days").tag($0) }
                }
            } footer: {
                Text("Only logins that stay expired are removed. The account in use never is.")
                    .font(TypeScale.small)
                    .foregroundStyle(.secondary)
            }
            Section {
                LabeledContent("Data folder") {
                    Button("Show in Finder") {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: NSHomeDirectory() + "/.dial")])
                    }
                }
                LabeledContent("Version") {
                    Text(store.status?.version ?? "–").monospacedDigit().foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
        .frame(width: 460, height: 380)
    }
}
