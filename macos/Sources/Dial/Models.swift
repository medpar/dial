import Foundation

struct DialStatus: Decodable, Equatable {
    var version: String
    var host: String
    var generatedAt: Date
    var pruneExpiredDays: Int
    var config: DialConfig
    var providers: [ProviderStatus]
    var desktop: DesktopInfo
    var remotes: [RemoteStatus]?
    var events: [ActivityEvent]?
    var warnings: [String]?

    func provider(_ name: String) -> ProviderStatus? {
        providers.first { $0.provider == name }
    }

    var expiredProfiles: [(provider: String, profile: ProfileStatus)] {
        providers.flatMap { ps in
            ps.profiles.filter(\.isExpired).map { (ps.provider, $0) }
        }
    }

    var hasRemoteIssue: Bool {
        (remotes ?? []).contains { r in
            Array(r.sync?.values ?? [:].values).contains { !$0.ok }
        }
    }
}

struct DialConfig: Codable, Equatable {
    var switchDesktop: Bool
    var restartApps: Bool
    var autoReloadAntigravity: Bool
    var claudeClickAction: String?
    var usageTTLSeconds: Int
    var refreshInactive: Bool
    var keepaliveHours: Int
    var pruneExpiredDays: Int
    var preferredTerminal: String?
    var autoImportExternal: Bool
}

struct ProviderStatus: Decodable, Identifiable, Equatable {
    var id: String { provider }
    var provider: String
    var displayName: String
    var active: String?
    var liveState: String // active | unsaved | signed_out | unidentified | env | error
    var liveEmail: String?
    var liveEnvVar: String?
    var liveError: String?
    var cliInstalled: Bool
    var runningCLIs: Int
    var pendingReload: Bool?
    var profiles: [ProfileStatus]

    var activeProfile: ProfileStatus? {
        profiles.first(where: \.active)
    }

    var healthyCount: Int {
        profiles.filter { !$0.isExpired && !$0.isPaused }.count
    }

    var expiredCount: Int {
        profiles.filter(\.isExpired).count
    }
}

struct ProfileStatus: Decodable, Identifiable, Equatable {
    var id: String
    var key: String
    var label: String
    var email: String?
    var name: String?
    var org: String?
    var plan: String?
    var note: String?
    var color: String?
    var pinned: Bool?
    var order: Int?
    var active: Bool
    var loggedIn: Bool
    var authState: String // ok | expired | logged_out | error | unknown
    var authError: String?
    var desktop: String? // main | window | saved
    var desktopRunning: Bool?
    var desktopPID: Int32?
    var expiredSince: Date?
    var pruneAt: Date?
    var cooldownUntil: Date?
    var lastUsedAt: Date?
    var lastAuthAt: Date?
    var lastRefreshedAt: Date?
    var usage: UsageReport?

    var isPinned: Bool { pinned == true }
    var isExpired: Bool { authState == "expired" || authState == "logged_out" || !loggedIn }
    var isPaused: Bool {
        guard let until = cooldownUntil else { return false }
        return until > Date()
    }
    var maxUsed: Double? {
        guard let ws = usage?.windows, !ws.isEmpty else { return nil }
        return ws.map(\.usedPercent).max()
    }
    var primaryWindows: [UsageWindow] {
        Array((usage?.windows ?? []).prefix(2))
    }
    var subtitle: String {
        var parts: [String] = []
        if let e = email, !e.isEmpty, e.caseInsensitiveCompare(label) != .orderedSame {
            parts.append(e)
        }
        if let o = org, !o.isEmpty, !o.lowercased().contains("organization") {
            parts.append(o)
        }
        if let pl = plan, !pl.isEmpty {
            parts.append(pl)
        }
        return parts.joined(separator: " · ")
    }
}

struct UsageReport: Decodable, Equatable {
    var provider: String
    var profileID: String
    var email: String?
    var plan: String?
    var authState: String?
    var windows: [UsageWindow]
    var extra: [UsageExtra]?
    var limitReached: Bool?
    var fetchedAt: Date
    var error: String?
    var stale: Bool?
}

struct UsageWindow: Decodable, Identifiable, Equatable {
    var id: String { key }
    var key: String
    var label: String
    var group: String?
    var usedPercent: Double
    var resetsAt: Date?
    var windowSeconds: Int64?
}

struct UsageExtra: Decodable, Identifiable, Equatable {
    var id: String { label + value }
    var label: String
    var value: String
}

struct DesktopInfo: Decodable, Equatable {
    var claude: DesktopStatus
    var codex: DesktopStatus
    var antigravity: DesktopStatus
}

struct DesktopStatus: Decodable, Equatable {
    var installed: Bool
    var running: Bool
    var pendingReload: Bool?
    var busy: Bool?
    var accounts: [DesktopAccount]?
    var windows: [String]?
}

struct DesktopAccount: Decodable, Identifiable, Equatable {
    var id: String { accountUUID }
    var accountUUID: String
    var profileID: String?
    var label: String
    var live: Bool
    var running: Bool
    var pid: Int32?
    var window: Bool
    var saved: Bool
}

struct RemoteStatus: Decodable, Identifiable, Equatable {
    var id: String { name }
    var name: String
    var ssh: String
    var dial: String?
    var auto: Bool
    var providers: [String]?
    var sync: [String: SyncResult]?
}

struct SyncResult: Decodable, Equatable {
    var remote: String
    var at: Date
    var ok: Bool
    var profileID: String?
    var missing: Bool?
    var expired: Bool?
    var message: String?
}

struct RemoteCheck: Decodable, Identifiable, Equatable {
    var id: String { name }
    var name: String
    var ssh: String
    var auto: Bool
    var providers: [String]?
    var reachable: Bool
    var error: String?
    var info: RemoteInfo?
}

struct RemoteInfo: Decodable, Equatable {
    var version: String
    var host: String
    var os: String?
    var arch: String?
    var clis: [String: Bool]?
    var profiles: [RemoteProfile]
}

struct RemoteProfile: Decodable, Identifiable, Equatable {
    var id: String { "\(provider):\(key)" }
    var provider: String
    var profileID: String
    var key: String
    var label: String
    var email: String?
    var plan: String?
    var active: Bool
    var loggedIn: Bool
    var authState: String?
    var authError: String?
    var expiredSince: Date?
    var lastRefreshedAt: Date?

    private enum CodingKeys: String, CodingKey {
        case provider, key, label, email, plan, active, loggedIn, authState, authError, expiredSince, lastRefreshedAt
        case profileID = "id"
    }
}

struct DiscoveredHost: Decodable, Identifiable, Equatable {
    var id: String { alias }
    var alias: String
    var hostname: String?
    var user: String?
}

struct ActivityEvent: Decodable, Identifiable, Equatable {
    var id: String { "\(at.timeIntervalSince1970)-\(kind)-\(message)" }
    var at: Date
    var kind: String
    var provider: String?
    var profile: String?
    var ok: Bool
    var message: String
}

struct DoctorReport: Decodable, Equatable {
    var version: String
    var home: String
    var checks: [DoctorCheck]
}

struct DoctorCheck: Decodable, Identifiable, Equatable {
    var id: String { group + label }
    var ok: Bool
    var label: String
    var detail: String
    var group: String
}

struct UseResult: Decodable {
    var ok: Bool
    var provider: String
    var profile: String
    var label: String
    var cli: String
    var desktop: String
    var pendingReload: Bool?
    var remotes: [SyncResult]?
    var warnings: [String]?
}

struct SimpleResult: Decodable {
    var ok: Bool
    var message: String?
}

struct ReloadResult: Decodable {
    var ok: Bool
    var desktopRestarted: Bool?
    var stoppedACP: Int?
    var stoppedCLI: Int?
    var message: String?
}

struct StreamEvent: Decodable {
    var event: String // status | url | code | prompt | log | done
    var message: String?
    var url: String?
    var code: String?
    var text: String?
    var secret: Bool?
    var ok: Bool?
    var error: String?
}

struct WhereResult: Decodable {
    var kind: String
    var running: Bool
    var pid: Int32?
}

extension JSONDecoder {
    static let dial: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        let frac = ISO8601DateFormatter()
        frac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        d.dateDecodingStrategy = .custom { dec in
            let s = try dec.singleValueContainer().decode(String.self)
            if let dt = frac.date(from: s) ?? plain.date(from: s) { return dt }
            throw DecodingError.dataCorruptedError(in: try dec.singleValueContainer(), debugDescription: "bad date \(s)")
        }
        return d
    }()
}

// Keep coding keys consistent with Go's exact snake_case fields for acronyms.
extension DialConfig {
    private enum CodingKeys: String, CodingKey {
        case switchDesktop, restartApps, autoReloadAntigravity, claudeClickAction
        case usageTTLSeconds = "usageTtlSeconds"
        case refreshInactive, keepaliveHours, pruneExpiredDays, preferredTerminal, autoImportExternal
    }
}

extension ProviderStatus {
    private enum CodingKeys: String, CodingKey {
        case provider, displayName, active, liveState, liveEmail, liveEnvVar, liveError
        case cliInstalled, runningCLIs = "runningClis"
        case pendingReload, profiles
    }
}

extension ProfileStatus {
    private enum CodingKeys: String, CodingKey {
        case id, key, label, email, name, org, plan, note, color, pinned, order, active, loggedIn
        case authState, authError, desktop, desktopRunning
        case desktopPID = "desktopPid"
        case expiredSince, pruneAt, cooldownUntil, lastUsedAt, lastAuthAt, lastRefreshedAt, usage
    }
}

extension UsageReport {
    private enum CodingKeys: String, CodingKey {
        case provider
        case profileID = "profileId"
        case email, plan, authState, windows, extra, limitReached, fetchedAt, error, stale
    }
}

extension DesktopAccount {
    private enum CodingKeys: String, CodingKey {
        case accountUUID = "accountUuid"
        case profileID = "profileId"
        case label, live, running, pid, window, saved
    }
}

extension SyncResult {
    private enum CodingKeys: String, CodingKey {
        case remote, at, ok
        case profileID = "profileId"
        case missing, expired, message
    }
}

extension ReloadResult {
    private enum CodingKeys: String, CodingKey {
        case ok, desktopRestarted
        case stoppedACP = "stoppedAcp"
        case stoppedCLI = "stoppedCli"
        case message
    }
}
