import SwiftUI

/// Setup problems, if any, then what Dial did recently. Expired accounts are
/// not listed here: the sidebar and their own pages already show them.
struct ActivityView: View {
    @ObservedObject var store: Store

    private var expired: [(provider: String, profile: ProfileStatus)] { store.status?.expiredProfiles ?? [] }
    private var failing: [DoctorCheck] { store.doctor?.checks.filter { !$0.ok } ?? [] }
    private var events: [ActivityEvent] { Array((store.status?.events ?? []).prefix(20)) }

    var body: some View {
        Form {
            if !failing.isEmpty {
                Section {
                    ForEach(failing) { ch in
                        LabeledContent {
                            EmptyView()
                        } label: {
                            Text(ch.label)
                            Text(ch.detail)
                        }
                    }
                } header: {
                    titled("Needs attention")
                }
            }

            Section {
                if events.isEmpty {
                    Text("Switches, sign-ins and refreshes will show up here.")
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(events) { ev in
                        LabeledContent {
                            Text(Fmt.ago(ev.at))
                                .monospacedDigit()
                                .help(Fmt.date.string(from: ev.at))
                        } label: {
                            Label {
                                Text(ev.message).lineLimit(2)
                            } icon: {
                                Image(systemName: icon(for: ev.kind))
                                    .foregroundStyle(ev.ok ? Color.secondary : Level.caution)
                            }
                        }
                    }
                }
            } header: {
                if failing.isEmpty { titled("Recent") } else { Text("Recent") }
            }
        }
        .formStyle(.grouped)
        .task { await store.refreshDoctor() }
    }

    /// The page title sits in the first section's header, above its label.
    private func titled(_ label: String) -> some View {
        VStack(alignment: .leading, spacing: 20) {
            header
            Text(label).font(TypeScale.bodyStrong)
        }
    }

    private var header: some View {
        HStack(alignment: .center, spacing: 16) {
            Text("Activity")
                .font(TypeScale.display)
                .tracking(-0.3)
            Spacer()
            MoreMenu(help: "More") {
                Button("Refresh All Logins Now") { Task { await store.runKeepAlive(silent: false) } }
                Button("Run Checks Including Servers") { Task { await store.refreshDoctor(includeRemotes: true) } }
                if !expired.isEmpty {
                    Divider()
                    Button("Remove All Expired Accounts…", role: .destructive) { removeAllExpired() }
                }
            }
        }
        .padding(.top, 4)
        .textCase(nil)
        .foregroundStyle(.primary)
    }

    private func removeAllExpired() {
        let n = expired.count
        guard Confirm.ask("Remove \(n) expired account\(n == 1 ? "" : "s")?",
                          detail: "Dial forgets these logins. You can add them again later.",
                          action: "Remove") else { return }
        Task { await store.pruneExpired(allNow: true) }
    }

    private func icon(for kind: String) -> String {
        switch kind {
        case "switch": return "arrow.left.arrow.right"
        case "refresh": return "arrow.clockwise"
        case "prune": return "trash"
        case "remote": return "server.rack"
        case "login", "import": return "person.crop.circle.badge.plus"
        case "reload": return "arrow.triangle.2.circlepath"
        default: return "circle"
        }
    }
}
