import SwiftUI

enum AccountFilter: String, CaseIterable, Identifiable {
    case all = "All"
    case ready = "Ready"
    case paused = "Paused"
    case expired = "Expired"
    var id: String { rawValue }
}

enum AccountSort: String, CaseIterable, Identifiable {
    case order = "Default"
    case headroom = "Most headroom"
    case name = "Name"
    case lastUsed = "Last used"
    var id: String { rawValue }
}

struct AccountsDetailView: View {
    @ObservedObject var store: Store
    var kind: ProviderKind
    var onRequestAdd: () -> Void

    @State private var searchText = ""
    @State private var filter: AccountFilter = .all
    @State private var sort: AccountSort = .order
    @State private var selectedID: String?

    private var ps: ProviderStatus? { store.status?.provider(kind.rawValue) }

    private var desktop: DesktopStatus? {
        guard let d = store.status?.desktop else { return nil }
        switch kind {
        case .claude: return d.claude
        case .codex: return d.codex
        case .antigravity: return d.antigravity
        }
    }

    private var filtered: [ProfileStatus] {
        var list = ps?.profiles ?? []
        let q = searchText.trimmingCharacters(in: .whitespaces).lowercased()
        if !q.isEmpty {
            list = list.filter {
                $0.label.lowercased().contains(q)
                    || ($0.email?.lowercased().contains(q) ?? false)
                    || ($0.org?.lowercased().contains(q) ?? false)
                    || ($0.note?.lowercased().contains(q) ?? false)
            }
        }
        switch filter {
        case .all: break
        case .ready: list = list.filter { !$0.isExpired && !$0.isPaused }
        case .paused: list = list.filter(\.isPaused)
        case .expired: list = list.filter(\.isExpired)
        }
        switch sort {
        case .order:
            break
        case .headroom:
            list.sort { ($0.maxUsed ?? ($0.isExpired ? 999 : 50)) < ($1.maxUsed ?? ($1.isExpired ? 999 : 50)) }
        case .name:
            list.sort { $0.label.localizedCaseInsensitiveCompare($1.label) == .orderedAscending }
        case .lastUsed:
            list.sort { ($0.lastUsedAt ?? .distantPast) > ($1.lastUsedAt ?? .distantPast) }
        }
        return list
    }

    private var selectedProfile: ProfileStatus? {
        if let id = selectedID, let found = ps?.profiles.first(where: { $0.id == id }) { return found }
        return ps?.activeProfile ?? filtered.first
    }

    var body: some View {
        HStack(spacing: 0) {
            // Left list column
            VStack(spacing: 0) {
                VStack(spacing: 8) {
                    SearchBox(text: $searchText, placeholder: "Search \(kind.title)…")
                    HStack(spacing: 6) {
                        Picker("Filter", selection: $filter) {
                            ForEach(AccountFilter.allCases) { Text($0.rawValue).tag($0) }
                        }
                        .labelsHidden()
                        .controlSize(.small)
                        Spacer()
                        Picker("Sort", selection: $sort) {
                            ForEach(AccountSort.allCases) { Text($0.rawValue).tag($0) }
                        }
                        .labelsHidden()
                        .controlSize(.small)
                    }
                    if let ps {
                        if ps.pendingReload == true {
                            BannerBar(symbol: "arrow.triangle.2.circlepath", tint: .blue, text: "Reload Antigravity to apply switch.", actionTitle: "Reload") {
                                Task { await store.reloadAntigravity() }
                            }
                        }
                        if ps.liveState == "unsaved" {
                            BannerBar(symbol: "person.badge.plus", tint: .blue, text: "Unsaved: \(ps.liveEmail ?? "")", actionTitle: "Save") {
                                Task { await store.importCurrentLogins() }
                            }
                        }
                    }
                }
                .padding(12)
                Divider()

                if filtered.isEmpty {
                    VStack(spacing: 10) {
                        Image(systemName: kind.symbol)
                            .font(.system(size: 28))
                            .foregroundStyle(kind.accent.opacity(0.6))
                        Text((ps?.profiles.isEmpty ?? true) ? "No \(kind.title) accounts" : "No matching accounts")
                            .font(.system(size: 13.5, weight: .semibold))
                        if ps?.profiles.isEmpty ?? true {
                            Button("Add \(kind.title) Account", action: onRequestAdd)
                                .buttonStyle(.borderedProminent)
                                .tint(kind.accent)
                            Button("Import Current Login") { Task { await store.importCurrentLogins() } }
                                .buttonStyle(.bordered)
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .padding()
                } else {
                    List(selection: $selectedID) {
                        ForEach(filtered) { p in
                            HStack(spacing: 9) {
                            if p.active {
                                Image(systemName: "checkmark.circle.fill").foregroundStyle(kind.accent)
                            } else if p.isExpired {
                                Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange)
                            } else if p.isPaused {
                                Image(systemName: "pause.circle.fill").foregroundStyle(.secondary)
                            } else {
                                Circle().strokeBorder(Color.secondary.opacity(0.35), lineWidth: 1.5).frame(width: 14, height: 14)
                            }
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 4) {
                                    if let dot = Theme.customDot(p.color) {
                                        Circle().fill(dot).frame(width: 6, height: 6)
                                    }
                                    Text(p.label).font(.system(size: 13, weight: p.active ? .semibold : .regular)).lineLimit(1)
                                    if p.isPinned { Image(systemName: "pin.fill").font(.system(size: 8.5)).foregroundStyle(.tertiary) }
                                }
                                Text(p.subtitle.isEmpty ? (p.email ?? p.id) : p.subtitle)
                                    .font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(1)
                            }
                            Spacer(minLength: 4)
                            if p.isExpired {
                                let tag = p.pruneAt.flatMap { $0 > Date() ? Fmt.untilShort($0) : nil } ?? "Expired"
                                StatusPill(text: tag, tint: .orange)
                            } else if let peak = p.maxUsed {
                                Text("\(Int(peak.rounded()))%")
                                    .font(.system(size: 11.5, weight: .semibold).monospacedDigit())
                                    .foregroundStyle(Theme.levelText(peak))
                            }
                        }
                            .padding(.vertical, 3)
                            .tag(p.id)
                        }
                    }
                    .listStyle(.inset)
                }
            }
            .frame(width: 256)
            .frame(maxHeight: .infinity)

            Divider()

            // Right inspector
            if let p = selectedProfile {
                AccountInspectorView(store: store, kind: kind, profile: p, desktop: desktop)
                    .id("\(kind.rawValue):\(p.id)")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                VStack(spacing: 8) {
                    Image(systemName: kind.symbol).font(.system(size: 34)).foregroundStyle(.tertiary)
                    Text("Select an account to inspect or edit")
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .navigationTitle(kind.title)
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                if (ps?.healthyCount ?? 0) >= 2 {
                    Button {
                        Task { await store.useBest(kind.rawValue) }
                    } label: { Label("Use Best", systemImage: "sparkles") }
                }
                Button {
                    Task { await store.importCurrentLogins() }
                } label: { Label("Import", systemImage: "square.and.arrow.down") }
                Button {
                    Task { await store.load(refresh: true, force: true) }
                } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                if kind == .claude && desktop?.installed == true {
                    Button {
                        store.startClaudeDesktopSignin()
                    } label: { Label("Desktop Sign-In", systemImage: "macwindow.badge.plus") }
                    .help("Sign in to Claude Desktop")
                }
                Button(action: onRequestAdd) {
                    Label("Add \(kind.title)", systemImage: "plus")
                }
                .labelStyle(.titleAndIcon)
                .buttonStyle(.borderedProminent)
                .tint(kind.accent)
            }
        }
        .onChange(of: kind) { _, _ in
            selectedID = nil
            searchText = ""
            filter = .all
        }
    }
}

struct AccountInspectorView: View {
    @ObservedObject var store: Store
    var kind: ProviderKind
    var profile: ProfileStatus
    var desktop: DesktopStatus?

    @State private var editLabel = ""
    @State private var editNote = ""
    @State private var editColor = ""
    @State private var confirmDelete = false

    private var desktopInstalled: Bool { desktop?.installed ?? false }
    private var hasEdits: Bool {
        editLabel.trimmingCharacters(in: .whitespaces) != profile.label
            || editNote.trimmingCharacters(in: .whitespaces) != (profile.note ?? "")
            || editColor != (profile.color ?? "")
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                // Header
                HStack(alignment: .top, spacing: 14) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .fill(kind.accent.opacity(0.14))
                            .frame(width: 48, height: 48)
                        Image(systemName: kind.symbol)
                            .font(.system(size: 22))
                            .foregroundStyle(kind.accent)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 8) {
                            Text(profile.label)
                                .font(.system(size: 18, weight: .semibold))
                            if profile.active {
                                StatusPill(text: "Active CLI", symbol: "checkmark", tint: kind.accent, filled: true)
                            }
                            if profile.isExpired {
                                StatusPill(text: "Expired", symbol: "exclamationmark.triangle.fill", tint: .orange, filled: true)
                            }
                            if profile.isPaused, let u = profile.cooldownUntil {
                                StatusPill(text: "Paused \(Fmt.until(u))", symbol: "pause.fill", tint: .orange)
                            }
                        }
                        Text(profile.subtitle.isEmpty ? (profile.email ?? profile.id) : profile.subtitle)
                            .font(.system(size: 13))
                            .foregroundStyle(.secondary)
                        Text("\(kind.rawValue):\(profile.id)")
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(.tertiary)
                            .textSelection(.enabled)
                    }
                    Spacer()
                }

                // Expired countdown banner
                if profile.isExpired {
                    let msg: String = {
                        if let pa = profile.pruneAt, pa > Date() {
                            return "This session expired. It will be automatically removed in \(Fmt.until(pa)) unless you sign in again."
                        }
                        return "This session expired. Sign in again to restore access."
                    }()
                    BannerBar(symbol: "exclamationmark.triangle.fill", tint: .orange, text: msg, actionTitle: "Sign In Again") {
                        store.startRenewAccount(kind.rawValue, profile)
                    }
                }

                // Primary Actions
                VStack(alignment: .leading, spacing: 8) {
                    Text("Actions").font(.system(size: 12, weight: .semibold)).foregroundStyle(.secondary)
                    FlowLayout(spacing: 8) {
                        if !profile.isExpired && !profile.active {
                            Button {
                                Task { await store.use(kind.rawValue, profile) }
                            } label: { Label("Switch Active", systemImage: "checkmark.circle") }
                                .buttonStyle(.borderedProminent)
                                .tint(kind.accent)
                        }
                        if desktopInstalled && (kind == .claude || kind == .codex || profile.active) {
                            if kind == .claude && profile.desktop == nil {
                                Button {
                                    store.startClaudeDesktopSignin(forProfile: profile)
                                } label: { Label("Sign In Claude Desktop", systemImage: "macwindow.badge.plus") }
                                    .buttonStyle(.bordered)
                            } else {
                                Button {
                                    Task { await store.focusOrOpen(kind.rawValue, profile) }
                                } label: {
                                    Label(profile.desktopRunning == true ? "Focus Window" : "Open Window",
                                          systemImage: profile.desktopRunning == true ? "macwindow" : "macwindow.badge.plus")
                                }
                                .buttonStyle(.bordered)
                            }
                            if kind == .claude && profile.desktop == "saved" {
                                Button("Set as Main Window") {
                                    Task { await store.makeClaudeMain(profile) }
                                }
                                .buttonStyle(.bordered)
                            }
                            if profile.desktopRunning == true {
                                Button("Close Window") {
                                    Task { await store.closeWindow(kind.rawValue, profile) }
                                }
                                .buttonStyle(.bordered)
                            }
                        }
                        if kind != .antigravity && !profile.isExpired {
                            Button {
                                store.openTerminalSession(kind.rawValue, profile)
                            } label: { Label("Open Terminal", systemImage: "terminal") }
                                .buttonStyle(.bordered)
                        }
                    }
                    HStack(spacing: 8) {
                        Button("Renew Sign-In…") { store.startRenewAccount(kind.rawValue, profile) }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        Button(profile.isPinned ? "Unpin" : "Pin to Top") {
                            Task { await store.editAccount(kind.rawValue, profile.id, pin: !profile.isPinned) }
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        Menu(profile.isPaused ? "Paused…" : "Pause…") {
                            if profile.isPaused {
                                Button("Resume Now") { Task { await store.setCooldown(kind.rawValue, profile.id, value: "clear") } }
                                Divider()
                            }
                            Button("1 hour") { Task { await store.setCooldown(kind.rawValue, profile.id, value: "1h") } }
                            Button("3 hours") { Task { await store.setCooldown(kind.rawValue, profile.id, value: "3h") } }
                            Button("5 hours") { Task { await store.setCooldown(kind.rawValue, profile.id, value: "5h") } }
                            Button("Until next reset") { Task { await store.setCooldown(kind.rawValue, profile.id, value: "reset") } }
                        }
                        .controlSize(.small)
                        .fixedSize()
                        Spacer()
                        Button("Remove", role: .destructive) { confirmDelete = true }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                    }
                }

                // Usage breakdown
                GroupBox("Usage Limits") {
                    VStack(alignment: .leading, spacing: 10) {
                        if let u = profile.usage, !u.windows.isEmpty {
                            ForEach(u.windows) { w in
                                UsageMeterRow(provider: kind.rawValue, window: w, showFullLabel: true)
                            }
                            if let extras = u.extra, !extras.isEmpty {
                                Divider()
                                ForEach(extras) { e in
                                    HStack {
                                        Text(e.label).font(.system(size: 12)).foregroundStyle(.secondary)
                                        Spacer()
                                        Text(e.value).font(.system(size: 12, weight: .medium).monospacedDigit())
                                    }
                                }
                            }
                            HStack {
                                Text("Updated \(Fmt.ago(u.fetchedAt))")
                                    .font(.system(size: 11)).foregroundStyle(.tertiary)
                                if u.stale == true, let err = u.error {
                                    Text("· \(err)").font(.system(size: 11)).foregroundStyle(.orange).lineLimit(1)
                                }
                                Spacer()
                            }
                        } else if let err = profile.authError ?? profile.usage?.error, !err.isEmpty {
                            Text(err).font(.system(size: 12)).foregroundStyle(.secondary)
                        } else {
                            Text("No usage data fetched yet. Click Refresh to check.")
                                .font(.system(size: 12)).foregroundStyle(.secondary)
                        }
                    }
                    .padding(6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }

                // Edit details
                GroupBox("Details") {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack {
                            Text("Label").frame(width: 72, alignment: .leading).foregroundStyle(.secondary)
                            TextField("Display label", text: $editLabel).textFieldStyle(.roundedBorder)
                        }
                        HStack {
                            Text("Note").frame(width: 72, alignment: .leading).foregroundStyle(.secondary)
                            TextField("Optional note (e.g. client, billing)", text: $editNote).textFieldStyle(.roundedBorder)
                        }
                        HStack {
                            Text("Tag color").frame(width: 72, alignment: .leading).foregroundStyle(.secondary)
                            HStack(spacing: 6) {
                                ForEach(Theme.colorChoices, id: \.self) { c in
                                    Button { editColor = c } label: {
                                        ZStack {
                                            if let col = Theme.customDot(c) {
                                                Circle().fill(col).frame(width: 16, height: 16)
                                            } else {
                                                Circle().strokeBorder(Color.secondary.opacity(0.4), lineWidth: 1.2).frame(width: 16, height: 16)
                                                Image(systemName: "nosign").font(.system(size: 8)).foregroundStyle(.secondary)
                                            }
                                            if editColor == c {
                                                Circle().strokeBorder(Color.primary, lineWidth: 2).frame(width: 22, height: 22)
                                            }
                                        }
                                        .frame(width: 22, height: 22)
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                            Spacer()
                            if hasEdits {
                                Button("Save") {
                                    Task {
                                        await store.editAccount(
                                            kind.rawValue, profile.id,
                                            label: editLabel.trimmingCharacters(in: .whitespaces),
                                            note: editNote.trimmingCharacters(in: .whitespaces),
                                            color: editColor
                                        )
                                    }
                                }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                            }
                        }
                    }
                    .font(.system(size: 12.5))
                    .padding(6)
                }

                // Metadata
                GroupBox("Session Info") {
                    VStack(spacing: 6) {
                        metaRow("Auth status", profile.authState == "ok" ? "Verified" : profile.authState.capitalized)
                        metaRow("Desktop state", profile.desktop.map { $0.capitalized + (profile.desktopRunning == true ? " (running)" : "") } ?? "None")
                        metaRow("Last used", profile.lastUsedAt.map { Fmt.fullDate.string(from: $0) } ?? "Never")
                        metaRow("Last signed in", profile.lastAuthAt.map { Fmt.fullDate.string(from: $0) } ?? "—")
                        metaRow("Last refreshed", profile.lastRefreshedAt.map { Fmt.fullDate.string(from: $0) } ?? "—")
                        if let es = profile.expiredSince {
                            metaRow("Expired since", Fmt.fullDate.string(from: es))
                        }
                    }
                    .padding(6)
                    .frame(maxWidth: .infinity)
                }
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear { syncFields() }
        .onChange(of: profile) { _, _ in syncFields() }
        .confirmationDialog("Remove \(profile.label)?", isPresented: $confirmDelete) {
            Button("Remove Account", role: .destructive) {
                Task { await store.removeAccount(kind.rawValue, profile) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This removes the saved account from Dial. Your login with \(kind.title) is not revoked.")
        }
    }

    private func syncFields() {
        editLabel = profile.label
        editNote = profile.note ?? ""
        editColor = profile.color ?? ""
    }

    private func metaRow(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label).font(.system(size: 12)).foregroundStyle(.secondary)
            Spacer()
            Text(value).font(.system(size: 12)).foregroundStyle(.primary)
        }
    }
}
