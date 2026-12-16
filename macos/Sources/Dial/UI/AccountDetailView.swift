import SwiftUI

/// One account: what it has used, the action that matters now, and its app
/// window. Labels and the rest live in the More menu.
struct AccountDetailView: View {
    @ObservedObject var store: Store
    let kind: ProviderKind
    let profile: ProfileStatus

    @State private var editingLabel = false

    private var provider: String { kind.rawValue }
    private var desk: DesktopStatus? { store.status?.desktop(kind) }
    private var busy: Bool { store.busyRef == "\(provider):\(profile.id)" }

    var body: some View {
        Form {
            if profile.isExpired {
                Section {
                    EmptyView()
                } header: {
                    VStack(alignment: .leading, spacing: 20) {
                        header
                        stateNotice
                    }
                }
            } else {
                Section {
                    usageRows
                } header: {
                    VStack(alignment: .leading, spacing: 20) {
                        header
                        stateNotice
                        Text("Usage").font(TypeScale.bodyStrong)
                    }
                } footer: {
                    staleFooter
                }
            }

            if let desktopSection = desktopRows {
                Section("App") { desktopSection }
            }
        }
        .formStyle(.grouped)
        .sheet(isPresented: $editingLabel) {
            EditLabelSheet(profile: profile) { label, note, color in
                editingLabel = false
                Task { await store.editAccount(provider, profile.id, label: label, note: note, color: color) }
            } onCancel: {
                editingLabel = false
            }
        }
    }

    // MARK: Header

    private var header: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 8) {
                    Text(profile.label)
                        .font(TypeScale.display)
                        .tracking(-0.3)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                    TagDot(color: profile.color)
                }
                if let line = identityLine {
                    Text(line)
                        .font(TypeScale.body)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }

            Spacer(minLength: 12)

            HStack(spacing: 8) {
                primaryAction
                MoreMenu(help: "More for \(profile.label)") {
                    AccountMenu(store: store, kind: kind, profile: profile, editLabel: { editingLabel = true })
                }
            }
        }
        .padding(.top, 4)
        .textCase(nil)
        .foregroundStyle(.primary)
    }

    private var identityLine: String? {
        let parts = [profile.secondaryEmail, Fmt.plan(profile.plan)].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: ", ")
    }

    @ViewBuilder
    private var primaryAction: some View {
        if busy {
            ProgressView().controlSize(.small)
        } else if profile.isExpired {
            Button("Sign In Again") { store.startRenewAccount(provider, profile) }
                .buttonStyle(.borderedProminent)
        } else if !profile.active {
            Button("Use Account") { Task { await store.use(provider, profile) } }
                .buttonStyle(.borderedProminent)
        }
    }

    @ViewBuilder
    private var stateNotice: some View {
        if profile.isExpired, let at = profile.pruneAt, at > Date() {
            Notice(symbol: "exclamationmark.triangle.fill", tint: Level.caution,
                   text: "Expired. Dial removes it in \(Fmt.countdown(at)).")
        } else if profile.isPaused, let until = profile.cooldownUntil {
            Notice(symbol: "pause.circle.fill", tint: .secondary,
                   text: "Paused until \(Fmt.clock.string(from: until)).",
                   actionTitle: "Resume", action: {
                Task { await store.setCooldown(provider, profile.id, value: "clear") }
            })
        }
    }

    // MARK: Usage

    @ViewBuilder
    private var usageRows: some View {
        let windows = profile.usage?.windows ?? []
        if windows.isEmpty {
            Text(profile.authError ?? profile.usage?.error ?? "No usage yet. Refresh to check.")
                .foregroundStyle(.secondary)
        } else {
            ForEach(windows) { w in
                UsageRow(window: w)
            }
            ForEach(profile.usage?.extra ?? []) { e in
                LabeledContent(e.label) {
                    Text(e.value).monospacedDigit()
                }
            }
        }
    }

    /// Only speaks up when the numbers above may be out of date.
    @ViewBuilder
    private var staleFooter: some View {
        if let u = profile.usage, u.stale == true, let err = u.error, !err.isEmpty {
            Text(err)
                .font(TypeScale.small)
                .foregroundStyle(Level.caution)
                .lineLimit(1)
        }
    }

    // MARK: App window

    private var desktopRows: AnyView? {
        guard let desk, desk.installed, !profile.isExpired else { return nil }
        let running = profile.desktopRunning == true
        switch kind {
        case .claude:
            guard let role = profile.desktop else {
                return AnyView(
                    LabeledContent {
                        Button("Sign In…") { store.startClaudeDesktopSignin(forProfile: profile) }
                    } label: {
                        Text("Claude window")
                        Text("Not signed in to the Claude app")
                    }
                )
            }
            let where_: String = {
                switch role {
                case "main": return running ? "Open in the main window" : "Uses the main window"
                case "window": return running ? "Open in its own window" : "Has its own window"
                default: return "Signed in, not open"
                }
            }()
            return AnyView(windowRow(title: "Claude window", detail: where_, running: running))
        case .codex:
            return AnyView(windowRow(title: "Codex window", detail: running ? "Open" : "Closed", running: running))
        case .antigravity:
            guard profile.active else { return nil }
            let pending = store.status?.provider(provider)?.pendingReload == true
            return AnyView(
                LabeledContent {
                    if desk.running {
                        Button("Reload") { Task { await store.reloadAntigravity() } }
                    }
                } label: {
                    Text("Antigravity app")
                    Text(pending ? "Still on the previous account" : (desk.running ? "Running" : "Closed"))
                }
            )
        }
    }

    private func windowRow(title: String, detail: String, running: Bool) -> some View {
        LabeledContent {
            HStack(spacing: 8) {
                if running {
                    Button("Close") { Task { await store.closeWindow(provider, profile) } }
                }
                Button(running ? "Show" : "Open") { Task { await store.focusOrOpen(provider, profile) } }
            }
        } label: {
            Text(title)
            Text(detail)
        }
    }
}

/// Name, note and color for one account. Saved together, so nothing changes
/// until you say so.
struct EditLabelSheet: View {
    let profile: ProfileStatus
    var onSave: (_ label: String?, _ note: String?, _ color: String?) -> Void
    var onCancel: () -> Void

    @State private var name = ""
    @State private var note = ""
    @State private var color = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Form {
                TextField("Name", text: $name)
                TextField("Note", text: $note, prompt: Text("Optional"))
                LabeledContent("Color") { colorPicker }
            }
            .formStyle(.grouped)
            .scrollDisabled(true)

            HStack {
                Spacer()
                Button("Cancel", role: .cancel, action: onCancel)
                    .keyboardShortcut(.cancelAction)
                Button("Save", action: save)
                    .keyboardShortcut(.defaultAction)
                    .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .padding(.horizontal, 20)
            .padding(.bottom, 16)
        }
        .frame(width: 420)
        .onAppear {
            name = profile.label
            note = profile.note ?? ""
            color = profile.color ?? ""
        }
    }

    private func save() {
        let n = name.trimmingCharacters(in: .whitespaces)
        let t = note.trimmingCharacters(in: .whitespaces)
        onSave(n != profile.label ? n : nil,
               t != (profile.note ?? "") ? t : nil,
               color != (profile.color ?? "") ? color : nil)
    }

    private var colorPicker: some View {
        HStack(spacing: 6) {
            ForEach(TagColor.choices, id: \.self) { c in
                let selected = color == c
                Button {
                    color = c
                } label: {
                    ZStack {
                        if let col = TagColor.color(c) {
                            Circle().fill(col).frame(width: 14, height: 14)
                        } else {
                            Circle().strokeBorder(Color.secondary.opacity(0.5), lineWidth: 1).frame(width: 14, height: 14)
                        }
                        if selected {
                            Circle().strokeBorder(Color.primary.opacity(0.85), lineWidth: 1.5).frame(width: 20, height: 20)
                        }
                    }
                    .frame(width: 20, height: 20)
                    .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .help(c.isEmpty ? "No color" : c.capitalized)
                .accessibilityLabel(c.isEmpty ? "No color" : c.capitalized)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
    }
}

/// One usage window: name, bar, percentage, reset.
struct UsageRow: View {
    let window: UsageWindow

    var body: some View {
        HStack(spacing: 12) {
            Text(Fmt.windowName(window.label))
                .frame(width: 128, alignment: .leading)
                .lineLimit(1)
            UsageBar(value: window.usedPercent)
            Text(Fmt.percent(window.usedPercent))
                .monospacedDigit()
                .foregroundStyle(Level.color(window.usedPercent))
                .frame(width: 40, alignment: .trailing)
            Text(window.resetsAt.map { "in \(Fmt.countdown($0))" } ?? "")
                .monospacedDigit()
                .foregroundStyle(.secondary)
                .frame(width: 64, alignment: .trailing)
                .help(window.resetsAt.map { "Resets \(Fmt.clock.string(from: $0))" } ?? "")
        }
        .accessibilityElement(children: .combine)
    }
}

struct UsageBar: View {
    var value: Double
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Capsule().fill(Color.primary.opacity(0.1))
                Capsule()
                    .fill(Level.color(value).opacity(value >= 75 ? 1 : 0.8))
                    .frame(width: max(value > 0 ? 4 : 0, geo.size.width * min(max(value, 0), 100) / 100))
            }
        }
        .frame(height: 5)
        .animation(Motion.quick(reduceMotion), value: value)
    }
}
