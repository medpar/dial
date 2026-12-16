import SwiftUI

struct ManagerWindowView: View {
    @ObservedObject var store: Store
    @State private var showAddSheetFor: ProviderKind?

    var body: some View {
        NavigationSplitView {
            List(selection: Binding(
                get: { Optional(store.managerSection) },
                set: { if let v = $0 { store.managerSection = v } }
            )) {
                Section("Accounts") {
                    ForEach(ProviderKind.allCases) { kind in
                        let ps = store.status?.provider(kind.rawValue)
                        NavigationLink(value: ManagerSection.provider(kind)) {
                            HStack(spacing: 8) {
                                Image(systemName: kind.symbol)
                                    .foregroundStyle(kind.accent)
                                    .frame(width: 16)
                                Text(kind.title)
                                Spacer()
                                if let exp = ps?.expiredCount, exp > 0 {
                                    Circle().fill(.orange).frame(width: 6, height: 6)
                                }
                                if let count = ps?.profiles.count, count > 0 {
                                    Text("\(count)")
                                        .font(.system(size: 11, weight: .medium).monospacedDigit())
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                }

                Section("Workspace") {
                    NavigationLink(value: ManagerSection.windows) {
                        Label("Desktop Windows", systemImage: "macwindow.on.rectangle")
                    }
                    NavigationLink(value: ManagerSection.remotes) {
                        HStack {
                            Label("Remotes (VPS)", systemImage: "server.rack")
                            Spacer()
                            if store.status?.hasRemoteIssue == true {
                                Circle().fill(.orange).frame(width: 6, height: 6)
                            }
                            let n = store.status?.remotes?.count ?? 0
                            if n > 0 {
                                Text("\(n)")
                                    .font(.system(size: 11, weight: .medium).monospacedDigit())
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }

                Section("System") {
                    NavigationLink(value: ManagerSection.health) {
                        HStack {
                            Label("Health & Activity", systemImage: "heart.text.square")
                            Spacer()
                            let exp = store.status?.expiredProfiles.count ?? 0
                            if exp > 0 {
                                Text("\(exp)")
                                    .font(.system(size: 10.5, weight: .semibold).monospacedDigit())
                                    .foregroundStyle(.orange)
                            }
                        }
                    }
                    NavigationLink(value: ManagerSection.settings) {
                        Label("Settings", systemImage: "gearshape")
                    }
                }
            }
            .listStyle(.sidebar)
            .navigationSplitViewColumnWidth(min: 180, ideal: 200, max: 230)
        } detail: {
            Group {
                switch store.managerSection {
                case .provider(let kind):
                    AccountsDetailView(store: store, kind: kind, onRequestAdd: { showAddSheetFor = kind })
                case .windows:
                    WindowsView(store: store)
                case .remotes:
                    RemotesView(store: store)
                case .health:
                    HealthView(store: store)
                case .settings:
                    SettingsView(store: store)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay(alignment: .bottom) {
                if let t = store.toast {
                    HStack(spacing: 8) {
                        Image(systemName: t.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                            .foregroundStyle(t.ok ? .green : .orange)
                        Text(t.text).font(.system(size: 12.5))
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(.regularMaterial, in: Capsule())
                    .overlay(Capsule().strokeBorder(Color.primary.opacity(0.1), lineWidth: 0.75))
                    .shadow(color: .black.opacity(0.12), radius: 8, y: 3)
                    .padding(.bottom, 16)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
            .animation(.snappy(duration: 0.2), value: store.toast)
        }
        .sheet(item: $store.activeTask) { task in
            StreamTaskSheet(task: task) {
                store.activeTask = nil
            }
            .interactiveDismissDisabled(task.running)
        }
        .sheet(item: $showAddSheetFor) { kind in
            AddAccountSheet(kind: kind, claudeDesktopInstalled: store.status?.desktop.claude.installed ?? false) { label, device, noBrowser in
                showAddSheetFor = nil
                store.startAddAccount(kind, label: label, device: device, noBrowser: noBrowser)
            } onClaudeDesktop: {
                showAddSheetFor = nil
                store.startClaudeDesktopSignin()
            }
        }
        .task {
            if store.status == nil { await store.load(refresh: true) }
        }
    }
}

struct AddAccountSheet: View {
    var kind: ProviderKind
    var claudeDesktopInstalled: Bool
    var onStart: (String, Bool, Bool) -> Void
    var onClaudeDesktop: () -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var label = ""
    @State private var useDeviceAuth = false
    @State private var noBrowser = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                Image(systemName: kind.symbol)
                    .font(.system(size: 20))
                    .foregroundStyle(kind.accent)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Add \(kind.title) Account")
                        .font(.system(size: 15, weight: .semibold))
                    Text("Your current active session stays untouched.")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                }
            }

            Form {
                TextField("Display label (optional)", text: $label, prompt: Text("e.g. Work, Personal, Team 2"))
                if kind == .codex {
                    Toggle("Use device code flow (for picking another browser)", isOn: $useDeviceAuth)
                }
                if kind == .antigravity {
                    Toggle("Paste code manually (--no-browser)", isOn: $noBrowser)
                }
            }
            .formStyle(.grouped)
            .scrollDisabled(true)
            .frame(height: (kind == .codex || kind == .antigravity) ? 102 : 64)

            if kind == .claude && claudeDesktopInstalled {
                HStack {
                    Text("Need a side-by-side Claude Desktop window too?")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Sign In Desktop…", action: onClaudeDesktop)
                        .buttonStyle(.link)
                        .font(.system(size: 11.5))
                }
            }

            Text("Tip: Your browser signs in with whichever Google / Anthropic / OpenAI account is active there — switch it first if needed, or copy the link into a private window.")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.escape, modifiers: [])
                Button(noBrowser ? "Continue & Paste Code" : "Continue in Browser") {
                    onStart(label.trimmingCharacters(in: .whitespaces), useDeviceAuth, noBrowser)
                }
                .buttonStyle(.borderedProminent)
                .tint(kind.accent)
                .keyboardShortcut(.return, modifiers: [])
            }
        }
        .padding(20)
        .frame(width: 440)
    }
}
