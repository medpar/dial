import SwiftUI

struct WindowsView: View {
    @ObservedObject var store: Store

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                Text("Run multiple Claude and Codex accounts side by side in separate windows, each with its own isolated data directory.")
                    .font(.system(size: 12.5))
                    .foregroundStyle(.secondary)

                if let st = store.status {
                    // Claude Desktop
                    GroupBox {
                        VStack(alignment: .leading, spacing: 10) {
                            let accounts = st.provider("claude")?.profiles ?? []
                            if !st.desktop.claude.installed {
                                Text("Claude.app is not installed.").foregroundStyle(.secondary)
                            } else if accounts.isEmpty {
                                Text("No Claude accounts saved yet.").foregroundStyle(.secondary)
                            } else {
                                ForEach(accounts) { p in
                                    windowRow(kind: .claude, p: p)
                                    if p.id != accounts.last?.id { Divider() }
                                }
                            }
                        }
                        .padding(6)
                    } label: {
                        HStack {
                            Label("Claude Desktop", systemImage: ProviderKind.claude.symbol)
                                .foregroundStyle(ProviderKind.claude.accent)
                                .font(.system(size: 13, weight: .semibold))
                            Spacer()
                            if st.desktop.claude.installed {
                                Button("Add Desktop Sign-In…") {
                                    store.startClaudeDesktopSignin()
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                        }
                    }

                    // Codex Desktop
                    GroupBox {
                        VStack(alignment: .leading, spacing: 10) {
                            let accounts = st.provider("codex")?.profiles ?? []
                            if !st.desktop.codex.installed {
                                Text("Codex / ChatGPT.app is not installed.").foregroundStyle(.secondary)
                            } else if accounts.isEmpty {
                                Text("No Codex accounts saved yet.").foregroundStyle(.secondary)
                            } else {
                                ForEach(accounts) { p in
                                    windowRow(kind: .codex, p: p)
                                    if p.id != accounts.last?.id { Divider() }
                                }
                            }
                        }
                        .padding(6)
                    } label: {
                        Label("Codex / ChatGPT Desktop", systemImage: ProviderKind.codex.symbol)
                            .foregroundStyle(ProviderKind.codex.accent)
                            .font(.system(size: 13, weight: .semibold))
                    }

                    // Antigravity
                    GroupBox {
                        HStack {
                            let ag = st.desktop.antigravity
                            VStack(alignment: .leading, spacing: 3) {
                                Text(ag.installed ? (ag.running ? "Antigravity.app is running" : "Antigravity.app is closed") : "Antigravity.app is not installed")
                                    .font(.system(size: 13, weight: .medium))
                                Text("Antigravity App, IDE (2.6+) and agy CLI share a single unified Google session. Reload after switching accounts.")
                                    .font(.system(size: 11.5))
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            if ag.running {
                                Button("Reload App & ACP") {
                                    Task { await store.reloadAntigravity(includeCLI: false) }
                                }
                                .buttonStyle(.borderedProminent)
                                .tint(ProviderKind.antigravity.accent)
                            }
                        }
                        .padding(6)
                    } label: {
                        Label("Antigravity", systemImage: ProviderKind.antigravity.symbol)
                            .foregroundStyle(ProviderKind.antigravity.accent)
                            .font(.system(size: 13, weight: .semibold))
                    }
                }
            }
            .padding(20)
        }
        .navigationTitle("Desktop Windows")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button { Task { await store.load(refresh: false) } } label: {
                    Label("Refresh", systemImage: "arrow.clockwise")
                }
            }
        }
    }

    private func windowRow(kind: ProviderKind, p: ProfileStatus) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(p.label).font(.system(size: 13, weight: .medium))
                HStack(spacing: 5) {
                    if p.active { StatusPill(text: "CLI active", tint: kind.accent) }
                    switch p.desktop {
                    case "main":
                        StatusPill(text: p.desktopRunning == true ? "Main window (open)" : "Main window (closed)", tint: p.desktopRunning == true ? .green : .secondary)
                    case "window":
                        StatusPill(text: "Own window (open)", tint: .green)
                    case "saved":
                        StatusPill(text: "Saved sign-in", tint: .secondary)
                    default:
                        StatusPill(text: kind == .claude ? "No desktop sign-in" : "Ready to open", tint: .secondary)
                    }
                }
            }
            Spacer()
            if kind == .claude && p.desktop == nil {
                Button("Sign In…") { store.startClaudeDesktopSignin(forProfile: p) }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            } else {
                Button(p.desktopRunning == true ? "Focus" : "Open Window") {
                    Task { await store.focusOrOpen(kind.rawValue, p) }
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .tint(kind.accent)

                if kind == .claude && p.desktop == "saved" {
                    Button("Set as Main") { Task { await store.makeClaudeMain(p) } }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                }
                if p.desktopRunning == true {
                    Button("Close") { Task { await store.closeWindow(kind.rawValue, p) } }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                }
            }
        }
    }
}
