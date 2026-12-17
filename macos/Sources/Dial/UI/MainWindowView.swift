import SwiftUI

/// The Dial window: every account in the sidebar, grouped by provider, with
/// servers and activity below. Selecting a row shows its details.
struct MainWindowView: View {
    @ObservedObject var store: Store

    @State private var addAccount: ProviderKind?
    @State private var addingServer = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        NavigationSplitView {
            sidebar
                .navigationSplitViewColumnWidth(min: 210, ideal: 230, max: 300)
        } detail: {
            detail
                .frame(minWidth: 460, maxWidth: .infinity, maxHeight: .infinity)
        }
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button {
                    Task { await store.load(refresh: true, force: true) }
                } label: {
                    Label("Refresh Usage", systemImage: "arrow.clockwise")
                }
                .help("Refresh usage")
                .disabled(store.loading)

                Menu {
                    ForEach(store.status?.visibleKinds ?? ProviderKind.allCases) { k in
                        Button("\(k.title) Account…") { addAccount = k }
                    }
                    if store.status?.desktop.claude.installed == true {
                        Button("Claude App Sign-In…") { store.startClaudeDesktopSignin() }
                    }
                    Divider()
                    Button("Server…") { addingServer = true }
                    Divider()
                    Button("Save Current Logins") { Task { await store.importCurrentLogins() } }
                } label: {
                    Label("Add", systemImage: "plus")
                }
                .help("Add an account or server")
            }
        }
        .overlay(alignment: .bottom) { toast }
        .sheet(item: $store.activeTask) { task in
            TaskSheet(task: task) { store.activeTask = nil }
                .interactiveDismissDisabled(task.running)
        }
        .sheet(item: $addAccount) { kind in
            AddAccountSheet(kind: kind) { label, device, manualCode in
                addAccount = nil
                store.startAddAccount(kind, label: label, device: device, noBrowser: manualCode)
            }
        }
        .sheet(isPresented: $addingServer) {
            AddServerSheet(store: store)
        }
        .task {
            if store.status == nil { await store.load(refresh: true) }
        }
    }

    // MARK: Sidebar

    private var selection: Binding<ManagerSection?> {
        Binding(
            get: { resolved(store.managerSection) },
            set: { if let v = $0 { store.managerSection = v } }
        )
    }

    private var sidebar: some View {
        List(selection: selection) {
            if let st = store.status {
                ForEach(st.visibleKinds) { kind in
                    let profiles = st.provider(kind.rawValue)?.profiles ?? []
                    Section(kind.title) {
                        ForEach(profiles) { p in
                            SidebarAccountRow(store: store, kind: kind, profile: p)
                                .tag(ManagerSection.account(provider: kind.rawValue, id: p.id))
                                .contextMenu { AccountMenu(store: store, kind: kind, profile: p) }
                        }
                        if profiles.isEmpty {
                            Button { addAccount = kind } label: {
                                Label("Add Account", systemImage: "plus")
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }

                let servers = st.remotes ?? []
                if !servers.isEmpty {
                    Section("Servers") {
                        ForEach(servers) { r in
                            SidebarServerRow(store: store, remote: r)
                                .tag(ManagerSection.server(r.name))
                        }
                    }
                }

                Section {
                    Label("Tokens & Cost", systemImage: "chart.bar.xaxis")
                        .tag(ManagerSection.tokens)
                    Label("Activity", systemImage: "clock")
                        .tag(ManagerSection.activity)
                }
            }
        }
        .listStyle(.sidebar)
        .onDeleteCommand {
            if case let .account(provider, id)? = resolved(store.managerSection),
               let p = store.status?.provider(provider)?.profiles.first(where: { $0.id == id }) {
                store.confirmRemove(ProviderKind(provider), p)
            }
        }
    }

    /// Turns `.provider` and `.remotes` into a concrete row.
    private func resolved(_ section: ManagerSection) -> ManagerSection? {
        guard let st = store.status else { return nil }
        switch section {
        case .provider(let kind):
            guard let ps = st.provider(kind.rawValue),
                  let p = ps.activeProfile ?? ps.profiles.first else {
                return st.visibleKinds.lazy.compactMap { k -> ManagerSection? in
                    st.provider(k.rawValue)?.profiles.first.map { .account(provider: k.rawValue, id: $0.id) }
                }.first ?? .activity
            }
            return .account(provider: kind.rawValue, id: p.id)
        case .remotes:
            return st.remotes?.first.map { .server($0.name) } ?? .activity
        case .account(let provider, let id):
            if st.provider(provider)?.profiles.contains(where: { $0.id == id }) == true { return section }
            return resolved(.provider(ProviderKind(provider)))
        case .server(let name):
            if st.remotes?.contains(where: { $0.name == name }) == true { return section }
            return .activity
        case .activity, .tokens:
            return section
        }
    }

    // MARK: Detail

    @ViewBuilder
    private var detail: some View {
        switch resolved(store.managerSection) {
        case .account(let provider, let id)?:
            if let p = store.status?.provider(provider)?.profiles.first(where: { $0.id == id }) {
                AccountDetailView(store: store, kind: ProviderKind(provider), profile: p)
                    .id("\(provider):\(id)")
            }
        case .server(let name)?:
            if let r = store.status?.remotes?.first(where: { $0.name == name }) {
                ServerDetailView(store: store, remote: r)
                    .id(name)
            }
        case .activity?:
            ActivityView(store: store)
        case .tokens?:
            TokensView(store: store, tokens: store.tokens)
        default:
            if store.status == nil {
                ProgressView().controlSize(.small)
            } else {
                ContentUnavailableView {
                    Label("No Accounts", systemImage: "person.crop.circle")
                } description: {
                    Text("Add a Claude, Codex or Antigravity account to switch between them from the menu bar.")
                } actions: {
                    Button("Add Account") { addAccount = .claude }
                        .buttonStyle(.borderedProminent)
                }
            }
        }
    }

    @ViewBuilder
    private var toast: some View {
        if let t = store.toast {
            Label(t.text, systemImage: t.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                .font(TypeScale.body)
                .labelStyle(ToastLabelStyle(ok: t.ok))
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background(.regularMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(Color.primary.opacity(0.08)))
                .shadow(color: .black.opacity(0.12), radius: 10, y: 4)
                .padding(.bottom, 18)
                .frame(maxWidth: 520)
                .transition(.move(edge: .bottom).combined(with: .opacity))
                .onTapGesture { store.toast = nil }
                .animation(Motion.quick(reduceMotion), value: store.toast)
        }
    }
}

private struct ToastLabelStyle: LabelStyle {
    var ok: Bool

    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 8) {
            configuration.icon.foregroundStyle(ok ? Color.green : Level.caution)
            configuration.title.lineLimit(2)
        }
    }
}

struct SidebarAccountRow: View {
    @ObservedObject var store: Store
    let kind: ProviderKind
    let profile: ProfileStatus

    var body: some View {
        Label {
            HStack(spacing: 6) {
                Text(profile.label)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .foregroundStyle(profile.isExpired || profile.isPaused ? .secondary : .primary)
                TagDot(color: profile.color)
            }
        } icon: {
            AccountGlyph(profile: profile, busy: store.busyRef == "\(kind.rawValue):\(profile.id)", size: 14)
        }
    }
}

struct SidebarServerRow: View {
    @ObservedObject var store: Store
    let remote: RemoteStatus

    private var hasIssue: Bool { (remote.sync ?? [:]).values.contains { !$0.ok } }

    var body: some View {
        Label {
            HStack {
                Text(remote.name).lineLimit(1)
                Spacer(minLength: 4)
                if hasIssue {
                    Circle().fill(Level.caution).frame(width: 7, height: 7)
                        .help("Needs attention")
                }
            }
        } icon: {
            Image(systemName: "server.rack")
        }
    }
}
