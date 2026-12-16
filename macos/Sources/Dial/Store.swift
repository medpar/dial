import AppKit
import Foundation
import SwiftUI

enum BarReadout: String, CaseIterable, Identifiable {
    case none, peak, all, activeName
    var id: String { rawValue }
    var label: String {
        switch self {
        case .none: return "Icon only"
        case .peak: return "Highest %"
        case .all: return "All active %"
        case .activeName: return "Active account"
        }
    }
}

enum ManagerSection: Hashable {
    case provider(ProviderKind)
    case remotes
    case windows
    case health
    case settings
}

/// Active native task running via `--stream-json` (add account, renew, Claude
/// Desktop sign-in, seed VPS, install dial on VPS).
@MainActor
final class StreamTaskState: ObservableObject, Identifiable {
    let id = UUID()
    let title: String
    let subtitle: String
    let provider: ProviderKind?
    @Published var statusText: String
    @Published var url: String?
    @Published var code: String?
    @Published var promptLabel: String?
    @Published var isSecretPrompt = false
    @Published var submittedFeedback: String?
    @Published var logs: [String] = []
    @Published var running = true
    @Published var succeeded = false
    @Published var errorText: String?
    @Published var allowCodeInput: Bool
    var handle: DialClient.StreamHandle?
    var onComplete: (() -> Void)?

    init(title: String, subtitle: String, provider: ProviderKind? = nil, allowCodeInput: Bool = false) {
        self.title = title
        self.subtitle = subtitle
        self.provider = provider
        self.statusText = "Starting…"
        self.allowCodeInput = allowCodeInput
    }

    func cancel() {
        handle?.cancel()
    }

    func sendCode(_ value: String) {
        let payload = isSecretPrompt
            ? value.trimmingCharacters(in: .newlines)
            : value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !payload.isEmpty else { return }
        handle?.sendLine(payload)
        logs.append(isSecretPrompt ? "› submitted password" : "› submitted response")
        submittedFeedback = "Sent — waiting for confirmation…"
        isSecretPrompt = false
    }
}

/// Central @MainActor app state. Uses a monotonic generation counter so stale
/// background refreshes can never overwrite a newer post-switch snapshot.
@MainActor
final class Store: ObservableObject {
    @Published var status: DialStatus?
    @Published var loading = false
    @Published var busyRef: String?
    @Published var toast: Toast?
    @Published var lastError: String?
    @Published var selectedProvider: ProviderKind = .claude
    @Published var managerSection: ManagerSection = .provider(.claude)
    @Published var activeTask: StreamTaskState?

    @Published var remoteChecks: [RemoteCheck] = []
    @Published var remotesLoading = false
    @Published var discoveredHosts: [DiscoveredHost] = []
    @Published var doctor: DoctorReport?
    @Published var doctorLoading = false

    struct Toast: Identifiable, Equatable {
        let id = UUID()
        var text: String
        var ok: Bool
    }

    var onChange: (() -> Void)?
    var closePopover: (() -> Void)?
    var openManagerWindow: ((ManagerSection?) -> Void)?

    @AppStorage("refreshMinutes") var refreshMinutes: Int = 5
    @AppStorage("barReadout") var barReadoutRaw: String = BarReadout.none.rawValue
    @AppStorage("compactMode") var compactMode: Bool = false

    var barReadout: BarReadout {
        get { BarReadout(rawValue: barReadoutRaw) ?? .none }
        set { barReadoutRaw = newValue.rawValue; onChange?() }
    }

    private var timer: Timer?
    private var keepAliveTimer: Timer?
    private var watcher: FileWatcher?
    private var loadGeneration: UInt64 = 0
    private var activeLoadTask: Task<Void, Never>?
    private var hasPickedInitialTab = false

    func start() {
        let env = ProcessInfo.processInfo.environment
        let home = NSHomeDirectory()
        let codexHome = env["CODEX_HOME"] ?? "\(home)/.codex"
        let claudeData = env["DIAL_CLAUDE_DESKTOP_DATA"] ?? "\(home)/Library/Application Support/Claude"
        let geminiDir = env["DIAL_GEMINI_DIR"] ?? "\(home)/.gemini"
        let claudeGlobal = env["CLAUDE_CONFIG_DIR"].map { "\($0)/.claude.json" } ?? "\(home)/.claude.json"

        watcher = FileWatcher(
            paths: [
                "\(codexHome)/auth.json",
                "\(claudeData)/config.json",
                "\(geminiDir)/antigravity-unified-session",
                claudeGlobal,
            ],
            debounce: 1.8
        ) { [weak self] in
            Task { @MainActor in
                _ = try? await DialClient.run(["follow", "--json"], timeout: 60)
                await self?.load(refresh: false)
            }
        }

        Task {
            await load(refresh: false)
            await load(refresh: true)
            // Catch up keep-alive shortly after launch (in case the Mac slept).
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            await runKeepAlive(silent: true)
        }
        schedule()
        scheduleKeepAlive()
    }

    func handleWake() {
        Task {
            await runKeepAlive(silent: true)
            await load(refresh: true)
        }
    }

    func schedule() {
        timer?.invalidate()
        let interval = TimeInterval(max(refreshMinutes, 1) * 60)
        timer = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { [weak self] _ in
            Task { await self?.load(refresh: true) }
        }
        timer?.tolerance = interval * 0.2
    }

    func scheduleKeepAlive() {
        keepAliveTimer?.invalidate()
        let hours = max(status?.config.keepaliveHours ?? 3, 1)
        let interval = TimeInterval(hours * 3600)
        keepAliveTimer = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { [weak self] _ in
            Task { await self?.runKeepAlive(silent: true) }
        }
        keepAliveTimer?.tolerance = 600
    }

    func load(refresh: Bool, force: Bool = false) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        if refresh || force {
            activeLoadTask?.cancel()
            loading = true
        }
        let task = Task<Void, Never> { @MainActor in
            defer {
                if (refresh || force) && self.loadGeneration == gen {
                    self.loading = false
                }
            }
            do {
                let st = try await DialClient.status(refresh: refresh, force: force)
                guard !Task.isCancelled, gen >= self.loadGeneration else { return }
                self.status = st
                self.lastError = nil
                if !self.hasPickedInitialTab {
                    self.hasPickedInitialTab = true
                    if let first = st.providers.first(where: { !$0.profiles.isEmpty || $0.liveState == "unsaved" }),
                       let kind = ProviderKind(rawValue: first.provider) {
                        self.selectedProvider = kind
                        self.managerSection = .provider(kind)
                    }
                }
            } catch {
                guard !Task.isCancelled, gen >= self.loadGeneration else { return }
                if self.status == nil {
                    self.lastError = error.localizedDescription
                }
            }
            self.onChange?()
        }
        if refresh || force { activeLoadTask = task }
        await task.value
    }

    // MARK: Switching & Desktop

    func use(_ provider: String, _ p: ProfileStatus, flags: [String]? = nil) async {
        busyRef = "\(provider):\(p.id)"
        defer { busyRef = nil }
        let resolvedFlags: [String]
        if let flags {
            resolvedFlags = flags
        } else if provider == "claude" {
            switch status?.config.claudeClickAction ?? "cli_and_focus" {
            case "cli_only": resolvedFlags = ["--cli"]
            case "cli_and_show": resolvedFlags = ["--show"]
            default: resolvedFlags = ["--focus"]
            }
        } else {
            resolvedFlags = []
        }
        do {
            let r = try await DialClient.use(provider, p.id, flags: resolvedFlags)
            var parts: [String] = []
            if r.cli == "ok" { parts.append("CLI") }
            if r.desktop.hasPrefix("ok") { parts.append(provider == "claude" ? "window" : "app") }
            for s in r.remotes ?? [] where s.ok { parts.append(s.remote) }
            var text = parts.isEmpty ? "Switched to \(r.label)" : "\(r.label) · \(parts.joined(separator: " + "))"
            var ok = r.ok
            if r.cli != "ok" && r.cli != "skipped" {
                text = r.cli; ok = false
            } else if r.pendingReload == true {
                text = "Switched \(r.label) — reload Antigravity when ready"
            } else if !r.desktop.hasPrefix("ok") && !r.desktop.hasPrefix("skipped") && !r.desktop.isEmpty {
                text += " · \(r.desktop)"; ok = false
            }
            if let bad = r.remotes?.first(where: { !$0.ok }) {
                text += " · \(bad.message ?? bad.remote)"
                if ok { ok = false }
            }
            if let w = r.warnings?.first { text += " · \(w)" }
            showToast(text, ok: ok)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
        Task { await load(refresh: true) }
    }

    func useBest(_ provider: String) async {
        busyRef = "\(provider):__best__"
        defer { busyRef = nil }
        do {
            let flags = provider == "claude" ? ["--focus"] : []
            let r = try await DialClient.best(provider, flags: flags)
            showToast(r.ok ? "Best: \(r.label)" : r.cli, ok: r.ok)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
    }

    func reloadAntigravity(includeCLI: Bool = false) async {
        busyRef = "antigravity:__reload__"
        defer { busyRef = nil }
        do {
            let r = try await DialClient.reload("antigravity", includeCLI: includeCLI)
            showToast(r.ok ? "Reloaded Antigravity" : (r.message ?? "Reload failed"), ok: r.ok)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
    }

    func focusOrOpen(_ provider: String, _ p: ProfileStatus) async {
        busyRef = "\(provider):\(p.id)"
        defer { busyRef = nil }
        do {
            let w = try await DialClient.whereIs(provider, p.id)
            if w.running, let pid = w.pid {
                closePopover?()
                Activator.activate(pid: pid)
            } else {
                let r = try await DialClient.show(provider, p.id)
                if r.ok {
                    closePopover?()
                } else {
                    showToast(r.message ?? "Could not open window", ok: false)
                }
            }
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
    }

    func makeClaudeMain(_ p: ProfileStatus) async {
        await use("claude", p, flags: ["--desktop", "--no-remote"])
    }

    func closeWindow(_ provider: String, _ p: ProfileStatus) async {
        busyRef = "\(provider):\(p.id)"
        defer { busyRef = nil }
        do {
            let r = try await DialClient.closeWindow(provider, p.id)
            showToast(r.ok ? "Closed \(p.label) window" : (r.message ?? "Failed"), ok: r.ok)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
    }

    func openTerminalSession(_ provider: String, _ p: ProfileStatus) {
        let pref = status?.config.preferredTerminal ?? "Terminal"
        closePopover?()
        TerminalLauncher.openSession(args: ["run", "\(provider):\(p.id)"], title: "\(provider)-\(p.id)", preferred: pref)
    }

    // MARK: Account Management

    func importCurrentLogins() async {
        do {
            let data = try await DialClient.run(["import", "--json"])
            let items = (try? JSONSerialization.jsonObject(with: data) as? [[String: Any]]) ?? []
            let created = items.filter { ($0["created"] as? Bool) == true }.count
            let msg = created > 0 ? "Imported \(created) new account\(created == 1 ? "" : "s")" : "All active logins are already saved"
            showToast(msg, ok: true)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: true)
    }

    func editAccount(_ provider: String, _ id: String, label: String? = nil, note: String? = nil, pin: Bool? = nil, color: String? = nil) async {
        var args = ["edit", "\(provider):\(id)", "--json"]
        if let label { args += ["--label", label] }
        if let note { args += ["--note", note] }
        if let color { args += ["--color", color] }
        if let pin { args.append(pin ? "--pin" : "--unpin") }
        do {
            _ = try await DialClient.run(args)
            showToast("Saved changes", ok: true)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
    }

    func setCooldown(_ provider: String, _ id: String, value: String) async {
        do {
            _ = try await DialClient.run(["cooldown", "\(provider):\(id)", value, "--json"])
            showToast(value == "clear" ? "Resumed account" : "Paused account", ok: true)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
    }

    func removeAccount(_ provider: String, _ p: ProfileStatus) async {
        do {
            _ = try await DialClient.run(["rm", "\(provider):\(p.id)", "-y", "--json"])
            showToast("Removed \(p.label)", ok: true)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
    }

    func pruneExpired(allNow: Bool = false) async {
        var args = ["prune", "--json"]
        if allNow { args.append("--all") }
        do {
            let data = try await DialClient.run(args)
            let obj = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
            let count = (obj["pruned"] as? [[String: Any]])?.count ?? 0
            showToast(count > 0 ? "Removed \(count) expired account\(count == 1 ? "" : "s")" : "No expired accounts to remove", ok: true)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
    }

    func runKeepAlive(silent: Bool = false) async {
        do {
            let data = try await DialClient.run(["keepalive", "--json"], timeout: 180)
            if !silent {
                let obj = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
                let ref = (obj["refreshed"] as? [String])?.count ?? 0
                let pr = (obj["pruned"] as? [[String: Any]])?.count ?? 0
                var parts: [String] = []
                if ref > 0 { parts.append("refreshed \(ref)") }
                if pr > 0 { parts.append("removed \(pr) expired") }
                showToast(parts.isEmpty ? "All logins are fresh" : "Keep-alive: " + parts.joined(separator: ", "), ok: true)
            }
            await load(refresh: false)
        } catch {
            if !silent { showToast(error.localizedDescription, ok: false) }
        }
    }

    func updateConfig(_ key: String, value: String) async {
        do {
            _ = try await DialClient.run(["config", key, value, "--json"])
            await load(refresh: false)
            if key == "keepalive_hours" { scheduleKeepAlive() }
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
    }

    // MARK: Remotes & Doctor

    func refreshRemotes() async {
        remotesLoading = true
        defer { remotesLoading = false }
        async let checks = try? DialClient.remoteChecks()
        async let hosts = try? DialClient.discoverSSH()
        if let c = await checks { remoteChecks = c }
        if let h = await hosts { discoveredHosts = h }
    }

    func addRemote(name: String, ssh: String, providers: [String], auto: Bool, dialPath: String) async -> Bool {
        var args = ["remote", "add", name, ssh, "--json"]
        if !auto { args.append("--manual") }
        if !providers.isEmpty { args += ["--providers", providers.joined(separator: ",")] }
        if !dialPath.isEmpty { args += ["--dial", dialPath] }
        do {
            _ = try await DialClient.run(args, timeout: 30)
            showToast("Saved remote \(name)", ok: true)
            await load(refresh: false)
            await refreshRemotes()
            return true
        } catch {
            showToast(error.localizedDescription, ok: false)
            return false
        }
    }

    func removeRemote(_ name: String) async {
        do {
            _ = try await DialClient.run(["remote", "rm", name, "--json"])
            showToast("Removed remote \(name)", ok: true)
            await load(refresh: false)
            await refreshRemotes()
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
    }

    func syncRemote(_ name: String? = nil) async {
        var args = ["remote", "sync", "--json"]
        if let name { args.append(name) }
        do {
            _ = try await DialClient.run(args, timeout: 60)
            showToast(name.map { "Synced \($0)" } ?? "Synced all remotes", ok: true)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
        await refreshRemotes()
    }

    func remoteUse(_ remoteName: String, provider: String, id: String) async {
        do {
            let res = try await DialClient.decode(SyncResult.self, ["remote", "use", remoteName, "\(provider):\(id)", "--json"], timeout: 45)
            showToast(res.ok ? "\(remoteName) → \(res.message ?? id)" : (res.message ?? "Failed"), ok: res.ok)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await load(refresh: false)
        await refreshRemotes()
    }

    func remoteShare(_ remoteName: String, provider: String, id: String) async {
        do {
            _ = try await DialClient.run(["remote", "seed", remoteName, "\(provider):\(id)", "--share", "--json"], timeout: 45)
            showToast("Shared login to \(remoteName)", ok: true)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await refreshRemotes()
    }

    func remoteRemoveAccount(_ remoteName: String, provider: String, key: String) async {
        do {
            _ = try await DialClient.run(["remote", "rm-account", remoteName, provider, key, "--json"], timeout: 30)
            showToast("Removed account from \(remoteName)", ok: true)
        } catch {
            showToast(error.localizedDescription, ok: false)
        }
        await refreshRemotes()
    }

    func refreshDoctor(includeRemotes: Bool = false) async {
        doctorLoading = true
        defer { doctorLoading = false }
        doctor = try? await DialClient.doctor(includeRemotes: includeRemotes)
    }

    // MARK: Native Streaming Flows (Zero Terminal!)

    func launchStream(
        title: String,
        subtitle: String,
        provider: ProviderKind? = nil,
        args: [String],
        allowCodeInput: Bool = false,
        openManager: Bool = true,
        after: (() -> Void)? = nil
    ) {
        let task = StreamTaskState(title: title, subtitle: subtitle, provider: provider, allowCodeInput: allowCodeInput)
        task.onComplete = after
        if openManager {
            closePopover?()
            openManagerWindow?(provider.map { .provider($0) })
            // Wait a beat so a newly created manager window (or a dismissing
            // AddAccountSheet) finishes becoming key before attaching the sheet.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.12) { [weak self, weak task] in
                guard let self, let task else { return }
                self.activeTask = task
            }
        } else {
            activeTask = task
        }
        task.handle = DialClient.startStream(args) { [weak task] ev in
            guard let task else { return }
            switch ev.event {
            case "status":
                if let m = ev.message, !m.isEmpty {
                    task.statusText = m
                    task.submittedFeedback = nil
                }
            case "url":
                if let u = ev.url, !u.isEmpty { task.url = u }
            case "code":
                if let c = ev.code, !c.isEmpty { task.code = c }
            case "prompt":
                task.allowCodeInput = true
                if let t = ev.text, !t.isEmpty { task.promptLabel = t }
                task.isSecretPrompt = ev.secret == true
                task.submittedFeedback = nil
            case "log":
                if let t = ev.text, !t.isEmpty {
                    task.logs.append(t)
                    if task.logs.count > 200 { task.logs.removeFirst(task.logs.count - 200) }
                }
            case "done":
                task.running = false
                task.submittedFeedback = nil
                task.succeeded = ev.ok == true
                if task.succeeded {
                    task.statusText = ev.message ?? "Done"
                } else {
                    task.errorText = ev.error ?? "Operation failed"
                    task.statusText = "Failed"
                }
            default:
                break
            }
        } onExit: { [weak self, weak task] code, cancelled in
            guard let task else { return }
            if task.running {
                task.running = false
                task.submittedFeedback = nil
                if cancelled {
                    task.errorText = "Cancelled"
                    task.statusText = "Cancelled"
                } else if code == 0 {
                    task.succeeded = true
                    task.statusText = "Done"
                } else {
                    task.errorText = "Exited with status \(code)"
                    task.statusText = "Failed"
                }
            }
            if task.succeeded {
                task.onComplete?()
                Task { @MainActor in
                    await self?.load(refresh: true)
                }
            }
        }
    }

    func startAddAccount(_ kind: ProviderKind, label: String = "", device: Bool = false, noBrowser: Bool = false) {
        var args = ["add", kind.rawValue]
        if !label.isEmpty { args += ["--label", label] }
        if device { args.append("--device") }
        if noBrowser { args.append("--no-browser") }
        launchStream(
            title: "Add \(kind.title) Account",
            subtitle: "Your current login stays untouched. Complete sign-in in your browser or paste the redirect link / code below.",
            provider: kind,
            args: args,
            allowCodeInput: true
        )
    }

    func startRenewAccount(_ provider: String, _ p: ProfileStatus) {
        let kind = Theme.kind(provider)
        launchStream(
            title: "Renew \(p.label)",
            subtitle: "Sign back in as \(p.email ?? p.label) in your browser or paste the redirect link / code below.",
            provider: kind,
            args: ["login", "\(provider):\(p.id)"],
            allowCodeInput: true
        )
    }

    func startClaudeDesktopSignin(forProfile p: ProfileStatus? = nil) {
        let args = p.map { ["desktop", "login", "claude:\($0.id)"] } ?? ["desktop", "add", "claude"]
        let title = p.map { "Sign \($0.label) into Claude Desktop" } ?? "Add Claude Desktop Account"
        launchStream(
            title: title,
            subtitle: "Dial temporarily closes Claude windows so the sign-in lands in the right window, then reopens them automatically.",
            provider: .claude,
            args: args
        )
    }

    func startSeedRemote(_ remoteName: String, accountRef: String, displayName: String, activate: Bool = false) {
        var args = ["remote", "seed", remoteName, accountRef]
        if activate { args.append("--activate") }
        launchStream(
            title: "Set up \(displayName) on \(remoteName)",
            subtitle: "Mints a separate login for this VPS so its tokens never collide with your Mac.",
            args: args,
            allowCodeInput: true
        ) { [weak self] in
            Task { @MainActor in await self?.refreshRemotes() }
        }
    }

    func startSeedAllMissing(_ remoteName: String) {
        launchStream(
            title: "Set up missing accounts on \(remoteName)",
            subtitle: "Each missing or expired account gets its own independent browser sign-in.",
            args: ["remote", "seed", remoteName, "--all"],
            allowCodeInput: true
        ) { [weak self] in
            Task { @MainActor in await self?.refreshRemotes() }
        }
    }

    func startInstallRemote(_ remoteName: String) {
        launchStream(
            title: "Install Dial on \(remoteName)",
            subtitle: "Downloads the latest Linux binary over SSH and sets up a 3-hourly keep-alive cron.",
            args: ["remote", "install", remoteName]
        ) { [weak self] in
            Task { @MainActor in await self?.refreshRemotes() }
        }
    }

    // MARK: Helpers

    func showToast(_ text: String, ok: Bool) {
        let t = Toast(text: text, ok: ok)
        toast = t
        DispatchQueue.main.asyncAfter(deadline: .now() + (ok ? 3.5 : 8)) { [weak self] in
            if self?.toast == t { self?.toast = nil }
        }
    }

    func activePeak(_ provider: String) -> Double? {
        status?.provider(provider)?.activeProfile?.maxUsed
    }
}
