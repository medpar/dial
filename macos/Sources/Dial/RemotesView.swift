import SwiftUI

struct RemotesView: View {
    @ObservedObject var store: Store
    @State private var selectedName: String?
    @State private var showAddSheet = false
    @State private var confirmRemove: String?

    private var remotes: [RemoteStatus] { store.status?.remotes ?? [] }

    private var selected: RemoteStatus? {
        if let n = selectedName, let found = remotes.first(where: { $0.name == n }) { return found }
        return remotes.first
    }

    private func check(for name: String) -> RemoteCheck? {
        store.remoteChecks.first { $0.name == name }
    }

    var body: some View {
        HStack(spacing: 0) {
            VStack(spacing: 0) {
                if remotes.isEmpty {
                    VStack(spacing: 10) {
                        Image(systemName: "server.rack")
                            .font(.system(size: 28))
                            .foregroundStyle(.secondary)
                        Text("No remote VPS hosts")
                            .font(.system(size: 13.5, weight: .semibold))
                        Text("Keep remote dev boxes synced with your Mac automatically over SSH.")
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                        Button("Add Remote") { showAddSheet = true }
                            .buttonStyle(.borderedProminent)
                    }
                    .padding()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    List(selection: $selectedName) {
                        ForEach(remotes) { r in
                            let ch = check(for: r.name)
                            let dotColor: Color = ch == nil ? Color.secondary.opacity(0.4) : (ch!.reachable ? Color.green : Color.orange)
                            HStack(spacing: 8) {
                                Circle()
                                    .fill(dotColor)
                                    .frame(width: 8, height: 8)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(r.name).font(.system(size: 13, weight: .medium))
                                Text(r.ssh).font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(1)
                            }
                            Spacer()
                            if let ver = ch?.info?.version {
                                Text("v\(ver)")
                                    .font(.system(size: 10.5).monospacedDigit())
                                    .foregroundStyle(.tertiary)
                            }
                        }
                            .padding(.vertical, 3)
                            .tag(r.name)
                        }
                    }
                    .listStyle(.inset)
                }
            }
            .frame(width: 224)
            .frame(maxHeight: .infinity)

            Divider()

            if let r = selected {
                remoteDetail(r)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                VStack(spacing: 8) {
                    Image(systemName: "server.rack").font(.system(size: 32)).foregroundStyle(.tertiary)
                    Text("Add a VPS to sync accounts over SSH").foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .navigationTitle("Remotes (VPS)")
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button {
                    Task { await store.syncRemote() }
                } label: { Label("Sync All", systemImage: "arrow.triangle.2.circlepath") }
                    .disabled(remotes.isEmpty)
                Button {
                    Task { await store.refreshRemotes() }
                } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .disabled(store.remotesLoading)
                Button {
                    showAddSheet = true
                } label: { Label("Add Remote", systemImage: "plus") }
                    .buttonStyle(.borderedProminent)
            }
        }
        .sheet(isPresented: $showAddSheet) {
            AddRemoteSheet(store: store, existingNames: Set(remotes.map(\.name)))
        }
        .confirmationDialog("Remove remote \(confirmRemove ?? "")?", isPresented: Binding(
            get: { confirmRemove != nil },
            set: { if !$0 { confirmRemove = nil } }
        )) {
            Button("Remove", role: .destructive) {
                if let n = confirmRemove { Task { await store.removeRemote(n) } }
                confirmRemove = nil
            }
            Button("Cancel", role: .cancel) { confirmRemove = nil }
        } message: {
            Text("This only removes the host from Dial's config. Nothing on the VPS is deleted.")
        }
        .task {
            await store.refreshRemotes()
        }
    }

    @ViewBuilder
    private func remoteDetail(_ r: RemoteStatus) -> some View {
        let ch = check(for: r.name)
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                VStack(alignment: .leading, spacing: 10) {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 8) {
                            Text(r.name)
                                .font(.system(size: 19, weight: .semibold))
                                .lineLimit(1)
                            StatusPill(text: r.auto ? "Auto-sync" : "Manual", tint: r.auto ? .green : .secondary)
                            if let ch {
                                StatusPill(
                                    text: ch.reachable ? "Connected" : "Unreachable",
                                    symbol: ch.reachable ? "checkmark.circle.fill" : "exclamationmark.triangle.fill",
                                    tint: ch.reachable ? .green : .orange
                                )
                            } else if store.remotesLoading {
                                ProgressView().controlSize(.small)
                            }
                            Spacer(minLength: 0)
                        }
                        Text(r.ssh).font(.system(size: 12.5, design: .monospaced)).foregroundStyle(.secondary)
                        if let info = ch?.info {
                            Text("Host: \(info.host) · dial \(info.version)" + (info.arch.map { " · \(info.os ?? "linux")/\($0)" } ?? ""))
                                .font(.system(size: 11.5)).foregroundStyle(.tertiary)
                        }
                    }
                    FlowLayout(spacing: 8) {
                        Button("Sync Now") { Task { await store.syncRemote(r.name) } }
                            .buttonStyle(.bordered)
                        Button(ch?.reachable == true ? "Update Dial" : "Install Dial") {
                            store.startInstallRemote(r.name)
                        }
                        .buttonStyle(.borderedProminent)
                        Button("Remove", role: .destructive) { confirmRemove = r.name }
                            .buttonStyle(.bordered)
                    }
                }

                if let ch, !ch.reachable {
                    BannerBar(
                        symbol: "exclamationmark.triangle.fill",
                        tint: .orange,
                        text: ch.error ?? "Could not reach dial on this host. Click Install Dial to install it over SSH.",
                        actionTitle: "Install Dial"
                    ) {
                        store.startInstallRemote(r.name)
                    }
                } else if let info = ch?.info {
                    HStack {
                        Text("Accounts on \(r.name)").font(.system(size: 13, weight: .semibold))
                        Spacer()
                        Button {
                            store.startSeedAllMissing(r.name)
                        } label: { Label("Set Up All Missing", systemImage: "wand.and.stars") }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                    }

                    ForEach(ProviderKind.allCases) { kind in
                        let localProfiles = store.status?.provider(kind.rawValue)?.profiles ?? []
                        let remoteProfiles = info.profiles.filter { $0.provider == kind.rawValue }
                        let remoteByKey = Dictionary(uniqueKeysWithValues: remoteProfiles.map { ($0.key.lowercased(), $0) })
                        let localKeys = Set(localProfiles.map { $0.key.lowercased() })
                        let remoteOnly = remoteProfiles.filter { !localKeys.contains($0.key.lowercased()) }

                        if !localProfiles.isEmpty || !remoteOnly.isEmpty {
                            GroupBox {
                                VStack(spacing: 0) {
                                    ForEach(Array(localProfiles.enumerated()), id: \.element.id) { idx, lp in
                                        let rp = remoteByKey[lp.key.lowercased()]
                                        remoteAccountRow(remoteName: r.name, kind: kind, local: lp, remote: rp)
                                        if idx < localProfiles.count - 1 || !remoteOnly.isEmpty {
                                            Divider().padding(.vertical, 6)
                                        }
                                    }
                                    ForEach(Array(remoteOnly.enumerated()), id: \.element.id) { idx, rp in
                                        HStack {
                                            VStack(alignment: .leading, spacing: 2) {
                                                Text(rp.label).font(.system(size: 12.5, weight: .medium))
                                                Text("Only on \(r.name)").font(.system(size: 11)).foregroundStyle(.tertiary)
                                            }
                                            Spacer()
                                            if rp.active {
                                                StatusPill(text: "Active", tint: kind.accent, filled: true)
                                            }
                                            Button("Remove", role: .destructive) {
                                                Task { await store.remoteRemoveAccount(r.name, provider: kind.rawValue, key: rp.key) }
                                            }
                                            .buttonStyle(.bordered)
                                            .controlSize(.small)
                                        }
                                        if idx < remoteOnly.count - 1 { Divider().padding(.vertical, 6) }
                                    }
                                }
                                .padding(6)
                            } label: {
                                Label(kind.title, systemImage: kind.symbol)
                                    .foregroundStyle(kind.accent)
                                    .font(.system(size: 12.5, weight: .semibold))
                            }
                        }
                    }

                    Text("Why Set Up (Seed) instead of copying tokens? Claude and OpenAI rotate single-use refresh tokens. Seeding mints a separate login for the VPS so neither machine ever logs the other out.")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func remoteAccountRow(remoteName: String, kind: ProviderKind, local: ProfileStatus, remote: RemoteProfile?) -> some View {
        let isExpired = remote?.authState == "expired" || remote?.loggedIn == false
        return HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(local.label).font(.system(size: 13, weight: remote?.active == true ? .semibold : .regular))
                if let e = local.email, e != local.label {
                    Text(e).font(.system(size: 11)).foregroundStyle(.secondary)
                }
            }
            Spacer()
            if let rp = remote {
                if isExpired {
                    StatusPill(text: "Expired", symbol: "exclamationmark.triangle.fill", tint: .orange)
                } else if rp.active {
                    StatusPill(text: "Active", symbol: "checkmark", tint: kind.accent, filled: true)
                } else {
                    StatusPill(text: "Ready", tint: .green)
                }
                if !isExpired && !rp.active {
                    Button("Activate") {
                        Task { await store.remoteUse(remoteName, provider: kind.rawValue, id: local.id) }
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
                if isExpired {
                    Button("Renew") {
                        store.startSeedRemote(remoteName, accountRef: "\(kind.rawValue):\(local.id)", displayName: local.label)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .tint(.orange)
                }
                Button(role: .destructive) {
                    Task { await store.remoteRemoveAccount(remoteName, provider: kind.rawValue, key: rp.key) }
                } label: { Image(systemName: "trash") }
                    .buttonStyle(.borderless)
                    .help("Remove from \(remoteName)")
            } else {
                StatusPill(text: "Not set up", tint: .secondary)
                Button("Set Up") {
                    store.startSeedRemote(remoteName, accountRef: "\(kind.rawValue):\(local.id)", displayName: local.label)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .tint(kind.accent)
                Menu {
                    Button("Share Mac's login (only if never used simultaneously)") {
                        Task { await store.remoteShare(remoteName, provider: kind.rawValue, id: local.id) }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
            }
        }
    }
}

struct AddRemoteSheet: View {
    @ObservedObject var store: Store
    var existingNames: Set<String>
    @Environment(\.dismiss) private var dismiss

    @State private var name = ""
    @State private var ssh = ""
    @State private var dialPath = ""
    @State private var auto = true
    @State private var useClaude = true
    @State private var useCodex = true
    @State private var useAgy = true
    @State private var saving = false

    private var suggestions: [DiscoveredHost] {
        store.discoveredHosts.filter { !existingNames.contains($0.alias) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Add Remote VPS")
                .font(.system(size: 16, weight: .semibold))

            if !suggestions.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Detected from ~/.ssh/config")
                        .font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(.secondary)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(suggestions) { h in
                                Button(h.alias) {
                                    name = h.alias
                                    ssh = h.alias
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                        }
                    }
                }
            }

            Form {
                TextField("Name", text: $name, prompt: Text("e.g. vps"))
                TextField("SSH target", text: $ssh, prompt: Text("user@host or ~/.ssh/config alias"))
                Toggle("Follow local account switches automatically", isOn: $auto)
                Section("Providers to sync") {
                    Toggle("Claude", isOn: $useClaude)
                    Toggle("Codex", isOn: $useCodex)
                    Toggle("Antigravity", isOn: $useAgy)
                }
                TextField("Remote dial path (optional)", text: $dialPath, prompt: Text("~/.local/bin/dial"))
            }
            .formStyle(.grouped)
            .frame(height: 290)

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button(saving ? "Adding…" : "Add Remote") {
                    saving = true
                    var provs: [String] = []
                    if useClaude { provs.append("claude") }
                    if useCodex { provs.append("codex") }
                    if useAgy { provs.append("antigravity") }
                    Task {
                        let ok = await store.addRemote(
                            name: name.trimmingCharacters(in: .whitespaces),
                            ssh: ssh.trimmingCharacters(in: .whitespaces),
                            providers: provs.count == 3 ? [] : provs,
                            auto: auto,
                            dialPath: dialPath.trimmingCharacters(in: .whitespaces)
                        )
                        saving = false
                        if ok { dismiss() }
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(saving || name.trimmingCharacters(in: .whitespaces).isEmpty || ssh.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .padding(20)
        .frame(width: 460)
    }
}
