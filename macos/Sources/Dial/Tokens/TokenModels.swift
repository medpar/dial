import Foundation

// MARK: - Wire format of `dial tokens --json`

struct TokenDashboard: Decodable {
    var timezone: String
    var currency: String
    var usdPerEur: Double?
    var fxDate: String?
    var today: String
    var firstDay: String
    var days: Int
    var platforms: [TokPlatform]
    var apps: [TokApp]
    var machines: [TokMachine]
    var accounts: [TokAccount]
    var models: [TokModel]
    var projects: [TokProject]
    var facts: [[Int64]]
    var hours: [[Int64]]
    var sessions: [TokSession]
    var recent: TokRecent
    var totals: TokTotals
    var subscriptions: [TokSubscription]?
    var official: TokOfficial?
    var sources: [TokSource]?
    var remotes: [TokRemote]?
    var warnings: [String]?
}

struct TokPlatform: Decodable { var id: String; var name: String }
struct TokApp: Decodable { var id: String; var name: String; var platform: String }
struct TokMachine: Decodable { var id: String; var name: String; var remote: Bool }
struct TokProject: Decodable { var id: String; var name: String; var paths: [String]? }

struct TokAccount: Decodable {
    var id: String
    var platform: String
    var label: String
    var alias: String?
    var email: String?
    var org: String?
    var plan: String?
    var profileId: String?
    var known: Bool
    var unattributed: Bool?

    var isUnattributed: Bool { unattributed == true }
}

struct TokModel: Decodable {
    var id: String
    var name: String
    var vendor: String
    var priced: Bool
    var legacy: Bool?
    var inputPrice: Double?
    var outputPrice: Double?
    var cacheReadPrice: Double?
    var cacheWritePrice: Double?
}

struct TokSession: Decodable, Identifiable {
    var id: String
    var platform: Int
    var app: Int
    var machine: Int
    var account: Int
    var project: Int
    var model: Int
    var title: String?
    var start: Int64
    var end: Int64
    var requests: Int64
    var tokens: Int64
    var input: Int64
    var cacheWrite: Int64
    var cacheRead: Int64
    var output: Int64
    var costMicros: Int64
    var estimated: Bool?
}

struct TokWindow: Decodable {
    var tokens: Int64
    var costMicros: Int64
    var requests: Int64
    var byPlatform: [String: Int64]?
}

struct TokRecent: Decodable {
    var lastHour: TokWindow
    var last5h: TokWindow
    var last24h: TokWindow
    var perMinute: [Int64]

    // Snake-case conversion turns "last_5h" into "last5H".
    enum CodingKeys: String, CodingKey {
        case lastHour, perMinute
        case last5h = "last5H"
        case last24h = "last24H"
    }
}

struct TokTotals: Decodable {
    var tokens: Int64
    var costMicros: Int64
    var requests: Int64
    var sessions: Int
    var activeDays: Int
    var unpricedTokens: Int64
    var estimatedTokens: Int64
    var codexCredits: Int64?
    var firstRecord: String?
    var lastRecord: String?
}

struct TokSubscription: Decodable, Identifiable {
    var account: Int
    var name: String
    var price: Double
    var currency: String
    var since: String
    var until: String?
    var `default`: Bool?

    var id: String { "\(account)|\(name)|\(since)" }
}

struct TokSource: Decodable, Identifiable {
    var id: String
    var name: String
    var machine: String
    var files: Int
    var keptDeleted: Int
    var errors: Int
    var records: Int
    var tokens: Int64
    var bytes: Int64
    var first: String?
    var last: String?
    var roots: [String]?
    var error: String?

    var key: String { "\(id)@\(machine)" }
}

struct TokRemote: Decodable, Identifiable {
    var name: String
    var ssh: String
    var syncedAt: String?
    var ok: Bool
    var message: String?
    var files: Int
    var records: Int
    var disabled: Bool?

    var id: String { name }
    var synced: Date? { TokDate.parse(syncedAt) }
}

struct TokOfficial: Decodable {
    var anthropic: TokOfficialSource?
    var openai: TokOfficialSource?
    var imports: [TokImport]?
}

struct TokOfficialSource: Decodable {
    var provider: String
    var connected: Bool
    var syncedAt: String?
    var error: String?
    var org: String?
    var firstDay: String?
    var lastDay: String?
    var costUsd: Double?
}

struct TokImport: Decodable, Identifiable {
    struct Totals: Decodable {
        var requests: Int64?
        var input: Int64?
        var output: Int64?
        var netUsd: Double?
        var grossUsd: Double?
    }
    var id: String
    var file: String
    var importedAt: String?
    var from: String?
    var to: String?
    var totals: Totals
}

/// `dial tokens settings --json`
struct TokSettings: Decodable {
    struct Plan: Decodable, Hashable {
        var name: String
        var price: Double
        var currency: String
        var since: String?
        var until: String?
    }
    struct Account: Decodable {
        var label: String?
        var plans: [Plan]?
        var noPlan: Bool?
    }
    var currency: String
    var skipRemotes: Bool
    var accounts: [String: Account]?
    var catalog: [Plan]
    var connections: [String: Bool]
    var assign: [String: String]?
}

enum TokDate {
    private static let plain: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime]
        return f
    }()

    /// Parses Go timestamps, whatever their fractional digits; nil for the zero time.
    static func parse(_ s: String?) -> Date? {
        guard var s, !s.isEmpty else { return nil }
        if let dot = s.firstIndex(of: "."), let end = s[dot...].firstIndex(where: { $0 == "Z" || $0 == "+" || $0 == "-" }) {
            s.removeSubrange(dot..<end)
        }
        guard let d = plain.date(from: s), d.timeIntervalSince1970 > 0 else { return nil }
        return d
    }

    static let dayFormatter: DateFormatter = {
        let f = DateFormatter()
        f.calendar = Calendar(identifier: .gregorian)
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyy-MM-dd"
        return f
    }()

    static func day(_ s: String?) -> Date? {
        guard let s, !s.isEmpty else { return nil }
        return dayFormatter.date(from: s)
    }
}

// MARK: - Query vocabulary

enum TokRange: String, CaseIterable, Identifiable {
    case today, week, month, quarter, year, all

    var id: String { rawValue }

    var title: String {
        switch self {
        case .today: return "Today"
        case .week: return "7 days"
        case .month: return "30 days"
        case .quarter: return "90 days"
        case .year: return "12 months"
        case .all: return "All time"
        }
    }

    var short: String {
        switch self {
        case .today: return "Today"
        case .week: return "7D"
        case .month: return "30D"
        case .quarter: return "90D"
        case .year: return "12M"
        case .all: return "All"
        }
    }

    var length: Int? {
        switch self {
        case .today: return 1
        case .week: return 7
        case .month: return 30
        case .quarter: return 90
        case .year: return 365
        case .all: return nil
        }
    }

    var comparison: String {
        switch self {
        case .today: return "vs yesterday"
        case .week: return "vs previous 7 days"
        case .month: return "vs previous 30 days"
        case .quarter: return "vs previous 90 days"
        case .year: return "vs previous 12 months"
        case .all: return ""
        }
    }
}

enum TokGroup: String, CaseIterable, Identifiable {
    case provider, model, account, app, machine, project

    var id: String { rawValue }

    var title: String {
        switch self {
        case .provider: return "Provider"
        case .model: return "Model"
        case .account: return "Account"
        case .app: return "App"
        case .machine: return "Machine"
        case .project: return "Project"
        }
    }

    var plural: String {
        switch self {
        case .provider: return "providers"
        case .model: return "models"
        case .account: return "accounts"
        case .app: return "apps"
        case .machine: return "machines"
        case .project: return "projects"
        }
    }

    /// Column in a fact row.
    var factColumn: Int {
        switch self {
        case .provider: return F.platform
        case .app: return F.app
        case .machine: return F.machine
        case .account: return F.account
        case .model: return F.model
        case .project: return F.project
        }
    }

    /// Column in an hour row, when hours carry this dimension.
    var hourColumn: Int? {
        switch self {
        case .provider: return H.platform
        case .app: return H.app
        case .machine: return H.machine
        case .account: return H.account
        case .model, .project: return nil
        }
    }
}

enum TokMetric: String, CaseIterable, Identifiable {
    case tokens, cost
    var id: String { rawValue }
    var title: String { self == .tokens ? "Tokens" : "Cost" }
}

/// Fact row columns (see `fact_columns`).
enum F {
    static let day = 0, platform = 1, app = 2, machine = 3, account = 4, model = 5, project = 6, flags = 7
    static let requests = 8, input = 9, cacheWrite = 10, cacheRead = 11, output = 12, reasoning = 13, cost = 14
}

/// Hour row columns (see `hour_columns`).
enum H {
    static let day = 0, hour = 1, platform = 2, app = 3, machine = 4, account = 5, tokens = 6, cost = 7, requests = 8
}

struct TokFilter: Equatable {
    var platform: Int?
    var account: Int?
    var machine: Int?

    var isEmpty: Bool { platform == nil && account == nil && machine == nil }

    func matches(fact f: [Int64]) -> Bool {
        if let platform, f[F.platform] != Int64(platform) { return false }
        if let account, f[F.account] != Int64(account) { return false }
        if let machine, f[F.machine] != Int64(machine) { return false }
        return true
    }

    func matches(hour h: [Int64]) -> Bool {
        if let platform, h[H.platform] != Int64(platform) { return false }
        if let account, h[H.account] != Int64(account) { return false }
        if let machine, h[H.machine] != Int64(machine) { return false }
        return true
    }

    func matches(session s: TokSession) -> Bool {
        if let platform, s.platform != platform { return false }
        if let account, s.account != account { return false }
        if let machine, s.machine != machine { return false }
        return true
    }
}

struct TokAgg {
    var tokens: Int64 = 0
    var cost: Int64 = 0 // USD micros
    var requests: Int64 = 0
    var input: Int64 = 0
    var cacheWrite: Int64 = 0
    var cacheRead: Int64 = 0
    var output: Int64 = 0
    var reasoning: Int64 = 0
    var estimated: Int64 = 0

    mutating func add(_ f: [Int64]) {
        let t = f[F.input] + f[F.cacheWrite] + f[F.cacheRead] + f[F.output]
        tokens += t
        cost += f[F.cost]
        requests += f[F.requests]
        input += f[F.input]
        cacheWrite += f[F.cacheWrite]
        cacheRead += f[F.cacheRead]
        output += f[F.output]
        reasoning += f[F.reasoning]
        if f[F.flags] & 1 != 0 { estimated += t }
    }

    func value(_ m: TokMetric) -> Double { m == .tokens ? Double(tokens) : Double(cost) / 1e6 }

    /// Share of prompt tokens served from cache.
    var cacheHitRate: Double? {
        let prompt = input + cacheWrite + cacheRead
        return prompt > 0 ? Double(cacheRead) / Double(prompt) : nil
    }
}

// MARK: - Derived view of one slice

/// One entity of the grouping dimension, with its color slot (nil = "Other").
struct TokSeries: Identifiable, Hashable {
    var id: Int // dimension index; -1 for "Other"
    var name: String
    var slot: Int? // categorical slot 0…7, nil for Other
}

struct TokBucket: Identifiable {
    var id: Int
    var start: Date
    var end: Date
    var values: [Int: Double] // series id -> value
    var total: Double
}

struct TokRow: Identifiable {
    var id: Int
    var name: String
    var detail: String?
    var agg: TokAgg
    var series: TokSeries?
}

struct TokInsight: Identifiable {
    var id: String
    var symbol: String
    var title: String
    var value: String
    var detail: String?
}

enum TokBucketUnit {
    case hour, day, week, month
}

/// Everything the dashboard shows for one range, filter and grouping.
struct TokSlice {
    let range: TokRange
    let group: TokGroup
    let metric: TokMetric
    let filter: TokFilter

    var start = 0 // first day offset, inclusive
    var end = 0 // last day offset, inclusive (today)
    var totals = TokAgg()
    var previous: TokAgg?
    var activeDays = 0
    var series: [TokSeries] = []
    var buckets: [TokBucket] = []
    var unit: TokBucketUnit = .day
    var rows: [TokRow] = []
    var hourGrid: [[Double]] = Array(repeating: Array(repeating: 0, count: 24), count: 7) // weekday (Mon=0) × hour
    var sessions: [TokSession] = []
    var sessionCount = 0
    var cacheSavingsUSD: Double = 0
    var unpricedTokens: Int64 = 0
}

enum TokPalette {
    /// Fixed provider slots so a provider keeps its color in every view.
    /// Slot order keeps validated neighbors in a stack: Codex blue, Claude
    /// orange, Antigravity aqua, Gemini yellow.
    static func providerSlot(_ id: String) -> Int? {
        switch id {
        case "codex": return 0
        case "claude": return 1
        case "antigravity": return 2
        case "gemini": return 3
        default: return nil
        }
    }
}

extension TokenDashboard {
    var firstDate: Date { TokDate.day(firstDay) ?? Date() }

    func date(_ offset: Int) -> Date {
        Calendar.current.date(byAdding: .day, value: offset, to: firstDate) ?? firstDate
    }

    var todayOffset: Int { max(days - 1, 0) }

    func name(_ g: TokGroup, _ i: Int) -> String {
        switch g {
        case .provider: return platforms[safe: i]?.name ?? "?"
        case .app: return apps[safe: i]?.name ?? "?"
        case .machine:
            guard let m = machines[safe: i] else { return "?" }
            return m.remote ? m.name : (m.id == "local" ? "This Mac" : m.name)
        case .account: return accounts[safe: i]?.label ?? "?"
        case .model: return models[safe: i]?.name ?? "?"
        case .project:
            let p = projects[safe: i]
            return (p?.name.isEmpty ?? true) ? "No project" : p!.name
        }
    }

    func detail(_ g: TokGroup, _ i: Int) -> String? {
        switch g {
        case .account:
            guard let a = accounts[safe: i] else { return nil }
            var parts: [String] = []
            if let p = platforms.first(where: { $0.id == a.platform }) { parts.append(p.name) }
            if let alias = a.alias, !alias.isEmpty, alias != a.label { parts.append(alias) }
            if let plan = Fmt.plan(a.plan) { parts.append(plan) }
            return parts.joined(separator: " · ")
        case .app:
            guard let a = apps[safe: i] else { return nil }
            return platforms.first(where: { $0.id == a.platform })?.name
        case .model:
            guard let m = models[safe: i] else { return nil }
            if !m.priced { return "No public price" }
            if let inP = m.inputPrice, let outP = m.outputPrice {
                return "$\(TokFmt.price(inP)) in · $\(TokFmt.price(outP)) out per MTok"
            }
            return nil
        case .project:
            return projects[safe: i]?.paths?.first.map { ($0 as NSString).abbreviatingWithTildeInPath }
        case .machine:
            guard let m = machines[safe: i] else { return nil }
            return m.remote ? "Server" : (m.id == "cloud" ? "Provider API" : m.name)
        case .provider:
            return nil
        }
    }

    /// Range bounds as day offsets.
    func bounds(_ r: TokRange) -> (Int, Int) {
        let end = todayOffset
        guard let len = r.length else { return (0, end) }
        return (max(end - len + 1, 0), end)
    }

    func slice(range: TokRange, group: TokGroup, metric: TokMetric, filter: TokFilter) -> TokSlice {
        var s = TokSlice(range: range, group: group, metric: metric, filter: filter)
        let (start, end) = bounds(range)
        s.start = start
        s.end = end
        let col = group.factColumn

        // Colors follow the entity: rank over all time (filters applied, range not),
        // so changing the range never repaints a series.
        var allTime: [Int: Int64] = [:]
        var byEntity: [Int: TokAgg] = [:]
        var activeDays = Set<Int64>()
        var prev = TokAgg()
        let len = range.length
        let prevStart = len.map { start - $0 } ?? 0
        for f in facts where filter.matches(fact: f) {
            let id = Int(f[col])
            allTime[id, default: 0] += f[F.input] + f[F.cacheWrite] + f[F.cacheRead] + f[F.output]
            let d = Int(f[F.day])
            if d >= start && d <= end {
                s.totals.add(f)
                byEntity[id, default: TokAgg()].add(f)
                activeDays.insert(f[F.day])
                if let m = models[safe: Int(f[F.model])] {
                    if let inP = m.inputPrice, let crP = m.cacheReadPrice, inP > crP {
                        s.cacheSavingsUSD += Double(f[F.cacheRead]) * (inP - crP) / 1e6
                    }
                    if !m.priced { s.unpricedTokens += f[F.input] + f[F.cacheWrite] + f[F.cacheRead] + f[F.output] }
                }
            } else if len != nil && d >= prevStart && d < start {
                prev.add(f)
            }
        }
        if len != nil && prevStart >= 0 { s.previous = prev }
        s.activeDays = activeDays.count

        var slots: [Int: Int] = [:]
        if group == .provider {
            for (i, p) in platforms.enumerated() { if let slot = TokPalette.providerSlot(p.id) { slots[i] = slot } }
        } else {
            let ranked = allTime.filter { $0.value > 0 }.sorted { $0.value == $1.value ? $0.key < $1.key : $0.value > $1.value }
            for (n, e) in ranked.prefix(7).enumerated() { slots[e.key] = n }
        }
        func series(_ id: Int) -> TokSeries {
            if let slot = slots[id] { return TokSeries(id: id, name: name(group, id), slot: slot) }
            return TokSeries(id: -1, name: "Other", slot: nil)
        }

        // Breakdown rows, largest first by the chosen metric.
        s.rows = byEntity.map { id, agg in
            TokRow(id: id, name: name(group, id), detail: detail(group, id), agg: agg, series: series(id))
        }
        .filter { $0.agg.tokens > 0 || $0.agg.cost > 0 }
        .sorted { a, b in
            let va = a.agg.value(metric), vb = b.agg.value(metric)
            return va == vb ? a.agg.tokens > b.agg.tokens : va > vb
        }

        // Series in the chart: entities with color present in range, then Other.
        var present = Set<Int>()
        var hasOther = false
        for r in s.rows {
            if let sr = r.series, sr.id >= 0 { present.insert(sr.id) } else { hasOther = true }
        }
        s.series = present.map { series($0) }.sorted { ($0.slot ?? 99) < ($1.slot ?? 99) }
        if hasOther { s.series.append(TokSeries(id: -1, name: "Other", slot: nil)) }

        // Buckets over time.
        let cal = Calendar.current
        if range == .today {
            s.unit = .hour
            let dayStart = date(end)
            var vals = Array(repeating: [Int: Double](), count: 24)
            let usedHourGroup = group.hourColumn
            for h in hours where Int(h[H.day]) == end && filter.matches(hour: h) {
                let hr = Int(h[H.hour])
                guard hr >= 0 && hr < 24 else { continue }
                let v = metric == .tokens ? Double(h[H.tokens]) : Double(h[H.cost]) / 1e6
                let key: Int
                if let hc = usedHourGroup { key = series(Int(h[hc])).id } else { key = -2 }
                vals[hr][key, default: 0] += v
            }
            if usedHourGroup == nil {
                s.series = [TokSeries(id: -2, name: "All", slot: 0)]
            }
            s.buckets = (0..<24).map { hr in
                let st = cal.date(byAdding: .hour, value: hr, to: dayStart) ?? dayStart
                let en = cal.date(byAdding: .hour, value: 1, to: st) ?? st
                return TokBucket(id: hr, start: st, end: en, values: vals[hr], total: vals[hr].values.reduce(0, +))
            }
        } else {
            let span = end - start + 1
            s.unit = span <= 120 ? .day : (span <= 400 ? .week : .month)
            var index: [Date: Int] = [:]
            var buckets: [TokBucket] = []
            func bucketStart(_ d: Date) -> Date {
                switch s.unit {
                case .day, .hour: return cal.startOfDay(for: d)
                case .week: return cal.dateInterval(of: .weekOfYear, for: d)?.start ?? d
                case .month: return cal.dateInterval(of: .month, for: d)?.start ?? d
                }
            }
            func bucketEnd(_ st: Date) -> Date {
                switch s.unit {
                case .day, .hour: return cal.date(byAdding: .day, value: 1, to: st) ?? st
                case .week: return cal.date(byAdding: .weekOfYear, value: 1, to: st) ?? st
                case .month: return cal.date(byAdding: .month, value: 1, to: st) ?? st
                }
            }
            // Every bucket in range exists, empty or not, so gaps show as gaps.
            var d = start
            while d <= end {
                let st = bucketStart(date(d))
                if index[st] == nil {
                    index[st] = buckets.count
                    buckets.append(TokBucket(id: buckets.count, start: st, end: bucketEnd(st), values: [:], total: 0))
                }
                d += 1
            }
            var dayToBucket: [Int: Int] = [:]
            for f in facts where filter.matches(fact: f) {
                let day = Int(f[F.day])
                guard day >= start && day <= end else { continue }
                let bi: Int
                if let cached = dayToBucket[day] { bi = cached } else {
                    bi = index[bucketStart(date(day))] ?? 0
                    dayToBucket[day] = bi
                }
                let v = metric == .tokens ? Double(f[F.input] + f[F.cacheWrite] + f[F.cacheRead] + f[F.output]) : Double(f[F.cost]) / 1e6
                let key = series(Int(f[col])).id
                buckets[bi].values[key, default: 0] += v
                buckets[bi].total += v
            }
            s.buckets = buckets
        }

        // Hour × weekday (hours carry no model or project, so it follows the filter only).
        for h in hours where filter.matches(hour: h) {
            let day = Int(h[H.day])
            guard day >= start && day <= end else { continue }
            let hr = Int(h[H.hour])
            guard hr >= 0 && hr < 24 else { continue }
            let wd = (cal.component(.weekday, from: date(day)) + 5) % 7 // Mon=0
            s.hourGrid[wd][hr] += metric == .tokens ? Double(h[H.tokens]) : Double(h[H.cost]) / 1e6
        }

        // Sessions that were active in range.
        let lo = date(start).timeIntervalSince1970
        s.sessions = sessions.filter { filter.matches(session: $0) && Double($0.end) >= lo }
            .sorted { metric == .cost ? $0.costMicros > $1.costMicros : $0.tokens > $1.tokens }
        s.sessionCount = s.sessions.count
        if s.sessions.count > 12 { s.sessions = Array(s.sessions.prefix(12)) }
        return s
    }

    /// Daily totals over every day, for the calendar (filter applied).
    func daily(_ metric: TokMetric, filter: TokFilter) -> [Double] {
        var out = Array(repeating: 0.0, count: max(days, 1))
        for f in facts where filter.matches(fact: f) {
            let d = Int(f[F.day])
            guard d >= 0 && d < out.count else { continue }
            out[d] += metric == .tokens ? Double(f[F.input] + f[F.cacheWrite] + f[F.cacheRead] + f[F.output]) : Double(f[F.cost]) / 1e6
        }
        return out
    }

    // MARK: Money

    /// Converts USD to the display currency.
    func money(_ usd: Double) -> Double {
        if currency == "EUR", let r = usdPerEur, r > 0 { return usd / r }
        return usd
    }

    func usd(_ amount: Double, currency c: String) -> Double {
        if c.uppercased() == "EUR", let r = usdPerEur, r > 0 { return amount * r }
        return amount
    }

    var currencySymbol: String { currency == "EUR" ? "€" : "$" }

    /// Subscription spend in USD over [start, end] day offsets, prorated by day.
    func subscriptionUSD(start: Int, end: Int, account: Int? = nil) -> Double {
        guard let subs = subscriptions else { return 0 }
        var total = 0.0
        let lo = date(start), hi = date(end + 1)
        for sub in subs where account == nil || sub.account == account {
            guard let since = TokDate.day(sub.since) else { continue }
            let until = TokDate.day(sub.until).map { Calendar.current.date(byAdding: .day, value: 1, to: $0) ?? $0 } ?? hi
            let a = max(lo, since), b = min(hi, until)
            guard b > a else { continue }
            let days = b.timeIntervalSince(a) / 86400
            total += usd(sub.price, currency: sub.currency) * days / 30.4375
        }
        return total
    }

    /// Insights over the whole history, filter applied.
    func insights(filter: TokFilter, metric: TokMetric) -> [TokInsight] {
        var out: [TokInsight] = []
        let daily = self.daily(.tokens, filter: filter)
        let dailyCost = self.daily(.cost, filter: filter)
        if let (i, v) = daily.enumerated().max(by: { $0.element < $1.element }).map({ ($0.offset, $0.element) }), v > 0 {
            out.append(TokInsight(id: "peak", symbol: "flame", title: "Busiest day",
                                  value: TokFmt.tokens(Int64(v)),
                                  detail: "\(TokFmt.dayLong(date(i))) · \(TokFmt.money(self, dailyCost[i]))"))
        }
        // Streaks of active days.
        var longest = 0, run = 0
        for v in daily {
            run = v > 0 ? run + 1 : 0
            longest = max(longest, run)
        }
        var current = 0
        var i = daily.count - 1
        if i >= 0 && daily[i] == 0 { i -= 1 } // today may not have started
        while i >= 0 && daily[i] > 0 { current += 1; i -= 1 }
        if longest > 0 {
            out.append(TokInsight(id: "streak", symbol: "calendar", title: "Current streak",
                                  value: "\(current) day\(current == 1 ? "" : "s")",
                                  detail: "Longest \(longest) day\(longest == 1 ? "" : "s")"))
        }
        // Month to date and a straight-line projection.
        let cal = Calendar.current
        let today = date(todayOffset)
        if let month = cal.dateInterval(of: .month, for: today) {
            let first = cal.dateComponents([.day], from: firstDate, to: month.start).day ?? 0
            let from = max(first, 0)
            var mtd = 0.0
            for d in from...todayOffset where d < dailyCost.count { mtd += dailyCost[d] }
            let elapsed = Double(todayOffset - from + 1)
            let total = Double(cal.range(of: .day, in: .month, for: today)?.count ?? 30)
            if mtd > 0 {
                out.append(TokInsight(id: "month", symbol: "chart.line.uptrend.xyaxis", title: "This month at API prices",
                                      value: TokFmt.money(self, mtd),
                                      detail: "On track for \(TokFmt.money(self, mtd / max(elapsed, 1) * total))"))
            }
        }
        return out
    }
}

extension Array {
    subscript(safe i: Int) -> Element? { i >= 0 && i < count ? self[i] : nil }
}

// MARK: - Formatting

enum TokFmt {
    static func tokens(_ n: Int64) -> String {
        let v = Double(n)
        switch abs(v) {
        case 1e12...: return String(format: "%.2fT", v / 1e12)
        case 1e9...: return String(format: v >= 1e11 ? "%.0fB" : (v >= 1e10 ? "%.1fB" : "%.2fB"), v / 1e9)
        case 1e6...: return String(format: v >= 1e8 ? "%.0fM" : (v >= 1e7 ? "%.1fM" : "%.2fM"), v / 1e6)
        case 1e3...: return String(format: v >= 1e5 ? "%.0fK" : "%.1fK", v / 1e3)
        default: return "\(n)"
        }
    }

    static func tokens(_ v: Double) -> String { tokens(Int64(v.rounded())) }

    /// Axis ticks: as short as the value allows ("1B", "2.5M").
    static func axisTokens(_ v: Double) -> String {
        let units: [(Double, String)] = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")]
        for (scale, suffix) in units where abs(v) >= scale {
            let x = v / scale
            let s = x.rounded() == x ? String(format: "%.0f", x) : String(format: "%.1f", x)
            return s + suffix
        }
        return String(format: "%.0f", v)
    }

    static func count(_ n: Int64) -> String {
        n.formatted(.number.grouping(.automatic))
    }

    /// Money in the dashboard currency (input in USD).
    static func money(_ d: TokenDashboard, _ usd: Double) -> String {
        let v = d.money(usd)
        let sym = d.currencySymbol
        if v == 0 { return "\(sym)0" }
        if abs(v) >= 1_000_000 { return "\(sym)\(String(format: "%.2fM", v / 1e6))" }
        if abs(v) >= 10_000 { return "\(sym)\(String(format: "%.1fK", v / 1e3))" }
        if abs(v) >= 100 { return sym + Int(v.rounded()).formatted(.number.grouping(.automatic)) }
        if abs(v) >= 1 { return sym + String(format: "%.2f", v) }
        if abs(v) >= 0.01 { return sym + String(format: "%.2f", v) }
        return "<\(sym)0.01"
    }

    /// Full precision money for tables and tooltips.
    static func moneyFull(_ d: TokenDashboard, _ usd: Double) -> String {
        let v = d.money(usd)
        return d.currencySymbol + v.formatted(.number.precision(.fractionLength(v >= 100 ? 0 : 2)).grouping(.automatic))
    }

    static func price(_ v: Double) -> String {
        v >= 1 ? String(format: v.truncatingRemainder(dividingBy: 1) == 0 ? "%.0f" : "%.2f", v) : String(format: "%.3g", v)
    }

    static func percent(_ v: Double) -> String {
        if v > 0 && v < 0.01 { return "<1%" }
        return "\(Int((v * 100).rounded()))%"
    }

    static func delta(_ cur: Double, _ prev: Double) -> String? {
        guard prev > 0 else { return nil }
        let d = (cur - prev) / prev
        if abs(d) < 0.005 { return "±0%" }
        let pct = Int((abs(d) * 100).rounded())
        return (d > 0 ? "+" : "−") + "\(pct >= 1000 ? "999+" : String(pct))%"
    }

    static let dayLongFormatter: DateFormatter = {
        let f = DateFormatter()
        f.setLocalizedDateFormatFromTemplate("EEE d MMM yyyy")
        return f
    }()

    static let dayShortFormatter: DateFormatter = {
        let f = DateFormatter()
        f.setLocalizedDateFormatFromTemplate("d MMM")
        return f
    }()

    static let monthFormatter: DateFormatter = {
        let f = DateFormatter()
        f.setLocalizedDateFormatFromTemplate("MMM yyyy")
        return f
    }()

    static let monthShortFormatter: DateFormatter = {
        let f = DateFormatter()
        f.setLocalizedDateFormatFromTemplate("MMM")
        return f
    }()

    static let hourFormatter: DateFormatter = {
        let f = DateFormatter()
        f.setLocalizedDateFormatFromTemplate("j")
        return f
    }()

    static func dayLong(_ d: Date) -> String { dayLongFormatter.string(from: d) }

    static func bucketLabel(_ b: TokBucket, _ unit: TokBucketUnit) -> String {
        switch unit {
        case .hour: return "\(hourFormatter.string(from: b.start))–\(hourFormatter.string(from: b.end))"
        case .day: return dayLongFormatter.string(from: b.start)
        case .week:
            let last = Calendar.current.date(byAdding: .day, value: -1, to: b.end) ?? b.end
            return "\(dayShortFormatter.string(from: b.start)) – \(dayShortFormatter.string(from: last))"
        case .month: return monthFormatter.string(from: b.start)
        }
    }

    static func axisLabel(_ d: Date, _ unit: TokBucketUnit) -> String {
        switch unit {
        case .hour: return hourFormatter.string(from: d)
        case .day, .week: return dayShortFormatter.string(from: d)
        case .month: return monthShortFormatter.string(from: d)
        }
    }

    static func value(_ v: Double, _ m: TokMetric, _ d: TokenDashboard) -> String {
        m == .tokens ? tokens(v) : money(d, v)
    }
}
