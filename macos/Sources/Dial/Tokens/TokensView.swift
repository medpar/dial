import AppKit
import SwiftUI

/// Every token spent across Claude, Codex, Antigravity and Gemini, read from
/// the apps' own logs on this Mac and on servers, plus provider APIs.
struct TokensView: View {
    @ObservedObject var store: Store
    @ObservedObject var tokens: TokenStore

    @AppStorage("tokens.range") private var rangeRaw = TokRange.month.rawValue
    @AppStorage("tokens.group") private var groupRaw = TokGroup.provider.rawValue
    @AppStorage("tokens.metric") private var metricRaw = TokMetric.tokens.rawValue
    @State private var filter = TokFilter()
    @State private var showAllRows = false
    @State private var chartAsTable = false
    @State private var planTarget: PlanTarget?
    @State private var labelTarget: LabelTarget?
    @State private var connectTarget: ConnectTarget?

    private var range: TokRange { TokRange(rawValue: rangeRaw) ?? .month }
    private var group: TokGroup { TokGroup(rawValue: groupRaw) ?? .provider }
    private var metric: TokMetric { TokMetric(rawValue: metricRaw) ?? .tokens }

    var body: some View {
        Group {
            if let d = tokens.dashboard {
                content(d)
            } else if let err = tokens.lastError {
                ContentUnavailableView {
                    Label("Can't Read Token Usage", systemImage: "exclamationmark.triangle")
                } description: {
                    Text(err)
                } actions: {
                    Button("Try Again") { Task { await tokens.load(cached: false) } }
                }
            } else {
                VStack(spacing: 10) {
                    ProgressView().controlSize(.small)
                    Text("Reading your logs…").font(TypeScale.body).foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .onAppear {
            let s = store
            tokens.onToast = { [weak s] text, ok in s?.showToast(text, ok: ok) }
            tokens.appear()
        }
        .onDisappear { tokens.disappear() }
        .background(WindowReader { tokens.attach(window: $0) })
        .sheet(item: $planTarget) { t in
            PlanSheet(target: t, catalog: tokens.settings?.catalog ?? []) { action in
                planTarget = nil
                Task {
                    switch action {
                    case let .save(name, price, currency, since, until):
                        await tokens.setPlan(account: t.account, name: name, price: price, currency: currency, since: since, until: until)
                    case .none:
                        await tokens.setNoPlan(account: t.account)
                    case .reset:
                        await tokens.resetPlan(account: t.account)
                    }
                }
            } onCancel: {
                planTarget = nil
            }
            .task { if tokens.settings == nil { await tokens.loadSettings() } }
        }
        .sheet(item: $labelTarget) { t in
            TokenLabelSheet(target: t) { label in
                labelTarget = nil
                Task { await tokens.setLabel(account: t.account, label: label) }
            } onCancel: {
                labelTarget = nil
            }
        }
        .sheet(item: $connectTarget) { t in
            ConnectSheet(target: t, tokens: tokens) { connectTarget = nil }
        }
    }

    // MARK: Page

    @ViewBuilder
    private func content(_ d: TokenDashboard) -> some View {
        let f = sanitized(filter, d)
        let s = d.slice(range: range, group: group, metric: metric, filter: f)
        Form {
            Section {
                LiveRows(d: d)
            } header: {
                VStack(alignment: .leading, spacing: 20) {
                    header(d)
                    notices(d)
                    Text("Right now").font(TypeScale.bodyStrong)
                }
            }

            Section {
                KPIBlock(d: d, s: s)
            } header: {
                controls(d)
            }

            Section {
                overTime(d, s)
            } header: {
                chartHeader
            }

            Section {
                breakdown(d, s)
            } header: {
                Text("By \(group.title.lowercased())")
            }

            Section {
                MixRows(d: d, s: s)
            } header: {
                Text("Token mix")
            }

            Section {
                activity(d, s, f)
            } header: {
                Text("Activity")
            }

            Section {
                subscriptions(d, s)
            } header: {
                Text("Subscriptions")
            } footer: {
                Text("API value is what the same tokens would cost at each provider's list prices. Plans are prorated by day.")
                    .font(TypeScale.small)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }

            Section {
                sessions(d, s)
            } header: {
                Text("Top sessions")
            }

            Section {
                insights(d, s, f)
            } header: {
                Text("Insights")
            }

            Section {
                DataRows(d: d, store: store, tokens: tokens, connect: { connectTarget = ConnectTarget(provider: $0) })
            } header: {
                Text("Data")
            } footer: {
                Text("Dial reads the transcripts Claude Code, Claude Desktop, Codex, Antigravity and Gemini CLI keep on this Mac and on your servers, and keeps what it has read even after the apps delete old logs. Personal plans have no usage history API; connect an Admin API key to add an organization's API usage.")
                    .font(TypeScale.small)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .formStyle(.grouped)
    }

    private func sanitized(_ f: TokFilter, _ d: TokenDashboard) -> TokFilter {
        var f = f
        if let p = f.platform, p >= d.platforms.count { f.platform = nil }
        if let a = f.account {
            if a >= d.accounts.count { f.account = nil }
            else if let p = f.platform, d.accounts[a].platform != d.platforms[p].id { f.account = nil }
        }
        if let m = f.machine, m >= d.machines.count { f.machine = nil }
        return f
    }

    // MARK: Header

    private func header(_ d: TokenDashboard) -> some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Tokens & Cost")
                    .font(TypeScale.display)
                    .tracking(-0.3)
                Text(subtitle(d))
                    .font(TypeScale.body)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 12)
            if tokens.syncing {
                HStack(spacing: 8) {
                    Text(tokens.syncText ?? "Syncing…")
                        .font(TypeScale.small)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: 220, alignment: .trailing)
                    ProgressView().controlSize(.small)
                }
            } else {
                IconButton(symbol: "arrow.clockwise", help: "Read new logs, servers and connected APIs") { tokens.sync() }
            }
            MoreMenu(help: "More") {
                Button("Export CSV…") { tokens.exportCSV() }
                Button("Import Claude Spend Report…") { tokens.importCSV() }
                Divider()
                Picker("Show Costs In", selection: Binding(
                    get: { d.currency },
                    set: { c in Task { await tokens.setCurrency(c) } }
                )) {
                    Text("US Dollars ($)").tag("USD")
                    Text("Euros (€)").tag("EUR")
                }
                Divider()
                Button("Re-read All Logs") { tokens.sync(full: true) }
                Button("Show Data in Finder") {
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: NSHomeDirectory() + "/.dial/tokens")])
                }
            }
        }
        .padding(.top, 4)
        .textCase(nil)
        .foregroundStyle(.primary)
    }

    private func subtitle(_ d: TokenDashboard) -> String {
        var parts: [String] = []
        if let first = TokDate.day(d.firstDay), d.totals.tokens > 0 {
            parts.append("Since \(TokFmt.dayShortFormatter.string(from: first)) \(Calendar.current.component(.year, from: first))")
        }
        parts.append("\(d.totals.activeDays) active days")
        parts.append("\(TokFmt.tokens(d.totals.tokens)) tokens")
        return parts.joined(separator: " · ")
    }

    @ViewBuilder
    private func notices(_ d: TokenDashboard) -> some View {
        let stale = (d.remotes ?? []).filter { !$0.ok && $0.disabled != true && ($0.message ?? "").contains("too old") }
        ForEach(stale) { r in
            Notice(symbol: "arrow.down.circle", tint: .secondary,
                   text: "Update dial on \(r.name) to keep its usage up to date.",
                   actionTitle: "Update", action: { store.startInstallRemote(r.name) })
        }
    }

    // MARK: Filters

    private func controls(_ d: TokenDashboard) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Range", selection: $rangeRaw) {
                ForEach(TokRange.allCases) { Text($0.short).tag($0.rawValue).help($0.title) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(maxWidth: 380)

            HStack(spacing: 6) {
                Picker("Provider", selection: $filter.platform) {
                    Text("All providers").tag(Int?.none)
                    Divider()
                    ForEach(Array(d.platforms.enumerated()), id: \.offset) { i, p in
                        Text(p.name).tag(Int?.some(i))
                    }
                }
                .labelsHidden()
                .fixedSize()

                Picker("Account", selection: $filter.account) {
                    Text("All accounts").tag(Int?.none)
                    Divider()
                    ForEach(accountChoices(d), id: \.self) { i in
                        Text(d.accounts[i].label).tag(Int?.some(i))
                    }
                }
                .labelsHidden()
                .fixedSize()

                let machines = machineChoices(d)
                if machines.count > 1 {
                    Picker("Machine", selection: $filter.machine) {
                        Text("All machines").tag(Int?.none)
                        Divider()
                        ForEach(machines, id: \.self) { i in
                            Text(d.name(.machine, i)).tag(Int?.some(i))
                        }
                    }
                    .labelsHidden()
                    .fixedSize()
                }

                Spacer(minLength: 0)
                if !filter.isEmpty {
                    Button("Clear Filters") { filter = TokFilter() }
                        .buttonStyle(.link)
                        .font(TypeScale.small)
                }
            }
            .controlSize(.small)
            .onChange(of: filter.platform) { _, _ in
                if let a = filter.account, let p = filter.platform, d.accounts[safe: a]?.platform != d.platforms[safe: p]?.id {
                    filter.account = nil
                }
            }
        }
        .textCase(nil)
        .foregroundStyle(.primary)
    }

    private func machineChoices(_ d: TokenDashboard) -> [Int] {
        var used = Set<Int>()
        for f in d.facts { used.insert(Int(f[F.machine])) }
        return d.machines.indices.filter { used.contains($0) }
    }

    private func accountChoices(_ d: TokenDashboard) -> [Int] {
        var used = Set<Int>()
        for f in d.facts { used.insert(Int(f[F.account])) }
        return d.accounts.indices.filter { i in
            used.contains(i) && (filter.platform.map { d.accounts[i].platform == d.platforms[safe: $0]?.id } ?? true)
        }
        .sorted { d.accounts[$0].label.localizedCaseInsensitiveCompare(d.accounts[$1].label) == .orderedAscending }
    }

    // MARK: Over time

    private var chartHeader: some View {
        HStack(spacing: 8) {
            Text("Over time")
            Spacer(minLength: 8)
            Picker("Measure", selection: $metricRaw) {
                ForEach(TokMetric.allCases) { Text($0.title).tag($0.rawValue) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
            Picker("Group by", selection: $groupRaw) {
                ForEach(TokGroup.allCases) { Text("By \($0.title.lowercased())").tag($0.rawValue) }
            }
            .labelsHidden()
            .fixedSize()
            IconButton(symbol: chartAsTable ? "chart.bar.xaxis" : "tablecells",
                       help: chartAsTable ? "Show as chart" : "Show as table") { chartAsTable.toggle() }
        }
        .controlSize(.small)
        .textCase(nil)
    }

    @ViewBuilder
    private func overTime(_ d: TokenDashboard, _ s: TokSlice) -> some View {
        if s.totals.tokens == 0 && s.totals.cost == 0 {
            Text("No usage in this range.").foregroundStyle(.secondary)
        } else if chartAsTable {
            BucketTable(d: d, s: s)
        } else {
            VStack(alignment: .leading, spacing: 10) {
                StackedBarChart(buckets: s.buckets, series: s.series, unit: s.unit, metric: metric, dashboard: d)
                if s.series.count > 1 {
                    SeriesLegend(series: s.series)
                }
                if s.range == .today && group.hourColumn == nil {
                    Text("Hourly totals carry no \(group.title.lowercased()); the table below splits today by \(group.title.lowercased()).")
                        .font(TypeScale.small)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.vertical, 4)
        }
    }

    // MARK: Breakdown

    @ViewBuilder
    private func breakdown(_ d: TokenDashboard, _ s: TokSlice) -> some View {
        let total = s.rows.map { $0.agg.value(metric) }.reduce(0, +)
        let limit = 10
        let rows = showAllRows ? s.rows : Array(s.rows.prefix(limit))
        if rows.isEmpty {
            Text("No usage in this range.").foregroundStyle(.secondary)
        }
        ForEach(rows) { r in
            BreakdownRow(d: d, row: r, metric: metric, total: total)
                .contextMenu { rowMenu(d, r) }
        }
        if s.rows.count > limit {
            Button(showAllRows ? "Show Fewer" : "Show All \(s.rows.count) \(group.plural.capitalized)") { showAllRows.toggle() }
                .buttonStyle(.link)
        }
    }

    @ViewBuilder
    private func rowMenu(_ d: TokenDashboard, _ r: TokRow) -> some View {
        switch group {
        case .account:
            let a = d.accounts[r.id]
            if a.isUnattributed {
                let choices = d.accounts.filter { $0.platform == a.platform && !$0.isUnattributed && $0.known }
                Menu("Count Towards") {
                    ForEach(choices, id: \.id) { c in
                        Button(c.label) { Task { await tokens.assign(platform: a.platform, to: c.id) } }
                    }
                    if choices.isEmpty { Text("No saved \(platformName(d, a.platform)) accounts") }
                }
                if tokens.settings?.assign?["unknown:\(a.platform)"] != nil {
                    Button("Keep Separate") { Task { await tokens.assign(platform: a.platform, to: nil) } }
                }
            } else {
                Button("Rename…") { labelTarget = LabelTarget(account: a.id, current: a.label) }
                Button("Subscription…") { planTarget = planTarget(d, account: r.id) }
            }
            Button("Show Only This Account") { filter.account = r.id }
        case .provider:
            Button("Show Only \(r.name)") { filter.platform = r.id }
        case .machine:
            Button("Show Only \(r.name)") { filter.machine = r.id }
        default:
            EmptyView()
        }
    }

    private func platformName(_ d: TokenDashboard, _ id: String) -> String {
        d.platforms.first { $0.id == id }?.name ?? id
    }

    private func planTarget(_ d: TokenDashboard, account i: Int) -> PlanTarget {
        let a = d.accounts[i]
        let current = (d.subscriptions ?? []).filter { $0.account == i }.last
        return PlanTarget(account: a.id, label: a.label, platform: a.platform, current: current)
    }

    // MARK: Activity

    @ViewBuilder
    private func activity(_ d: TokenDashboard, _ s: TokSlice, _ f: TokFilter) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Last 12 months").font(TypeScale.smallStrong)
                Spacer()
                HeatLegend()
            }
            CalendarHeatmap(values: d.daily(metric, filter: f), costs: d.daily(.cost, filter: f), dashboard: d, metric: metric)
        }
        .padding(.vertical, 4)
        VStack(alignment: .leading, spacing: 8) {
            Text("By hour of the week · \(s.range.title.lowercased())").font(TypeScale.smallStrong)
            HourHeatmap(grid: s.hourGrid, metric: metric, dashboard: d)
        }
        .padding(.vertical, 4)
    }

    // MARK: Subscriptions

    @ViewBuilder
    private func subscriptions(_ d: TokenDashboard, _ s: TokSlice) -> some View {
        let subs = d.subscriptions ?? []
        let byAccount = Dictionary(grouping: subs, by: \.account)
        let usage = Dictionary(uniqueKeysWithValues: d.slice(range: range, group: .account, metric: .cost, filter: TokFilter()).rows.map { ($0.id, $0.agg) })
        let planUSD = d.subscriptionUSD(start: s.start, end: s.end)
        let valueUSD = byAccount.keys.reduce(0.0) { $0 + Double(usage[$1]?.cost ?? 0) / 1e6 }

        if !subs.isEmpty {
            LabeledContent {
                VStack(alignment: .trailing, spacing: 2) {
                    Text(TokFmt.moneyFull(d, planUSD)).font(TypeScale.bodyStrong.monospacedDigit())
                    if planUSD > 0 && valueUSD > 0 {
                        Text("usage worth \(TokFmt.money(d, valueUSD)) · \(multiple(valueUSD / planUSD))")
                            .font(TypeScale.small.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
            } label: {
                Text("Plans · \(range.title.lowercased())")
                Text("\(subs.count) plan\(subs.count == 1 ? "" : "s"), \(TokFmt.money(d, monthlyUSD(d))) a month now")
            }
        }
        ForEach(byAccount.keys.sorted { (usage[$0]?.cost ?? 0) > (usage[$1]?.cost ?? 0) }, id: \.self) { i in
            let list = byAccount[i] ?? []
            let a = d.accounts[safe: i]
            let acctPlan = d.subscriptionUSD(start: s.start, end: s.end, account: i)
            let v = Double(usage[i]?.cost ?? 0) / 1e6
            LabeledContent {
                HStack(spacing: 10) {
                    VStack(alignment: .trailing, spacing: 2) {
                        Text(TokFmt.money(d, v)).font(TypeScale.body.monospacedDigit())
                        Text(acctPlan > 0 ? "\(multiple(v / acctPlan)) its \(TokFmt.money(d, acctPlan)) plan" : "API value")
                            .font(TypeScale.small.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                    Button("Edit") { planTarget = planTarget(d, account: i) }
                        .controlSize(.small)
                }
            } label: {
                Text(a?.label ?? "Account")
                Text(list.map { planLine(d, $0) }.joined(separator: " → "))
            }
        }
        let unplanned = usage.keys.filter { byAccount[$0] == nil && !(d.accounts[safe: $0]?.isUnattributed ?? true) && (d.accounts[safe: $0].map { !$0.id.hasPrefix("org:") } ?? false) }
            .sorted { (usage[$0]?.cost ?? 0) > (usage[$1]?.cost ?? 0) }
        if !unplanned.isEmpty {
            DisclosureGroup("\(unplanned.count) account\(unplanned.count == 1 ? "" : "s") without a plan") {
                ForEach(unplanned, id: \.self) { i in
                    LabeledContent {
                        HStack(spacing: 10) {
                            Text(TokFmt.money(d, Double(usage[i]?.cost ?? 0) / 1e6))
                                .font(TypeScale.small.monospacedDigit())
                                .foregroundStyle(.secondary)
                            Button("Add Plan…") { planTarget = planTarget(d, account: i) }
                                .controlSize(.small)
                        }
                    } label: {
                        Text(d.accounts[i].label)
                    }
                }
            }
        }
        if subs.isEmpty && unplanned.isEmpty {
            Text("No subscriptions yet.").foregroundStyle(.secondary)
        }
    }

    private func planLine(_ d: TokenDashboard, _ sub: TokSubscription) -> String {
        let sym = sub.currency == "EUR" ? "€" : "$"
        let price = sub.price.truncatingRemainder(dividingBy: 1) == 0 ? String(format: "%.0f", sub.price) : String(format: "%.2f", sub.price)
        var s = "\(sub.name), \(sym)\(price)/mo"
        if sub.default == true { s += " (detected)" }
        return s
    }

    private func monthlyUSD(_ d: TokenDashboard) -> Double {
        (d.subscriptions ?? []).filter { ($0.until ?? "9999") >= d.today }.reduce(0) { $0 + d.usd($1.price, currency: $1.currency) }
    }

    private func multiple(_ x: Double) -> String {
        if x >= 10 { return "\(Int(x.rounded()))×" }
        return String(format: "%.1f×", x)
    }

    // MARK: Sessions

    @ViewBuilder
    private func sessions(_ d: TokenDashboard, _ s: TokSlice) -> some View {
        if s.sessions.isEmpty {
            Text("No sessions in this range.").foregroundStyle(.secondary)
        }
        ForEach(s.sessions.prefix(8)) { x in
            LabeledContent {
                VStack(alignment: .trailing, spacing: 2) {
                    Text(metric == .cost ? TokFmt.money(d, Double(x.costMicros) / 1e6) : TokFmt.tokens(x.tokens))
                        .font(TypeScale.body.monospacedDigit())
                    Text(metric == .cost ? "\(TokFmt.tokens(x.tokens)) tokens" : TokFmt.money(d, Double(x.costMicros) / 1e6))
                        .font(TypeScale.small.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
            } label: {
                Text(sessionTitle(x)).lineLimit(1).truncationMode(.tail)
                Text(sessionDetail(d, x)).lineLimit(1).truncationMode(.middle)
            }
        }
    }

    private func sessionTitle(_ x: TokSession) -> String {
        let t = (x.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return t.isEmpty ? "Untitled session" : t
    }

    private func sessionDetail(_ d: TokenDashboard, _ x: TokSession) -> String {
        var parts: [String] = []
        let proj = d.name(.project, x.project)
        if proj != "No project" { parts.append(proj) }
        parts.append(d.name(.model, x.model))
        parts.append(d.name(.app, x.app))
        parts.append(TokFmt.dayShortFormatter.string(from: Date(timeIntervalSince1970: TimeInterval(x.end))))
        return parts.joined(separator: " · ")
    }

    // MARK: Insights

    @ViewBuilder
    private func insights(_ d: TokenDashboard, _ s: TokSlice, _ f: TokFilter) -> some View {
        let list = d.insights(filter: f, metric: metric) + sliceInsights(d, s)
        ForEach(list) { i in
            LabeledContent {
                VStack(alignment: .trailing, spacing: 2) {
                    Text(i.value).font(TypeScale.body.monospacedDigit())
                    if let detail = i.detail {
                        Text(detail).font(TypeScale.small).foregroundStyle(.secondary)
                    }
                }
            } label: {
                Label(i.title, systemImage: i.symbol)
            }
        }
    }

    private func sliceInsights(_ d: TokenDashboard, _ s: TokSlice) -> [TokInsight] {
        var out: [TokInsight] = []
        if s.cacheSavingsUSD > 0 {
            out.append(TokInsight(id: "cache", symbol: "bolt", title: "Saved by prompt caching",
                                  value: TokFmt.money(d, s.cacheSavingsUSD),
                                  detail: "Cache reads vs. full input price, \(range.title.lowercased())"))
        }
        let models = d.slice(range: range, group: .model, metric: .tokens, filter: s.filter)
        if let top = models.rows.first, s.totals.tokens > 0 {
            out.append(TokInsight(id: "model", symbol: "cpu", title: "Most used model",
                                  value: top.name,
                                  detail: "\(TokFmt.percent(Double(top.agg.tokens) / Double(s.totals.tokens))) of tokens, \(range.title.lowercased())"))
        }
        var best = (0, 0, 0.0)
        for r in 0..<7 { for h in 0..<24 where s.hourGrid[r][h] > best.2 { best = (r, h, s.hourGrid[r][h]) } }
        if best.2 > 0 {
            out.append(TokInsight(id: "hour", symbol: "clock", title: "Busiest hour",
                                  value: "\(Calendar.current.weekdaySymbols[(best.0 + 1) % 7]) \(String(format: "%02d:00", best.1))",
                                  detail: range.title))
        }
        if s.unpricedTokens > 0 {
            out.append(TokInsight(id: "unpriced", symbol: "questionmark.circle", title: "Without a public price",
                                  value: TokFmt.tokens(s.unpricedTokens),
                                  detail: "Counted in tokens, not in cost"))
        }
        return out
    }
}

// MARK: - Live

private struct LiveRows: View {
    let d: TokenDashboard
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var today: TokAgg {
        var a = TokAgg()
        for f in d.facts where Int(f[F.day]) == d.todayOffset { a.add(f) }
        return a
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 28) { figures }
                VStack(alignment: .leading, spacing: 10) { figures }
            }
            VStack(spacing: 3) {
                Sparkline(values: d.recent.perMinute.map(Double.init))
                    .frame(height: 34)
                HStack {
                    Text("60 min ago")
                    Spacer()
                    Text("\(TokFmt.tokens(d.recent.perMinute.max() ?? 0)) peak per minute")
                    Spacer()
                    Text("Now")
                }
                .font(.system(size: 9))
                .foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 4)
    }

    @ViewBuilder
    private var figures: some View {
        figure("Last hour", d.recent.lastHour.tokens, d.recent.lastHour.costMicros, d.recent.lastHour.requests, large: true)
        figure("Last 5 hours", d.recent.last5h.tokens, d.recent.last5h.costMicros, d.recent.last5h.requests)
        figure("Today", today.tokens, today.cost, today.requests)
    }

    private func figure(_ label: String, _ tokens: Int64, _ cost: Int64, _ requests: Int64, large: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label).font(TypeScale.small).foregroundStyle(.secondary)
            Text(TokFmt.tokens(tokens))
                .font(.system(size: large ? 28 : 22, weight: .semibold, design: .rounded))
                .contentTransition(.numericText(value: Double(tokens)))
                .animation(reduceMotion ? nil : .snappy, value: tokens)
            Text("\(TokFmt.money(d, Double(cost) / 1e6)) · \(TokFmt.count(requests)) requests")
                .font(TypeScale.small.monospacedDigit())
                .foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
    }
}

// MARK: - KPIs

private struct KPIBlock: View {
    let d: TokenDashboard
    let s: TokSlice

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(TokFmt.tokens(s.totals.tokens))
                    .font(.system(size: 44, weight: .semibold))
                    .tracking(-0.6)
                Text("tokens").font(TypeScale.body).foregroundStyle(.secondary)
                if let prev = s.previous, let delta = TokFmt.delta(Double(s.totals.tokens), Double(prev.tokens)) {
                    DeltaText(delta: delta, note: s.range.comparison)
                }
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 138), spacing: 14, alignment: .topLeading)], alignment: .leading, spacing: 16) {
                StatTile(label: "At API prices", value: TokFmt.money(d, Double(s.totals.cost) / 1e6),
                         delta: s.previous.flatMap { TokFmt.delta(Double(s.totals.cost), Double($0.cost)) },
                         note: s.unpricedTokens > 0 ? "\(TokFmt.tokens(s.unpricedTokens)) unpriced" : nil)
                StatTile(label: "Requests", value: TokFmt.count(s.totals.requests),
                         delta: s.previous.flatMap { TokFmt.delta(Double(s.totals.requests), Double($0.requests)) })
                StatTile(label: "Sessions", value: TokFmt.count(Int64(s.sessionCount)))
                StatTile(label: "Served from cache", value: s.totals.cacheHitRate.map(TokFmt.percent) ?? "–",
                         note: "of prompt tokens")
                StatTile(label: "Per active day", value: TokFmt.tokens(s.activeDays > 0 ? s.totals.tokens / Int64(s.activeDays) : 0),
                         note: "\(s.activeDays) active day\(s.activeDays == 1 ? "" : "s")")
                StatTile(label: "Output", value: TokFmt.tokens(s.totals.output),
                         note: s.totals.reasoning > 0 ? "\(TokFmt.tokens(s.totals.reasoning)) reasoning" : nil)
            }
        }
        .padding(.vertical, 6)
    }
}

private struct StatTile: View {
    let label: String
    let value: String
    var delta: String?
    var note: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).font(TypeScale.small).foregroundStyle(.secondary).lineLimit(1)
            Text(value).font(.system(size: 19, weight: .semibold)).lineLimit(1).minimumScaleFactor(0.7)
            if let delta {
                Text(delta).font(TypeScale.small.monospacedDigit()).foregroundStyle(.secondary)
            } else if let note {
                Text(note).font(TypeScale.small).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

private struct DeltaText: View {
    let delta: String
    let note: String

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: delta.hasPrefix("+") ? "arrow.up.right" : (delta.hasPrefix("−") ? "arrow.down.right" : "equal"))
                .font(.system(size: 10, weight: .semibold))
            Text("\(delta) \(note)")
        }
        .font(TypeScale.small.monospacedDigit())
        .foregroundStyle(.secondary)
    }
}

// MARK: - Rows

private struct BreakdownRow: View {
    let d: TokenDashboard
    let row: TokRow
    let metric: TokMetric
    let total: Double

    var body: some View {
        let v = row.agg.value(metric)
        let color = ChartInk.series(row.series?.slot)
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .center, spacing: 10) {
                RoundedRectangle(cornerRadius: 2.5, style: .continuous)
                    .fill(color)
                    .frame(width: 9, height: 9)
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.name).lineLimit(1).truncationMode(.middle)
                    if let detail = row.detail, !detail.isEmpty {
                        Text(detail).font(TypeScale.small).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    }
                }
                Spacer(minLength: 8)
                VStack(alignment: .trailing, spacing: 2) {
                    Text(TokFmt.value(v, metric, d)).font(TypeScale.body.monospacedDigit())
                    Text(secondary).font(TypeScale.small.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            ShareBar(fraction: total > 0 ? v / total : 0, color: color)
                .padding(.leading, 19)
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }

    private var secondary: String {
        let share = total > 0 ? TokFmt.percent(row.agg.value(metric) / total) : "–"
        let other = metric == .tokens ? TokFmt.money(d, Double(row.agg.cost) / 1e6) : "\(TokFmt.tokens(row.agg.tokens)) tok"
        return "\(share) · \(other)"
    }
}

private struct MixRows: View {
    let d: TokenDashboard
    let s: TokSlice

    var body: some View {
        let t = s.totals
        let parts: [(String, String, Int64, Int)] = [
            ("Input", "New prompt tokens", t.input, 4),
            ("Cache writes", "Prompt stored for reuse", t.cacheWrite, 5),
            ("Cache reads", "Prompt reused from cache", t.cacheRead, 6),
            ("Output", "Generated, including reasoning", t.output, 7),
        ]
        let total = Double(max(t.tokens, 1))
        SegmentedBar(parts: parts.map { SegmentedBar.Part(id: $0.3, value: Double($0.2), color: ChartInk.slots[$0.3]) })
            .padding(.vertical, 6)
        ForEach(parts, id: \.3) { p in
            LabeledContent {
                HStack(spacing: 10) {
                    Text(TokFmt.tokens(p.2)).font(TypeScale.body.monospacedDigit())
                    Text(TokFmt.percent(Double(p.2) / total))
                        .font(TypeScale.small.monospacedDigit())
                        .foregroundStyle(.secondary)
                        .frame(minWidth: 34, alignment: .trailing)
                }
            } label: {
                HStack(spacing: 8) {
                    RoundedRectangle(cornerRadius: 2.5, style: .continuous).fill(ChartInk.slots[p.3]).frame(width: 9, height: 9)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(p.0)
                        Text(p.1).font(TypeScale.small).foregroundStyle(.secondary)
                    }
                }
            }
        }
    }
}

private struct BucketTable: View {
    let d: TokenDashboard
    let s: TokSlice

    var body: some View {
        let rows = s.buckets.filter { $0.total > 0 }.reversed().prefix(60)
        ForEach(Array(rows)) { b in
            LabeledContent {
                Text(TokFmt.value(b.total, s.metric, d)).font(TypeScale.body.monospacedDigit())
            } label: {
                Text(TokFmt.bucketLabel(b, s.unit))
                Text(top(b))
            }
        }
    }

    private func top(_ b: TokBucket) -> String {
        b.values.sorted { $0.value > $1.value }.prefix(3).compactMap { id, v in
            guard let sr = s.series.first(where: { $0.id == id }) else { return nil }
            return "\(sr.name) \(TokFmt.value(v, s.metric, d))"
        }
        .joined(separator: " · ")
    }
}

// MARK: - Data sources

private struct DataRows: View {
    let d: TokenDashboard
    @ObservedObject var store: Store
    @ObservedObject var tokens: TokenStore
    let connect: (String) -> Void

    var body: some View {
        Toggle(isOn: Binding(get: { tokens.backgroundOn }, set: { tokens.setBackground($0) })) {
            Text("Track in the background")
            Text(backgroundDetail)
        }
        ForEach(d.sources ?? [], id: \.key) { src in
            LabeledContent {
                VStack(alignment: .trailing, spacing: 2) {
                    Text(TokFmt.tokens(src.tokens)).font(TypeScale.body.monospacedDigit())
                    Text("\(TokFmt.count(Int64(src.records))) requests").font(TypeScale.small.monospacedDigit()).foregroundStyle(.secondary)
                }
            } label: {
                Text(src.name)
                Text(sourceDetail(src))
            }
        }
        ForEach(d.remotes ?? []) { r in
            LabeledContent {
                if !r.ok && (r.message ?? "").contains("too old") {
                    Button("Update Dial") { store.startInstallRemote(r.name) }.controlSize(.small)
                } else {
                    Text(remoteState(r)).font(TypeScale.small).foregroundStyle(.secondary)
                }
            } label: {
                Label(r.name, systemImage: "server.rack")
                Text(remoteDetail(r))
            }
        }
        if !(d.remotes ?? []).isEmpty || tokens.settings?.skipRemotes == true {
            Toggle("Include servers", isOn: Binding(
                get: { !(tokens.settings?.skipRemotes ?? false) },
                set: { on in Task { await tokens.setIncludeServers(on) } }
            ))
        }
        officialRow(provider: "anthropic", title: "Anthropic API", source: d.official?.anthropic)
        officialRow(provider: "openai", title: "OpenAI API", source: d.official?.openai)
        ForEach(d.official?.imports ?? []) { im in
            LabeledContent {
                HStack(spacing: 8) {
                    Text(TokFmt.moneyFull(d, im.totals.netUsd ?? im.totals.grossUsd ?? 0)).font(TypeScale.small.monospacedDigit())
                    Button {
                        Task { await tokens.removeImport(im.id) }
                    } label: {
                        Image(systemName: "minus.circle")
                    }
                    .buttonStyle(.borderless)
                    .help("Remove this import")
                }
            } label: {
                Label(im.file, systemImage: "doc.text")
                Text(importDetail(im))
            }
        }
        LabeledContent {
            Button("Import…") { tokens.importCSV() }.controlSize(.small)
        } label: {
            Text("Claude Team spend report")
            Text("CSV from claude.ai › Analytics, for seats Dial can't read")
        }
        ForEach(d.warnings ?? [], id: \.self) { w in
            Label(w, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
        }
        .task { if tokens.settings == nil { await tokens.loadSettings() } }
    }

    private var backgroundDetail: String {
        guard tokens.backgroundOn else { return "Off: servers and APIs update only while this page is open" }
        var s = "About every \(Int(TokenStore.backgroundInterval / 60)) minutes at low priority, while Dial runs"
        if let at = tokens.lastChecked {
            s += " · last checked " + at.formatted(.relative(presentation: .named))
        }
        return s
    }

    @ViewBuilder
    private func officialRow(provider: String, title: String, source: TokOfficialSource?) -> some View {
        LabeledContent {
            if source?.connected == true {
                Menu("Connected") {
                    Button("Sync Now") { tokens.sync() }
                    Button("Disconnect", role: .destructive) { Task { await tokens.disconnect(provider: provider) } }
                }
                .fixedSize()
                .controlSize(.small)
            } else {
                Button("Connect…") { connect(provider) }.controlSize(.small)
            }
        } label: {
            Text(title)
            Text(officialDetail(provider, source))
        }
    }

    private func officialDetail(_ provider: String, _ s: TokOfficialSource?) -> String {
        guard let s, s.connected else {
            return provider == "anthropic" ? "Console organization usage and cost, with an Admin key" : "Platform organization usage and cost, with an Admin key"
        }
        if let e = s.error, !e.isEmpty { return e }
        var parts: [String] = []
        if let org = s.org, !org.isEmpty { parts.append(org) }
        if let first = s.firstDay, let last = s.lastDay { parts.append("\(first) – \(last)") }
        if let c = s.costUsd, c > 0 { parts.append(TokFmt.moneyFull(d, c) + " billed") }
        if let at = TokDate.parse(s.syncedAt) { parts.append("synced \(Fmt.ago(at))") }
        return parts.isEmpty ? "Waiting for the first sync" : parts.joined(separator: " · ")
    }

    private func sourceDetail(_ s: TokSource) -> String {
        var parts = ["\(s.files) logs"]
        if s.machine != "local" { parts.append(s.machine) }
        if let first = s.first, let last = s.last { parts.append("\(first) – \(last)") }
        if s.keptDeleted > 0 { parts.append("\(s.keptDeleted) kept after deletion") }
        if s.errors > 0 { parts.append("\(s.errors) unreadable") }
        return parts.joined(separator: " · ")
    }

    private func remoteDetail(_ r: TokRemote) -> String {
        let counted = r.records > 0 ? "\(TokFmt.count(Int64(r.records))) requests from \(r.files) logs" : nil
        if r.ok { return counted ?? "No usage yet" }
        if (r.message ?? "").contains("too old") {
            return [counted, "needs a newer dial to update"].compactMap { $0 }.joined(separator: " · ")
        }
        return [counted, r.message].compactMap { $0 }.joined(separator: " · ")
    }

    private func remoteState(_ r: TokRemote) -> String {
        if r.disabled == true { return "Off" }
        if let at = r.synced { return "Synced \(Fmt.ago(at))" }
        return "Not synced yet"
    }

    private func importDetail(_ im: TokImport) -> String {
        var parts: [String] = []
        if let f = im.from, let t = im.to, !f.isEmpty { parts.append("\(f) – \(t)") }
        if let i = im.totals.input, let o = im.totals.output { parts.append("\(TokFmt.tokens(i)) in · \(TokFmt.tokens(o)) out") }
        return parts.joined(separator: " · ")
    }
}

/// Hands the store the window the dashboard is in, so refreshes pause while
/// it's hidden.
private struct WindowReader: NSViewRepresentable {
    let onChange: (NSWindow?) -> Void

    func makeNSView(context: Context) -> ReaderView {
        let v = ReaderView()
        v.onChange = onChange
        return v
    }

    func updateNSView(_ nsView: ReaderView, context: Context) {}

    final class ReaderView: NSView {
        var onChange: ((NSWindow?) -> Void)?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            onChange?(window)
        }
    }
}
