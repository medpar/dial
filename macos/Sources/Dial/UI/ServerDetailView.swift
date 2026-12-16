import SwiftUI

/// One server reached over SSH and which of your accounts it can use. It
/// speaks up only when something needs you.
struct ServerDetailView: View {
    @ObservedObject var store: Store
    let remote: RemoteStatus

    private var check: RemoteCheck? { store.remoteChecks.first { $0.name == remote.name } }

    var body: some View {
        Form {
            if let info = check?.info, check?.reachable == true {
                accountSections(info)
            } else {
                Section {
                    if check == nil && store.remotesLoading {
                        ProgressView().controlSize(.small).frame(maxWidth: .infinity)
                    }
                } header: {
                    VStack(alignment: .leading, spacing: 20) {
                        header
                        problem
                    }
                }
            }
        }
        .formStyle(.grouped)
        .task { await store.refreshRemotes() }
    }

    private var header: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                Text(remote.name)
                    .font(TypeScale.display)
                    .tracking(-0.3)
                    .lineLimit(1)
                Text(remote.ssh)
                    .font(TypeScale.body)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }

            Spacer(minLength: 12)

            HStack(spacing: 8) {
                Button("Sync Now") { Task { await store.syncRemote(remote.name) } }
                    .buttonStyle(.borderedProminent)
                    .disabled(check?.reachable != true)
                MoreMenu(help: "More for \(remote.name)") {
                    Button(check?.reachable == true ? "Update Dial on Server…" : "Install Dial on Server…") {
                        store.startInstallRemote(remote.name)
                    }
                    Button("Set Up All Accounts…") { store.startSeedAllMissing(remote.name) }
                        .disabled(check?.reachable != true)
                    Button("Check Again") { Task { await store.refreshRemotes() } }
                    Divider()
                    Button("Remove Server…", role: .destructive) { confirmRemove() }
                }
            }
        }
        .padding(.top, 4)
        .textCase(nil)
        .foregroundStyle(.primary)
    }

    /// Only what the account rows below can't show: no connection, or a sync
    /// that failed for a reason other than a missing or expired login.
    @ViewBuilder
    private var problem: some View {
        if let check, !check.reachable {
            Notice(symbol: "bolt.horizontal.circle", tint: Level.caution,
                   text: check.error ?? "Dial isn't installed on this server.",
                   actionTitle: "Install Dial…", action: { store.startInstallRemote(remote.name) })
        } else if let failure = (remote.sync ?? [:]).values.first(where: { !$0.ok && $0.missing != true && $0.expired != true }) {
            Notice(symbol: "exclamationmark.triangle.fill", tint: Level.caution,
                   text: failure.message ?? "The last sync failed.",
                   actionTitle: "Sync Now", action: { Task { await store.syncRemote(remote.name) } })
        }
    }

    private func accounts(_ info: RemoteInfo, _ kind: ProviderKind) -> (local: [ProfileStatus], onServer: [RemoteProfile], remoteOnly: [RemoteProfile]) {
        let local = store.status?.provider(kind.rawValue)?.profiles ?? []
        let onServer = info.profiles.filter { $0.provider == kind.rawValue }
        let localKeys = Set(local.map { $0.key.lowercased() })
        return (local, onServer, onServer.filter { !localKeys.contains($0.key.lowercased()) })
    }

    @ViewBuilder
    private func accountSections(_ info: RemoteInfo) -> some View {
        let kinds = ProviderKind.allCases.filter { k in
            let a = accounts(info, k)
            return !a.local.isEmpty || !a.remoteOnly.isEmpty
        }
        ForEach(kinds) { kind in
            let (local, remoteProfiles, remoteOnly) = accounts(info, kind)
            Section {
                    ForEach(local) { lp in
                        ServerAccountRow(
                            store: store,
                            server: remote.name,
                            kind: kind,
                            local: lp,
                            remote: remoteProfiles.first { $0.key.lowercased() == lp.key.lowercased() }
                        )
                    }
                    ForEach(remoteOnly) { rp in
                        LabeledContent {
                            Button("Remove") {
                                Task { await store.remoteRemoveAccount(remote.name, provider: kind.rawValue, key: rp.key) }
                            }
                        } label: {
                            Text(rp.label)
                            Text("Only on this server")
                        }
                    }
                } header: {
                    if kind == kinds.first {
                        VStack(alignment: .leading, spacing: 20) {
                            header
                            problem
                            Text(kind.title).font(TypeScale.bodyStrong)
                        }
                    } else {
                        Text(kind.title)
                    }
                }
        }
    }

    private func confirmRemove() {
        guard Confirm.ask("Remove \(remote.name)?",
                          detail: "Dial stops syncing with this server. Nothing on the server is deleted.",
                          action: "Remove") else { return }
        Task { await store.removeRemote(remote.name) }
    }
}

private struct ServerAccountRow: View {
    @ObservedObject var store: Store
    let server: String
    let kind: ProviderKind
    let local: ProfileStatus
    let remote: RemoteProfile?

    private var ref: String { "\(kind.rawValue):\(local.id)" }
    private var expired: Bool { remote?.authState == "expired" || remote?.loggedIn == false }

    var body: some View {
        LabeledContent {
            HStack(spacing: 10) {
                if let remote {
                    if expired {
                        Button("Renew…") { setUp() }
                    } else if remote.active {
                        Image(systemName: "checkmark.circle.fill")
                            .foregroundStyle(Color.accentColor)
                            .help("In use on \(server)")
                            .accessibilityLabel("In use on \(server)")
                    } else {
                        Button("Use") {
                            Task { await store.remoteUse(server, provider: kind.rawValue, id: local.id) }
                        }
                    }
                } else {
                    Button("Set Up…") { setUp() }
                }
            }
        } label: {
            Text(local.label)
        }
        .contextMenu {
            if let remote {
                Button("Remove from \(server)", role: .destructive) {
                    Task { await store.remoteRemoveAccount(server, provider: kind.rawValue, key: remote.key) }
                }
            } else {
                Button("Set Up…") { setUp() }
                Button("Share This Mac's Login") {
                    Task { await store.remoteShare(server, provider: kind.rawValue, id: local.id) }
                }
            }
        }
    }

    private func setUp() {
        store.startSeedRemote(server, accountRef: ref, displayName: local.label)
    }
}
