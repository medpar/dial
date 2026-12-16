import AppKit
import SwiftUI

struct PopoverView: View {
    @ObservedObject var store: Store
    var quit: () -> Void
    var openManager: (ManagerSection?) -> Void

    @State private var searchText = ""
    @State private var showSearch = false
    @State private var selectedIndex: Int = -1
    @FocusState private var searchFocused: Bool
    @Environment(\.colorScheme) private var colorScheme

    private var currentProvider: ProviderStatus? {
        store.status?.provider(store.selectedProvider.rawValue)
    }

    private var currentDesktop: DesktopStatus? {
        guard let d = store.status?.desktop else { return nil }
        switch store.selectedProvider {
        case .claude: return d.claude
        case .codex: return d.codex
        case .antigravity: return d.antigravity
        }
    }

    private var filteredProfiles: [ProfileStatus] {
        let all = currentProvider?.profiles ?? []
        let q = searchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return all }
        return all.filter { p in
            p.label.lowercased().contains(q)
                || (p.email?.lowercased().contains(q) ?? false)
                || (p.org?.lowercased().contains(q) ?? false)
                || (p.plan?.lowercased().contains(q) ?? false)
                || (p.note?.lowercased().contains(q) ?? false)
        }
    }

    private var shouldShowSearch: Bool {
        showSearch || !searchText.isEmpty || (currentProvider?.profiles.count ?? 0) >= 5
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()

            if let st = store.status {
                providerTabs(st)
                contentArea(st)
                footer(st)
            } else if let err = store.lastError {
                VStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle")
                        .font(.system(size: 24))
                        .foregroundStyle(.orange)
                    Text("Unable to load Dial status")
                        .font(.system(size: 13, weight: .semibold))
                    Text(err)
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                    Button("Retry") { Task { await store.load(refresh: false) } }
                        .buttonStyle(.bordered)
                }
                .padding(28)
            } else {
                VStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Loading accounts…")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
                .padding(36)
            }
        }
        .frame(width: 424)
        .background(Color.clear)
        .onChange(of: store.selectedProvider) { _, _ in
            searchText = ""
            selectedIndex = -1
        }
        .onKeyPress(.downArrow) { moveSelection(1) }
        .onKeyPress(.upArrow) { moveSelection(-1) }
        .onKeyPress(.return) { activateSelection() }
        .onKeyPress(.escape) {
            if !searchText.isEmpty || showSearch {
                searchText = ""
                showSearch = false
                searchFocused = false
                return .handled
            }
            store.closePopover?()
            return .handled
        }
    }

    // MARK: Header

    private var header: some View {
        HStack(spacing: 8) {
            let peaks = ProviderKind.allCases.compactMap { k -> Double?? in
                guard let ps = store.status?.provider(k.rawValue), !ps.profiles.isEmpty else { return nil }
                return ps.activeProfile?.maxUsed
            }
            Image(nsImage: StatusIcon.image(values: peaks))
                .renderingMode(.template)
            Text("Dial")
                .font(.system(size: 14, weight: .semibold))

            if let st = store.status {
                Text(store.loading ? "Updating…" : Fmt.ago(st.generatedAt))
                    .font(.system(size: 11).monospacedDigit())
                    .foregroundStyle(.tertiary)
            }

            Spacer()

            Button {
                withAnimation(.easeInOut(duration: 0.15)) { store.compactMode.toggle() }
            } label: {
                Image(systemName: store.compactMode ? "rectangle.grid.1x2" : "list.bullet")
            }
            .buttonStyle(.borderless)
            .help(store.compactMode ? "Switch to comfortable cards" : "Switch to compact list")

            Button {
                showSearch.toggle()
                if showSearch { searchFocused = true } else { searchText = "" }
            } label: {
                Image(systemName: "magnifyingglass")
            }
            .buttonStyle(.borderless)
            .keyboardShortcut("f", modifiers: .command)
            .help("Filter accounts (⌘F)")

            Button {
                Task { await store.load(refresh: true, force: true) }
            } label: {
                Image(systemName: "arrow.clockwise")
                    .rotationEffect(.degrees(store.loading ? 360 : 0))
                    .animation(store.loading ? .linear(duration: 0.9).repeatForever(autoreverses: false) : .default, value: store.loading)
            }
            .buttonStyle(.borderless)
            .keyboardShortcut("r", modifiers: .command)
            .help("Refresh usage (⌘R)")

            Button("Manage") {
                openManager(.provider(store.selectedProvider))
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .keyboardShortcut(",", modifiers: .command)

            Menu {
                Button("Import Current Logins") { Task { await store.importCurrentLogins() } }
                Button("Run Keep-Alive Now") { Task { await store.runKeepAlive(silent: false) } }
                if let exp = store.status?.expiredProfiles, !exp.isEmpty {
                    Button("Remove \(exp.count) Expired Account\(exp.count == 1 ? "" : "s")") {
                        Task { await store.pruneExpired(allNow: true) }
                    }
                }
                Divider()
                Button("Remotes (VPS)…") { openManager(.remotes) }
                Button("Desktop Windows…") { openManager(.windows) }
                Button("Health & Activity…") { openManager(.health) }
                Button("Settings…") { openManager(.settings) }
                Divider()
                Toggle("Launch at Login", isOn: Binding(get: { LoginItem.enabled }, set: { LoginItem.set($0) }))
                Divider()
                Button("Quit Dial", action: quit)
                    .keyboardShortcut("q", modifiers: .command)
            } label: {
                Image(systemName: "ellipsis.circle")
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    // MARK: Provider Tabs

    private func providerTabs(_ st: DialStatus) -> some View {
        HStack(spacing: 4) {
            ForEach(Array(ProviderKind.allCases.enumerated()), id: \.element.id) { idx, kind in
                let ps = st.provider(kind.rawValue)
                let count = ps?.profiles.count ?? 0
                let hasExpired = (ps?.expiredCount ?? 0) > 0
                let hasNotice = ps?.pendingReload == true || ps?.liveState == "unsaved"
                let isActive = store.selectedProvider == kind

                Button {
                    withAnimation(.snappy(duration: 0.16)) { store.selectedProvider = kind }
                } label: {
                    HStack(spacing: 5) {
                        Circle()
                            .fill(ps?.active != nil ? kind.accent : Color.secondary.opacity(0.32))
                            .frame(width: 6.5, height: 6.5)
                        Text(kind.title)
                            .font(.system(size: 12, weight: isActive ? .semibold : .medium))
                        if count > 0 {
                            Text("\(count)")
                                .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                        if hasExpired {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: 9))
                                .foregroundStyle(Color(nsColor: .systemRed))
                        } else if hasNotice {
                            Circle().fill(.blue).frame(width: 5.5, height: 5.5)
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 6)
                    .background(
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(isActive ? (colorScheme == .dark ? Color.white.opacity(0.14) : Color.white) : Color.clear)
                            .shadow(color: isActive ? Color.black.opacity(colorScheme == .dark ? 0.25 : 0.10) : .clear, radius: 1.5, y: 0.5)
                    )
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .keyboardShortcut(KeyEquivalent(Character("\(idx + 1)")), modifiers: .command)
            }
        }
        .padding(3)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(Color.primary.opacity(0.06))
        )
        .padding(.horizontal, 14)
        .padding(.top, 10)
        .padding(.bottom, 6)
    }

    // MARK: Content

    @ViewBuilder
    private func contentArea(_ st: DialStatus) -> some View {
        let ps = currentProvider
        let desk = currentDesktop

        VStack(spacing: 8) {
            // Toolbar: Search + Use Best
            if shouldShowSearch || (ps?.healthyCount ?? 0) >= 2 {
                HStack(spacing: 8) {
                    if shouldShowSearch {
                        SearchBox(text: $searchText, placeholder: "Filter \(store.selectedProvider.title) accounts…", focused: $searchFocused)
                    } else if let desk, desk.installed {
                        HStack(spacing: 5) {
                            Circle().fill(desk.running ? Color.green : Color.secondary.opacity(0.4)).frame(width: 6, height: 6)
                            Text("\(store.selectedProvider.desktopName) \(desk.running ? "running" : "closed")")
                                .font(.system(size: 11.5))
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                    }
                    if (ps?.healthyCount ?? 0) >= 2 {
                        Button {
                            Task { await store.useBest(store.selectedProvider.rawValue) }
                        } label: {
                            Label("Use Best", systemImage: "sparkles")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .disabled(store.busyRef != nil)
                        .keyboardShortcut(.return, modifiers: .command)
                        .help("Switch to the account with the most headroom (⌘↩)")
                    }
                }
                .padding(.horizontal, 14)
                .padding(.top, 2)
            }

            // Live state banners (honest, actionable)
            if let ps {
                liveBanners(ps)
                    .padding(.horizontal, 14)
            }

            // Account list
            let list = filteredProfiles
            if let ps, ps.profiles.isEmpty {
                emptyProviderView(ps)
            } else if list.isEmpty {
                VStack(spacing: 6) {
                    Text("No accounts match “\(searchText)”")
                        .font(.system(size: 12.5, weight: .medium))
                        .foregroundStyle(.secondary)
                    Button("Clear Filter") { searchText = "" }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                }
                .padding(.vertical, 28)
            } else {
                let rowStack = VStack(spacing: store.compactMode ? 4 : 7) {
                    ForEach(Array(list.enumerated()), id: \.element.id) { idx, p in
                        AccountRowView(
                            store: store,
                            provider: store.selectedProvider.rawValue,
                            profile: p,
                            desktopInstalled: desk?.installed ?? false,
                            compact: store.compactMode,
                            isSelected: idx == selectedIndex
                        ) {
                            openManager(.provider(store.selectedProvider))
                        }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 6)

                if list.count <= (store.compactMode ? 9 : 3) {
                    rowStack
                } else {
                    ScrollView {
                        rowStack
                    }
                    .scrollIndicators(.automatic)
                    .frame(height: store.compactMode ? 400 : 420)
                }
            }
        }
    }

    @ViewBuilder
    private func liveBanners(_ ps: ProviderStatus) -> some View {
        VStack(spacing: 6) {
            if ps.pendingReload == true {
                BannerBar(
                    symbol: "arrow.triangle.2.circlepath",
                    tint: .blue,
                    text: "Antigravity is still running on the previous account.",
                    actionTitle: "Reload"
                ) {
                    Task { await store.reloadAntigravity(includeCLI: false) }
                }
            }
            switch ps.liveState {
            case "unsaved":
                BannerBar(
                    symbol: "person.badge.plus",
                    tint: .blue,
                    text: "Active login \(ps.liveEmail ?? "") isn't saved yet.",
                    actionTitle: "Save"
                ) {
                    Task { await store.importCurrentLogins() }
                }
            case "signed_out" where !ps.profiles.isEmpty:
                BannerBar(
                    symbol: "info.circle",
                    tint: .secondary,
                    text: "\(ps.displayName) CLI is signed out — click any account below to activate it."
                )
            case "env":
                BannerBar(
                    symbol: "exclamationmark.triangle",
                    tint: .orange,
                    text: "\(ps.displayName) is using \(ps.liveEnvVar ?? "an API key env var"), which overrides saved accounts."
                )
            case "unidentified":
                BannerBar(
                    symbol: "questionmark.circle",
                    tint: .orange,
                    text: "Live \(ps.displayName) login couldn't be identified yet. Refresh when online."
                )
            case "error":
                BannerBar(
                    symbol: "lock.fill",
                    tint: .red,
                    text: ps.liveError ?? "Could not read live credential store."
                )
            default:
                EmptyView()
            }
        }
    }

    private func emptyProviderView(_ ps: ProviderStatus) -> some View {
        VStack(spacing: 10) {
            Image(systemName: store.selectedProvider.symbol)
                .font(.system(size: 26))
                .foregroundStyle(store.selectedProvider.accent.opacity(0.75))
            Text("No \(ps.displayName) accounts yet")
                .font(.system(size: 13.5, weight: .semibold))
            Text("Import your current sign-in or add a new account in your browser — no terminal commands needed.")
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 280)
            HStack(spacing: 8) {
                Button("Add \(ps.displayName) Account") {
                    store.startAddAccount(store.selectedProvider)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.regular)
                .tint(store.selectedProvider.accent)

                Button("Import Current") {
                    Task { await store.importCurrentLogins() }
                }
                .buttonStyle(.bordered)
                .controlSize(.regular)
            }
            .padding(.top, 2)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 32)
        .padding(.horizontal, 16)
    }

    // MARK: Footer

    private func footer(_ st: DialStatus) -> some View {
        VStack(spacing: 0) {
            if let t = store.toast {
                Divider()
                HStack(spacing: 7) {
                    Image(systemName: t.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .foregroundStyle(t.ok ? .green : .orange)
                        .font(.system(size: 12))
                    Text(t.text)
                        .font(.system(size: 11.5))
                        .lineLimit(2)
                    Spacer()
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background((t.ok ? Color.green : Color.orange).opacity(0.08))
            }

            Divider()
            HStack(spacing: 8) {
                Menu {
                    Button {
                        store.startAddAccount(.claude)
                    } label: { Label("Claude Account…", systemImage: ProviderKind.claude.symbol) }
                    if st.desktop.claude.installed {
                        Button {
                            store.startClaudeDesktopSignin()
                        } label: { Label("Claude Desktop Sign-In…", systemImage: "macwindow.badge.plus") }
                    }
                    Button {
                        store.startAddAccount(.codex)
                    } label: { Label("Codex Account…", systemImage: ProviderKind.codex.symbol) }
                    Button {
                        store.startAddAccount(.antigravity)
                    } label: { Label("Antigravity (Google)…", systemImage: ProviderKind.antigravity.symbol) }
                    Divider()
                    Button {
                        openManager(.remotes)
                    } label: { Label("Add Remote VPS…", systemImage: "server.rack") }
                } label: {
                    Label("Add Account", systemImage: "plus")
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .font(.system(size: 12, weight: .medium))

                Spacer()

                let remotes = st.remotes ?? []
                if !remotes.isEmpty {
                    Button {
                        openManager(.remotes)
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: "server.rack")
                                .font(.system(size: 10.5))
                            Circle()
                                .fill(st.hasRemoteIssue ? .orange : .green)
                                .frame(width: 6, height: 6)
                            Text(remotes.count == 1 ? remotes[0].name : "\(remotes.count) remotes")
                                .font(.system(size: 11.5))
                        }
                        .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .help("Manage VPS remotes")
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
        }
    }

    // MARK: Keyboard Navigation

    private func moveSelection(_ delta: Int) -> KeyPress.Result {
        let count = filteredProfiles.count
        guard count > 0 else { return .ignored }
        if selectedIndex < 0 {
            selectedIndex = delta > 0 ? 0 : count - 1
        } else {
            selectedIndex = (selectedIndex + delta + count) % count
        }
        return .handled
    }

    private func activateSelection() -> KeyPress.Result {
        let list = filteredProfiles
        guard selectedIndex >= 0 && selectedIndex < list.count else { return .ignored }
        let p = list[selectedIndex]
        if p.isExpired {
            store.startRenewAccount(store.selectedProvider.rawValue, p)
        } else if !p.active {
            Task { await store.use(store.selectedProvider.rawValue, p) }
        }
        return .handled
    }
}
