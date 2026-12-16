import SwiftUI

struct HealthView: View {
    @ObservedObject var store: Store

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                // Expired accounts & auto-prune
                let expired = store.status?.expiredProfiles ?? []
                if !expired.isEmpty {
                    GroupBox {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(Array(expired.enumerated()), id: \.offset) { idx, item in
                                HStack {
                                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                                    VStack(alignment: .leading, spacing: 1) {
                                        Text("\(item.profile.label) (\(Theme.kind(item.provider).title))")
                                            .font(.system(size: 12.5, weight: .medium))
                                        if let pa = item.profile.pruneAt {
                                            Text("Auto-removes in \(Fmt.until(pa)) unless signed in")
                                                .font(.system(size: 11)).foregroundStyle(.secondary)
                                        }
                                    }
                                    Spacer()
                                    Button("Sign In") { store.startRenewAccount(item.provider, item.profile) }
                                        .buttonStyle(.bordered)
                                        .controlSize(.small)
                                    Button("Remove", role: .destructive) {
                                        Task { await store.removeAccount(item.provider, item.profile) }
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.small)
                                }
                                if idx < expired.count - 1 { Divider() }
                            }
                        }
                        .padding(6)
                    } label: {
                        HStack {
                            Label("Expired Accounts (\(expired.count))", systemImage: "clock.badge.exclamationmark")
                                .foregroundStyle(.orange)
                                .font(.system(size: 13, weight: .semibold))
                            Spacer()
                            Button("Remove All Now", role: .destructive) {
                                Task { await store.pruneExpired(allNow: true) }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }
                }

                // Diagnostics
                GroupBox {
                    VStack(alignment: .leading, spacing: 8) {
                        if let doc = store.doctor {
                            ForEach(Array(doc.checks.enumerated()), id: \.element.id) { idx, ch in
                                HStack(spacing: 10) {
                                    Image(systemName: ch.ok ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                                        .foregroundStyle(ch.ok ? .green : .orange)
                                    Text(ch.label)
                                        .font(.system(size: 12.5, weight: .medium))
                                        .frame(width: 180, alignment: .leading)
                                    Text(ch.detail)
                                        .font(.system(size: 12))
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                    Spacer()
                                }
                                if idx < doc.checks.count - 1 { Divider() }
                            }
                        } else if store.doctorLoading {
                            ProgressView().controlSize(.small).padding(8)
                        }
                    }
                    .padding(6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                } label: {
                    HStack {
                        Label("Environment Checks", systemImage: "stethoscope")
                            .font(.system(size: 13, weight: .semibold))
                        Spacer()
                        Button("Check Remotes Too") {
                            Task { await store.refreshDoctor(includeRemotes: true) }
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }

                // Activity log
                GroupBox {
                    let events = store.status?.events ?? []
                    VStack(alignment: .leading, spacing: 8) {
                        if events.isEmpty {
                            Text("No recent activity yet.").font(.system(size: 12)).foregroundStyle(.secondary)
                        } else {
                            ForEach(Array(events.enumerated()), id: \.element.id) { idx, ev in
                                HStack(spacing: 8) {
                                    Image(systemName: icon(for: ev.kind))
                                        .foregroundStyle(ev.ok ? Color.secondary : Color.orange)
                                        .frame(width: 16)
                                    Text(ev.message).font(.system(size: 12))
                                    Spacer()
                                    Text(Fmt.ago(ev.at))
                                        .font(.system(size: 11).monospacedDigit())
                                        .foregroundStyle(.tertiary)
                                        .help(Fmt.fullDate.string(from: ev.at))
                                }
                                if idx < events.count - 1 { Divider() }
                            }
                        }
                    }
                    .padding(6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                } label: {
                    Label("Recent Activity", systemImage: "list.bullet.rectangle")
                        .font(.system(size: 13, weight: .semibold))
                }
            }
            .padding(20)
        }
        .navigationTitle("Health & Activity")
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button {
                    Task { await store.runKeepAlive(silent: false) }
                } label: { Label("Run Keep-Alive", systemImage: "bolt.heart") }
                Button {
                    Task { await store.refreshDoctor() }
                } label: { Label("Refresh", systemImage: "arrow.clockwise") }
            }
        }
        .task {
            await store.refreshDoctor()
        }
    }

    private func icon(for kind: String) -> String {
        switch kind {
        case "switch": return "arrow.left.arrow.right"
        case "refresh": return "arrow.clockwise"
        case "prune": return "trash"
        case "remote": return "server.rack"
        case "login", "import": return "person.badge.plus"
        case "reload": return "arrow.triangle.2.circlepath"
        default: return "circle.fill"
        }
    }
}
