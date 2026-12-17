import AppKit
import SwiftUI

struct PlanTarget: Identifiable {
    var account: String
    var label: String
    var platform: String
    var current: TokSubscription?

    var id: String { account }
}

struct LabelTarget: Identifiable {
    var account: String
    var current: String

    var id: String { account }
}

struct ConnectTarget: Identifiable {
    var provider: String
    var id: String { provider }
}

// MARK: - Subscription

enum PlanAction {
    case save(name: String, price: Double, currency: String, since: String?, until: String?)
    case none
    case reset
}

/// Sets the plan an account pays for, so the dashboard can weigh it against
/// what the same tokens would cost at API prices.
struct PlanSheet: View {
    let target: PlanTarget
    let catalog: [TokSettings.Plan]
    var onDone: (PlanAction) -> Void
    var onCancel: () -> Void

    @State private var name = ""
    @State private var price = ""
    @State private var currency = "USD"
    @State private var hasSince = false
    @State private var since = Date()
    @State private var hasUntil = false
    @State private var until = Date()

    private var presets: [TokSettings.Plan] {
        let prefix: [String]
        switch target.platform {
        case "claude": prefix = ["Claude"]
        case "codex": prefix = ["ChatGPT"]
        case "antigravity", "gemini": prefix = ["Google"]
        default: prefix = []
        }
        let matching = catalog.filter { p in prefix.contains { p.name.hasPrefix($0) } }
        return matching.isEmpty ? catalog : matching
    }

    private var parsedPrice: Double? {
        Double(price.replacingOccurrences(of: ",", with: ".").trimmingCharacters(in: .whitespaces))
    }

    private var valid: Bool {
        !name.trimmingCharacters(in: .whitespaces).isEmpty && (parsedPrice ?? -1) >= 0
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Subscription").font(TypeScale.bodyStrong)
                Text(target.label).font(TypeScale.body).foregroundStyle(.secondary)
            }

            Form {
                Picker("Plan", selection: Binding(
                    get: { presets.first { $0.name == name }?.name ?? "" },
                    set: { picked in
                        guard let p = presets.first(where: { $0.name == picked }) else { return }
                        name = p.name
                        price = TokFmt.price(p.price)
                        currency = p.currency
                    }
                )) {
                    Text("Custom").tag("")
                    Divider()
                    ForEach(presets, id: \.name) { p in
                        Text("\(p.name) · \(p.currency == "EUR" ? "€" : "$")\(TokFmt.price(p.price))").tag(p.name)
                    }
                }
                TextField("Name", text: $name, prompt: Text("Claude Max 5x"))
                HStack {
                    TextField("Price per month", text: $price, prompt: Text("100"))
                    Picker("Currency", selection: $currency) {
                        Text("USD").tag("USD")
                        Text("EUR").tag("EUR")
                    }
                    .labelsHidden()
                    .fixedSize()
                }
                Toggle("Started on a known date", isOn: $hasSince)
                if hasSince {
                    DatePicker("Since", selection: $since, displayedComponents: .date)
                }
                Toggle("Ended", isOn: $hasUntil)
                if hasUntil {
                    DatePicker("Until", selection: $until, in: (hasSince ? since : .distantPast)..., displayedComponents: .date)
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .scrollDisabled(true)
            .frame(height: hasSince || hasUntil ? (hasSince && hasUntil ? 306 : 268) : 230)

            Text("A plan without a start date counts from your first use of the account. Saving a plan with a start date after the current one keeps both, so price changes stay in the history.")
                .font(TypeScale.small)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            HStack {
                Menu("More") {
                    Button("No Subscription") { onDone(.none) }
                    if target.current?.default != true {
                        Button("Use Detected Plan") { onDone(.reset) }
                    }
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                Spacer()
                Button("Cancel", role: .cancel, action: onCancel)
                    .keyboardShortcut(.cancelAction)
                Button("Save") {
                    guard let p = parsedPrice else { return }
                    onDone(.save(name: name.trimmingCharacters(in: .whitespaces), price: p, currency: currency,
                                 since: hasSince ? TokDate.dayFormatter.string(from: since) : nil,
                                 until: hasUntil ? TokDate.dayFormatter.string(from: until) : nil))
                }
                .keyboardShortcut(.defaultAction)
                .buttonStyle(.borderedProminent)
                .disabled(!valid)
            }
        }
        .padding(20)
        .frame(width: 440)
        .onAppear {
            if let c = target.current {
                name = c.name
                price = TokFmt.price(c.price)
                currency = c.currency
                if c.default != true, let d = TokDate.day(c.since) {
                    hasSince = true
                    since = d
                }
            } else if let first = presets.first {
                name = first.name
                price = TokFmt.price(first.price)
                currency = first.currency
            }
        }
    }
}

// MARK: - Rename

struct TokenLabelSheet: View {
    let target: LabelTarget
    var onSave: (String) -> Void
    var onCancel: () -> Void

    @State private var text = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Rename Account").font(TypeScale.bodyStrong)
            TextField("Name", text: $text, prompt: Text(target.current))
                .textFieldStyle(.roundedBorder)
                .onSubmit { onSave(text) }
            Text("The name shows in the dashboard only. Leave it empty to go back to the email.")
                .font(TypeScale.small)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel, action: onCancel)
                    .keyboardShortcut(.cancelAction)
                Button("Save") { onSave(text) }
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.borderedProminent)
            }
        }
        .padding(20)
        .frame(width: 380)
        .onAppear { text = target.current }
    }
}

// MARK: - Admin API key

/// Stores an organization Admin API key in the Keychain and downloads the
/// organization's whole usage and cost history.
struct ConnectSheet: View {
    let target: ConnectTarget
    @ObservedObject var tokens: TokenStore
    var onClose: () -> Void

    @State private var key = ""
    @State private var working = false

    private var isAnthropic: Bool { target.provider == "anthropic" }
    private var title: String { isAnthropic ? "Connect Anthropic API" : "Connect OpenAI API" }
    private var consoleURL: URL {
        URL(string: isAnthropic ? "https://console.anthropic.com/settings/admin-keys"
                                : "https://platform.openai.com/settings/organization/admin-keys")!
    }
    private var prefix: String { isAnthropic ? "sk-ant-admin" : "sk-admin" }
    private var trimmed: String { key.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(TypeScale.bodyStrong)
                Text(isAnthropic
                     ? "Adds every model call your Console organization made through the API, with what it was billed, back to its first day."
                     : "Adds every completion your Platform organization made through the API, with what it was billed, back to its first day.")
                    .font(TypeScale.body)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            SecureField("Admin API key", text: $key, prompt: Text("\(prefix)…"))
                .textFieldStyle(.roundedBorder)
                .disabled(working)
                .onSubmit(connect)
            if !trimmed.isEmpty && !trimmed.hasPrefix(prefix) {
                Label("This doesn't look like an Admin key. Regular API keys can't read usage reports.", systemImage: "exclamationmark.triangle")
                    .font(TypeScale.small)
                    .foregroundStyle(.secondary)
            }
            HStack(spacing: 4) {
                Text("Only an organization admin can create one.")
                    .foregroundStyle(.secondary)
                Link("Open Admin Keys", destination: consoleURL)
            }
            .font(TypeScale.small)
            Text("The key stays in your Keychain and is only sent to \(isAnthropic ? "api.anthropic.com" : "api.openai.com"). Usage on personal Claude, ChatGPT or Gemini plans isn't part of these reports.")
                .font(TypeScale.small)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                if working {
                    ProgressView().controlSize(.small)
                    Text("Downloading usage history…").font(TypeScale.small).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Cancel", role: .cancel, action: onClose)
                    .keyboardShortcut(.cancelAction)
                    .disabled(working)
                Button("Connect", action: connect)
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.borderedProminent)
                    .disabled(trimmed.isEmpty || working)
            }
        }
        .padding(20)
        .frame(width: 460)
    }

    private func connect() {
        guard !trimmed.isEmpty, !working else { return }
        working = true
        let k = trimmed
        Task {
            let ok = await tokens.connect(provider: target.provider, key: k)
            working = false
            if ok {
                key = ""
                onClose()
            }
        }
    }
}
