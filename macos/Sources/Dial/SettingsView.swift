import AppKit
import SwiftUI

struct SettingsView: View {
    @ObservedObject var store: Store

    private var cfg: DialConfig {
        store.status?.config ?? DialConfig(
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

    var body: some View {
        Form {
            Section("General") {
                Toggle("Launch Dial at login", isOn: Binding(
                    get: { LoginItem.enabled },
                    set: { LoginItem.set($0) }
                ))
                LabeledContent("Global shortcut") {
                    Text("⌥ ⌘ D")
                        .font(.system(size: 12, weight: .medium, design: .rounded))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(RoundedRectangle(cornerRadius: 5).fill(Color.primary.opacity(0.08)))
                }
                Picker("Menu bar display", selection: Binding(
                    get: { store.barReadout },
                    set: { store.barReadout = $0 }
                )) {
                    ForEach(BarReadout.allCases) { Text($0.label).tag($0) }
                }
                Toggle("Compact account rows by default", isOn: store.$compactMode)
                Picker("Preferred terminal", selection: configBinding("preferred_terminal", get: cfg.preferredTerminal ?? "Terminal")) {
                    ForEach(TerminalLauncher.options, id: \.id) { opt in
                        Text(opt.name).tag(opt.id)
                    }
                }
            }

            Section("Switching & Desktop Apps") {
                Picker("When clicking a Claude account", selection: configBinding("claude_click_action", get: cfg.claudeClickAction ?? "cli_and_focus")) {
                    Text("Switch CLI & focus window if open").tag("cli_and_focus")
                    Text("Switch CLI & open/focus window").tag("cli_and_show")
                    Text("Switch CLI only").tag("cli_only")
                }
                Toggle("Restart Codex / ChatGPT app after switching", isOn: boolBinding("restart_apps", get: cfg.restartApps))
                Toggle("Auto-reload Antigravity.app after switching", isOn: boolBinding("auto_reload_antigravity", get: cfg.autoReloadAntigravity))
                Text("When off, Dial shows a Reload button so switching never interrupts an active Antigravity conversation.")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Toggle("Auto-import logins created outside Dial", isOn: boolBinding("auto_import_external", get: cfg.autoImportExternal))
            }

            Section("Keep-Alive & Auto-Cleanup") {
                Picker("Refresh usage every", selection: Binding(
                    get: { store.refreshMinutes },
                    set: { store.refreshMinutes = $0; store.schedule() }
                )) {
                    ForEach([2, 5, 10, 15, 30], id: \.self) { Text("\($0) minutes").tag($0) }
                }
                Toggle("Keep idle logins refreshed in background", isOn: boolBinding("refresh_inactive", get: cfg.refreshInactive))
                Picker("Keep-alive interval", selection: intBinding("keepalive_hours", get: cfg.keepaliveHours)) {
                    ForEach([1, 2, 3, 6, 12], id: \.self) { Text("Every \($0) hour\($0 == 1 ? "" : "s")").tag($0) }
                }
                .disabled(!cfg.refreshInactive)
                Picker("Remove expired accounts after", selection: intBinding("prune_expired_days", get: cfg.pruneExpiredDays)) {
                    Text("Never").tag(0)
                    Text("3 days").tag(3)
                    Text("5 days (default)").tag(5)
                    Text("7 days").tag(7)
                    Text("14 days").tag(14)
                    Text("30 days").tag(30)
                }
                Text("Only removes accounts whose session is confirmed expired and not signed back in within the grace period. Active accounts are never removed.")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }

            Section("Storage & About") {
                LabeledContent("Vault folder") {
                    HStack(spacing: 8) {
                        Text("~/.dial").font(.system(size: 12, design: .monospaced)).foregroundStyle(.secondary)
                        Button("Reveal in Finder") {
                            NSWorkspace.shared.open(URL(fileURLWithPath: NSHomeDirectory() + "/.dial"))
                        }
                        .controlSize(.small)
                    }
                }
                LabeledContent("Version") {
                    Text(store.status?.version ?? "1.0.0")
                        .font(.system(size: 12).monospacedDigit())
                        .foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
        .navigationTitle("Settings")
    }

    private func boolBinding(_ key: String, get: Bool) -> Binding<Bool> {
        Binding(
            get: { get },
            set: { val in Task { await store.updateConfig(key, value: val ? "true" : "false") } }
        )
    }

    private func intBinding(_ key: String, get: Int) -> Binding<Int> {
        Binding(
            get: { get },
            set: { val in Task { await store.updateConfig(key, value: String(val)) } }
        )
    }

    private func configBinding(_ key: String, get: String) -> Binding<String> {
        Binding(
            get: { get },
            set: { val in Task { await store.updateConfig(key, value: val) } }
        )
    }
}
