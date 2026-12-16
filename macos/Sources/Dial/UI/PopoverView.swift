import AppKit
import SwiftUI

/// Menu bar popover: provider tabs, every account as a card with its usage,
/// and quick actions. Same layout as before, refreshed.
struct PopoverView: View {
    @ObservedObject var store: Store
    var openWindow: (ManagerSection?) -> Void
    var openSettings: () -> Void
    var quit: () -> Void

    @State private var searchText = ""
    @State private var showSearch = false
    @State private var focusToken = 0
    /// The popover itself takes keyboard focus on open, so arrows and Return
    /// work at once and no button wears a focus ring it didn't ask for.
    @FocusState private var rootFocused: Bool
    @State private var selectedIndex: Int = -1
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var kind: ProviderKind { store.selectedProvider }
    private var currentProvider: ProviderStatus? { store.status?.provider(kind.rawValue) }
    private var currentDesktop: DesktopStatus? { store.status?.desktop(kind) }

    private var filteredProfiles: [ProfileStatus] {
        let all = currentProvider?.profiles ?? []
        let q = searchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return all }
        return all.filter { p in
            [p.label, p.email, p.org, p.plan, p.note].contains { $0?.lowercased().contains(q) == true }
        }
    }

    private var shouldShowSearch: Bool {
        showSearch || !searchText.isEmpty
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider().opacity(0.6)

            if let st = store.status {
                providerTabs(st)
                contentArea(st)
                footer(st)
            } else if let err = store.lastError {
                VStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle")
                        .font(.system(size: 22))
                        .foregroundStyle(Level.caution)
                    Text("Dial can't load your accounts")
                        .font(TypeScale.bodyStrong)
                    Text(err)
                        .font(TypeScale.small)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .lineLimit(4)
                    Button("Try Again") { Task { await store.load(refresh: false) } }
                }
                .padding(28)
            } else {
                ProgressView()
                    .controlSize(.small)
                    .frame(maxWidth: .infinity)
                    .padding(40)
            }
        }
        .frame(width: 444)
        .background(shortcuts)
        .onChange(of: store.selectedProvider) { _, _ in
            searchText = ""
            selectedIndex = -1
        }
        .focusable()
        .focusEffectDisabled()
        .focused($rootFocused)
        .onAppear { rootFocused = true }
        .onKeyPress(.downArrow) { moveSelection(1) }
        .onKeyPress(.upArrow) { moveSelection(-1) }
        .onKeyPress(.return) { activateSelection() }
        .onKeyPress(.escape) { escape() }
    }

    // MARK: Header

    private var header: some View {
        HStack(spacing: 8) {
            Text("Dial")
                .font(.system(size: 14, weight: .semibold))
                .tracking(-0.2)

            if let st = store.status {
                Text(store.loading ? "Updating…" : "Updated \(Fmt.ago(st.generatedAt))")
                    .font(TypeScale.small)
                    .monospacedDigit()
                    .foregroundStyle(.tertiary)
                    .contentTransition(.opacity)
            }

            Spacer()

            HStack(spacing: 2) {
                IconButton(
                    symbol: store.compactMode ? "rectangle.grid.1x2" : "list.bullet",
                    help: store.compactMode ? "Show cards" : "Show compact list"
                ) { store.compactMode.toggle() }

                IconButton(symbol: "magnifyingglass", help: "Search accounts (⌘F)") { toggleSearch() }

                IconButton(symbol: "arrow.clockwise", help: "Refresh usage (⌘R)") { refresh() }
                    .rotationEffect(.degrees(store.loading && !reduceMotion ? 360 : 0))
                    .animation(store.loading && !reduceMotion ? .linear(duration: 0.9).repeatForever(autoreverses: false) : .default, value: store.loading)
            }

            Button("Manage") { openWindow(.provider(kind)) }
                .controlSize(.small)
                .help("Open the Dial window")

            Menu {
                headerMenu
            } label: {
                Image(systemName: "ellipsis.circle")
                    .font(.system(size: 14))
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("More")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    @ViewBuilder
    private var headerMenu: some View {
        if (currentProvider?.healthyCount ?? 0) >= 2 {
            Button("Switch to Least-Used Account") { useBest() }
            Divider()
        }
        Button("Save Current Logins") { Task { await store.importCurrentLogins() } }
        Button("Refresh All Logins Now") { Task { await store.runKeepAlive(silent: false) } }
        if let exp = store.status?.expiredProfiles, !exp.isEmpty {
            Button("Remove \(exp.count) Expired Account\(exp.count == 1 ? "" : "s")…") {
                guard Confirm.ask("Remove \(exp.count) expired account\(exp.count == 1 ? "" : "s")?",
                                  detail: "Dial forgets these logins. You can add them again later.",
                                  action: "Remove") else { return }
                Task { await store.pruneExpired(allNow: true) }
            }
        }
        Divider()
        Button("Servers…") { openWindow(.remotes) }
        Button("Activity…") { openWindow(.activity) }
        Button("Settings…", action: openSettings)
        Divider()
        Toggle("Open at Login", isOn: Binding(get: { LoginItem.enabled }, set: { LoginItem.set($0) }))
        Divider()
        Button("Quit Dial", action: quit)
    }

    // MARK: Provider tabs

    private func providerTabs(_ st: DialStatus) -> some View {
        HStack(spacing: 3) {
            ForEach(ProviderKind.allCases) { k in
                let ps = st.provider(k.rawValue)
                let count = ps?.profiles.count ?? 0
                let hasExpired = (ps?.expiredCount ?? 0) > 0
                let hasNotice = ps?.pendingReload == true || ps?.liveState == "unsaved"
                let isActive = store.selectedProvider == k

                Button {
                    store.selectedProvider = k
                } label: {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(ps?.active != nil ? k.accent : Color.secondary.opacity(0.3))
                            .frame(width: 7, height: 7)
                        Text(k.title)
                            .font(.system(size: 12, weight: isActive ? .semibold : .medium))
                            .foregroundStyle(isActive ? .primary : .secondary)
                        // The list already shows the open tab's state; the dot
                        // only points at another tab that needs you.
                        if isActive {
                            EmptyView()
                        } else if hasExpired {
                            Circle().fill(Level.caution).frame(width: 6, height: 6)
                                .help("An account needs to sign in again")
                        } else if hasNotice {
                            Circle().fill(Color.accentColor).frame(width: 6, height: 6)
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 6)
                    .background(
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(isActive ? (colorScheme == .dark ? Color.white.opacity(0.12) : Color.white) : Color.clear)
                            .shadow(color: isActive ? Color.black.opacity(colorScheme == .dark ? 0.3 : 0.08) : .clear, radius: 1.5, y: 0.5)
                    )
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(k.title), \(count) account\(count == 1 ? "" : "s")")
                .accessibilityAddTraits(isActive ? .isSelected : [])
            }
        }
        .padding(3)
        .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.primary.opacity(0.055)))
        .padding(.horizontal, 14)
        .padding(.top, 10)
        .padding(.bottom, 6)
    }

    // MARK: Content

    @ViewBuilder
    private func contentArea(_ st: DialStatus) -> some View {
        VStack(spacing: 8) {
            if shouldShowSearch {
                SearchField(
                    text: $searchText,
                    placeholder: "Search \(kind.title) accounts",
                    focusToken: focusToken,
                    onMove: { _ = moveSelection($0) },
                    onSubmit: { _ = activateSelection() },
                    onCancel: { _ = escape() }
                )
                .padding(.horizontal, 14)
                .padding(.top, 2)
            }

            if let ps = currentProvider {
                ProviderNotices(store: store, ps: ps)
                    .padding(.horizontal, 14)
            }

            let list = filteredProfiles
            if let ps = currentProvider, ps.profiles.isEmpty {
                emptyProviderView(ps)
            } else if list.isEmpty {
                VStack(spacing: 8) {
                    Text("No accounts match “\(searchText)”")
                        .font(TypeScale.body)
                        .foregroundStyle(.secondary)
                    Button("Clear Search") { searchText = "" }
                        .controlSize(.small)
                }
                .padding(.vertical, 28)
            } else {
                let rows = VStack(spacing: store.compactMode ? 3 : 6) {
                    ForEach(Array(list.enumerated()), id: \.element.id) { idx, p in
                        AccountRowView(
                            store: store,
                            provider: kind.rawValue,
                            profile: p,
                            desktopInstalled: currentDesktop?.installed ?? false,
                            compact: store.compactMode,
                            isSelected: idx == selectedIndex
                        ) {
                            openWindow(.account(provider: kind.rawValue, id: p.id))
                        }
                        .id(p.id)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 6)

                if list.count <= (store.compactMode ? 9 : 4) {
                    rows
                } else {
                    ScrollViewReader { proxy in
                        ScrollView { rows }
                            .scrollIndicators(.automatic)
                            .frame(height: store.compactMode ? 400 : 440)
                            .onChange(of: selectedIndex) { _, i in
                                if i >= 0 && i < list.count { proxy.scrollTo(list[i].id) }
                            }
                    }
                }
            }
        }
    }

    private func emptyProviderView(_ ps: ProviderStatus) -> some View {
        VStack(spacing: 12) {
            Image(systemName: kind.symbol)
                .font(.system(size: 26))
                .foregroundStyle(kind.accent)
            Text("No \(ps.displayName) accounts yet")
                .font(TypeScale.bodyStrong)
            Button("Add \(ps.displayName) Account") { store.startAddAccount(kind) }
                .buttonStyle(.borderedProminent)
                .tint(kind.accent)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 32)
    }

    // MARK: Footer

    private func footer(_ st: DialStatus) -> some View {
        VStack(spacing: 0) {
            if let t = store.toast {
                Divider().opacity(0.6)
                HStack(spacing: 8) {
                    Image(systemName: t.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .foregroundStyle(t.ok ? Color.green : Level.caution)
                        .font(.system(size: 12))
                    Text(t.text)
                        .font(TypeScale.small)
                        .lineLimit(2)
                        .textSelection(.enabled)
                    Spacer(minLength: 4)
                    Button {
                        store.toast = nil
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(.tertiary)
                    }
                    .buttonStyle(.plain)
                    .help("Dismiss")
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background((t.ok ? Color.green : Level.caution).opacity(0.07))
                .transition(.opacity)
            }

            Divider().opacity(0.6)
            HStack(spacing: 6) {
                Button {
                    store.startAddAccount(kind)
                } label: {
                    Label("Add \(kind.title)", systemImage: "plus")
                }
                .controlSize(.small)
                .help("Sign in to another \(kind.title) account (⌘N)")

                Spacer()

                let remotes = st.remotes ?? []
                if !remotes.isEmpty {
                    Button {
                        openWindow(.remotes)
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: "server.rack")
                                .font(.system(size: 10.5))
                            Circle()
                                .fill(st.hasRemoteIssue ? Level.caution : Color.green)
                                .frame(width: 6, height: 6)
                            Text(remotes.count == 1 ? remotes[0].name : "\(remotes.count) servers")
                                .font(TypeScale.small)
                        }
                        .foregroundStyle(.secondary)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help(st.hasRemoteIssue ? "A server needs attention" : "Servers are in sync")
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
        }
        .animation(Motion.quick(reduceMotion), value: store.toast)
    }

    /// Invisible buttons that own the popover's keyboard shortcuts.
    private var shortcuts: some View {
        ZStack {
            Button("Search") { toggleSearch() }.keyboardShortcut("f")
            Button("Refresh") { refresh() }.keyboardShortcut("r")
            Button("Add") { store.startAddAccount(kind) }.keyboardShortcut("n")
            Button("Settings") { openSettings() }.keyboardShortcut(",")
            Button("Quit") { quit() }.keyboardShortcut("q")
            Button("Best") { useBest() }.keyboardShortcut(.return, modifiers: .command)
            ForEach(Array(ProviderKind.allCases.enumerated()), id: \.element) { idx, k in
                Button(k.title) { store.selectedProvider = k }
                    .keyboardShortcut(KeyEquivalent(Character("\(idx + 1)")))
            }
        }
        .opacity(0)
        .frame(width: 0, height: 0)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    // MARK: Behavior

    private func toggleSearch() {
        showSearch.toggle()
        if showSearch { focusToken += 1 } else { searchText = "" }
    }

    private func refresh() {
        Task { await store.load(refresh: true, force: true) }
    }

    private func useBest() {
        guard (currentProvider?.healthyCount ?? 0) >= 2 else { return }
        Task { await store.useBest(kind.rawValue) }
    }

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
        let idx = selectedIndex >= 0 ? selectedIndex : (searchText.isEmpty ? -1 : 0)
        guard idx >= 0 && idx < list.count else { return .ignored }
        let p = list[idx]
        if p.isExpired {
            store.startRenewAccount(kind.rawValue, p)
        } else if !p.active {
            Task { await store.use(kind.rawValue, p) }
        }
        return .handled
    }

    private func escape() -> KeyPress.Result {
        if !searchText.isEmpty || showSearch {
            searchText = ""
            showSearch = false
            return .handled
        }
        store.closePopover?()
        return .handled
    }
}
