import AppKit
import Foundation

/// Loads `dial tokens --json` and runs token commands. The live refresh runs
/// only while the dashboard is actually on screen; in the background a
/// low-priority sync every ~30 minutes keeps the history complete.
@MainActor
final class TokenStore: ObservableObject {
    @Published var dashboard: TokenDashboard?
    @Published var loading = false
    @Published var syncing = false
    @Published var syncText: String?
    @Published var lastError: String?
    @Published var settings: TokSettings?
    @Published var updatedAt: Date?
    /// Background tracking (on unless turned off in Data).
    @Published private(set) var backgroundOn = UserDefaults.standard.object(forKey: Keys.background) as? Bool ?? true
    /// When logs, servers and APIs were last read (survives relaunches).
    @Published private(set) var lastChecked = UserDefaults.standard.object(forKey: Keys.lastSync) as? Date

    /// Called with a message for the window's toast.
    var onToast: ((String, Bool) -> Void)?

    private var timer: Timer?
    private var visible = 0
    private var syncHandle: DialClient.StreamHandle?
    private var generation = 0
    private var activity: NSBackgroundActivityScheduler?
    private var backgroundRunning = false
    private var releaseTask: Task<Void, Never>?
    private weak var window: NSWindow?
    private var occlusionObserver: NSObjectProtocol?

    private static let liveInterval: TimeInterval = 20
    private static let syncInterval: TimeInterval = 15 * 60
    static let backgroundInterval: TimeInterval = 30 * 60
    /// How long a closed dashboard stays in memory.
    private static let keepAfterClose: UInt64 = 180

    private enum Keys {
        static let background = "tokens.background"
        static let lastSync = "tokens.lastSync"
    }

    // MARK: Lifecycle

    func appear() {
        visible += 1
        guard visible == 1 else { return }
        releaseTask?.cancel()
        releaseTask = nil
        Task {
            if dashboard == nil { await load(cached: true) }
            if isStale(Self.syncInterval) {
                sync(auto: true)
            } else {
                await load(cached: false)
            }
        }
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: Self.liveInterval, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
        timer?.tolerance = 5
    }

    func disappear() {
        visible = max(visible - 1, 0)
        guard visible == 0 else { return }
        timer?.invalidate()
        timer = nil
        // Free the dashboard a while after the window closes; reopening reads
        // it back from the index in about a tenth of a second.
        releaseTask?.cancel()
        releaseTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: Self.keepAfterClose * 1_000_000_000)
            guard let self, !Task.isCancelled, self.visible == 0 else { return }
            self.dashboard = nil
            self.updatedAt = nil
        }
    }

    /// The window showing the dashboard, so refreshes pause while it's hidden.
    func attach(window: NSWindow?) {
        guard window !== self.window else { return }
        if let o = occlusionObserver {
            NotificationCenter.default.removeObserver(o)
            occlusionObserver = nil
        }
        self.window = window
        guard let window else { return }
        occlusionObserver = NotificationCenter.default.addObserver(
            forName: NSWindow.didChangeOcclusionStateNotification, object: window, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.occlusionChanged() }
        }
    }

    /// False while the window is minimized, covered, on another Space or the
    /// display sleeps.
    private var onScreen: Bool { window?.occlusionState.contains(.visible) ?? true }

    private func tick() {
        guard visible > 0, onScreen, !syncing, !backgroundRunning else { return }
        if isStale(Self.syncInterval) {
            sync(auto: true)
        } else {
            Task { await load(cached: false) }
        }
    }

    private func occlusionChanged() {
        // Back on screen after missing a refresh: catch up now.
        guard visible > 0, onScreen, let at = updatedAt, Date().timeIntervalSince(at) > Self.liveInterval else { return }
        tick()
    }

    private func isStale(_ age: TimeInterval) -> Bool {
        lastChecked.map { Date().timeIntervalSince($0) > age } ?? true
    }

    private func markChecked() {
        let now = Date()
        lastChecked = now
        UserDefaults.standard.set(now, forKey: Keys.lastSync)
    }

    // MARK: Background tracking

    /// Reads new logs, servers and connected APIs about every 30 minutes
    /// while Dial runs, window or not. macOS picks the moment and holds the
    /// work back on low battery, under thermal pressure or heavy use; dial
    /// itself runs at background priority and exits when done.
    func startBackground() {
        activity?.invalidate()
        activity = nil
        guard backgroundOn else { return }
        let a = NSBackgroundActivityScheduler(identifier: (Bundle.main.bundleIdentifier ?? "dial") + ".tokens-sync")
        a.repeats = true
        a.interval = Self.backgroundInterval
        a.tolerance = Self.backgroundInterval / 2
        a.qualityOfService = .background
        a.schedule { [weak self] done in
            Task { @MainActor in
                await self?.backgroundSync()
                done(.finished)
            }
        }
        activity = a
        // Catch up shortly after launch if the Mac was off or Dial wasn't running.
        if isStale(Self.backgroundInterval) {
            Task { [weak self] in
                try? await Task.sleep(nanoseconds: 60 * 1_000_000_000)
                await self?.backgroundSync()
            }
        }
    }

    func setBackground(_ on: Bool) {
        backgroundOn = on
        UserDefaults.standard.set(on, forKey: Keys.background)
        startBackground()
    }

    private func backgroundSync() async {
        // Skip when a sync ran in the last 10 minutes (the dashboard was open).
        guard backgroundOn, !syncing, !backgroundRunning, isStale(Self.backgroundInterval / 3) else { return }
        backgroundRunning = true
        defer { backgroundRunning = false }
        _ = try? await DialClient.run(["tokens", "sync", "--background"], timeout: 600, qos: .background)
        markChecked()
        if visible > 0 { await load(cached: true) }
    }

    // MARK: Loading

    func load(cached: Bool) async {
        generation &+= 1
        let gen = generation
        if dashboard == nil { loading = true }
        defer { if gen == generation { loading = false } }
        var args = ["tokens", "--json"]
        if cached { args.append("--cached") }
        do {
            let d = try await DialClient.decode(TokenDashboard.self, args, timeout: 120)
            guard gen == generation else { return }
            dashboard = d
            updatedAt = Date()
            lastError = nil
        } catch {
            guard gen == generation else { return }
            if dashboard == nil { lastError = error.localizedDescription }
        }
    }

    /// Re-reads every log, pulls servers and connected APIs, then reloads.
    /// Automatic syncs call the providers' APIs at most hourly.
    func sync(full: Bool = false, auto: Bool = false) {
        guard !syncing, !backgroundRunning else { return }
        syncing = true
        syncText = full ? "Rebuilding the token index…" : "Reading logs…"
        var args = ["tokens", "sync"]
        if full { args.append("--full") }
        if auto { args.append("--background") }
        syncHandle = DialClient.startStream(args, onEvent: { [weak self] ev in
            guard let self else { return }
            switch ev.event {
            case "status":
                if let m = ev.message { self.syncText = m }
            case "done":
                if ev.ok == false, let e = ev.error ?? ev.message { self.onToast?(e, false) }
            default:
                break
            }
        }, onExit: { [weak self] _, _ in
            guard let self else { return }
            self.syncing = false
            self.syncText = nil
            self.syncHandle = nil
            self.markChecked()
            Task { await self.load(cached: true) }
        })
    }

    // MARK: Settings & commands

    func loadSettings() async {
        settings = try? await DialClient.decode(TokSettings.self, ["tokens", "settings", "--json"], timeout: 30)
    }

    @discardableResult
    private func command(_ args: [String], stdin: Data? = nil, ok: String? = nil, reload: Bool = true, timeout: TimeInterval = 60) async -> Bool {
        do {
            let data = try await DialClient.run(args + ["--json"], stdin: stdin, timeout: timeout)
            if let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any], obj["ok"] as? Bool == false {
                let errs = (obj["errors"] as? [String])?.joined(separator: "; ")
                throw DialClient.Failure(message: errs ?? (obj["error"] as? String) ?? "dial reported a failure")
            }
            if let ok { onToast?(ok, true) }
            if reload {
                await loadSettings()
                await load(cached: true)
            }
            return true
        } catch {
            onToast?(error.localizedDescription, false)
            return false
        }
    }

    func setCurrency(_ c: String) async {
        await command(["tokens", "settings", "--currency", c])
    }

    func setIncludeServers(_ on: Bool) async {
        await command(["tokens", "settings", "--remotes", on ? "on" : "off"])
    }

    func setPlan(account: String, name: String, price: Double, currency: String, since: String?, until: String?) async {
        var args = ["tokens", "plan", account, "--name", name, "--price", String(price), "--currency", currency]
        if let since, !since.isEmpty { args += ["--since", since] }
        if let until, !until.isEmpty { args += ["--until", until] }
        await command(args, ok: "Saved plan")
    }

    func setNoPlan(account: String) async {
        await command(["tokens", "plan", account, "--none"], ok: "Marked as no subscription")
    }

    func resetPlan(account: String) async {
        await command(["tokens", "plan", account, "--reset"], ok: "Back to the detected plan")
    }

    func setLabel(account: String, label: String) async {
        await command(["tokens", "label", account, label], ok: "Renamed")
    }

    func assign(platform: String, to account: String?) async {
        await command(["tokens", "assign", platform, account ?? "none"], ok: account == nil ? "Kept separate" : "Assigned")
    }

    func connect(provider: String, key: String) async -> Bool {
        await command(["tokens", "connect", provider], stdin: Data(key.utf8),
                      ok: "Connected and downloaded the usage history", timeout: 300)
    }

    func disconnect(provider: String) async {
        await command(["tokens", "disconnect", provider], ok: "Disconnected")
    }

    func importCSV() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.commaSeparatedText, .plainText]
        panel.allowsMultipleSelection = false
        panel.message = "Choose a spend report exported from claude.ai (Analytics › Export)."
        panel.prompt = "Import"
        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task { await command(["tokens", "import-csv", url.path], ok: "Imported \(url.lastPathComponent)") }
    }

    func removeImport(_ id: String) async {
        await command(["tokens", "imports", "rm", id], ok: "Removed import")
    }

    func exportCSV() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.commaSeparatedText]
        panel.nameFieldStringValue = "dial-tokens.csv"
        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task {
            do {
                let data = try await DialClient.run(["tokens", "export", "--cached"], timeout: 60)
                try data.write(to: url, options: .atomic)
                onToast?("Exported \(url.lastPathComponent)", true)
            } catch {
                onToast?(error.localizedDescription, false)
            }
        }
    }
}
