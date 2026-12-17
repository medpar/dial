import AppKit
import Foundation

/// Loads `dial tokens --json` and runs token commands. It refreshes only
/// while the dashboard is on screen: the local index costs ~0.1 s to update.
@MainActor
final class TokenStore: ObservableObject {
    @Published var dashboard: TokenDashboard?
    @Published var loading = false
    @Published var syncing = false
    @Published var syncText: String?
    @Published var lastError: String?
    @Published var settings: TokSettings?
    @Published var updatedAt: Date?

    /// Called with a message for the window's toast.
    var onToast: ((String, Bool) -> Void)?

    private var timer: Timer?
    private var visible = 0
    private var lastSync: Date?
    private var syncHandle: DialClient.StreamHandle?
    private var generation = 0

    private static let liveInterval: TimeInterval = 20
    private static let syncInterval: TimeInterval = 15 * 60

    // MARK: Lifecycle

    func appear() {
        visible += 1
        guard visible == 1 else { return }
        Task {
            if dashboard == nil { await load(cached: true) }
            if lastSync.map({ Date().timeIntervalSince($0) > Self.syncInterval }) ?? true {
                sync()
            } else {
                await load(cached: false)
            }
        }
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: Self.liveInterval, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self, !self.syncing else { return }
                if let last = self.lastSync, Date().timeIntervalSince(last) > Self.syncInterval {
                    self.sync()
                } else {
                    await self.load(cached: false)
                }
            }
        }
        timer?.tolerance = 4
    }

    func disappear() {
        visible = max(visible - 1, 0)
        guard visible == 0 else { return }
        timer?.invalidate()
        timer = nil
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
    func sync(full: Bool = false) {
        guard !syncing else { return }
        syncing = true
        syncText = full ? "Rebuilding the token index…" : "Reading logs…"
        var args = ["tokens", "sync"]
        if full { args.append("--full") }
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
            self.lastSync = Date()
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
