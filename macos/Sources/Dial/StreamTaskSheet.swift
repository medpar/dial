import AppKit
import SwiftUI

/// Native modal sheet that drives long-running CLI tasks (`add`, `login`,
/// `desktop add`, `remote seed`, `remote install`) over NDJSON without ever
/// opening Terminal.app.
struct StreamTaskSheet: View {
    @ObservedObject var task: StreamTaskState
    var onDismiss: () -> Void

    @State private var showLogs = false
    @State private var codeInput = ""
    @State private var copiedURL = false
    @State private var copiedCode = false

    private var accent: Color { task.provider?.accent ?? .accentColor }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            // Header
            HStack(spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(statusColor.opacity(0.14))
                        .frame(width: 40, height: 40)
                    if task.running {
                        ProgressView().controlSize(.small)
                    } else if task.succeeded {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.system(size: 20))
                            .foregroundStyle(.green)
                    } else {
                        Image(systemName: "xmark.circle.fill")
                            .font(.system(size: 20))
                            .foregroundStyle(.orange)
                    }
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(task.title)
                        .font(.system(size: 15, weight: .semibold))
                    Text(task.subtitle)
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            Divider()

            // Live status line
            HStack(spacing: 8) {
                Text(task.statusText)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(task.errorText != nil ? .orange : .primary)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
            }

            if let err = task.errorText, !err.isEmpty {
                BannerBar(symbol: "exclamationmark.triangle.fill", tint: .orange, text: err)
            }

            // Device code chip (e.g. codex --device-auth)
            if let code = task.code, task.running {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Verification code")
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                        Text(code)
                            .font(.system(size: 20, weight: .bold, design: .monospaced))
                            .textSelection(.enabled)
                    }
                    Spacer()
                    Button(copiedCode ? "Copied" : "Copy Code") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(code, forType: .string)
                        copiedCode = true
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(accent)
                }
                .padding(12)
                .background(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(accent.opacity(0.08))
                )
            }

            // Browser sign-in URL card
            if let urlStr = task.url, let url = URL(string: urlStr), task.running {
                VStack(alignment: .leading, spacing: 8) {
                    Text("If your browser didn't open automatically (or to pick a different account in a private window):")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                    HStack(spacing: 8) {
                        Button {
                            NSWorkspace.shared.open(url)
                        } label: {
                            Label("Open Sign-In Page", systemImage: "safari")
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(accent)

                        Button(copiedURL ? "Copied Link" : "Copy Link") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(urlStr, forType: .string)
                            copiedURL = true
                        }
                        .buttonStyle(.bordered)
                    }
                }
                .padding(12)
                .background(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(Color.primary.opacity(0.04))
                )
            }

            // Optional manual authorization code input (for --no-browser fallback)
            if task.allowCodeInput && task.running && task.url != nil {
                HStack(spacing: 8) {
                    TextField("Paste authorization code if prompted…", text: $codeInput)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 12))
                        .onSubmit {
                            task.sendCode(codeInput)
                            codeInput = ""
                        }
                    Button("Submit") {
                        task.sendCode(codeInput)
                        codeInput = ""
                    }
                    .buttonStyle(.bordered)
                    .disabled(codeInput.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }

            // Collapsible output log
            if !task.logs.isEmpty {
                DisclosureGroup("Details (\(task.logs.count) lines)", isExpanded: $showLogs) {
                    ScrollViewReader { proxy in
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 2) {
                                ForEach(Array(task.logs.enumerated()), id: \.offset) { i, line in
                                    Text(line)
                                        .font(.system(size: 11, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                        .textSelection(.enabled)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .id(i)
                                }
                            }
                            .padding(8)
                        }
                        .frame(maxHeight: 140)
                        .background(
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .fill(Color(nsColor: .textBackgroundColor))
                        )
                        .onChange(of: task.logs.count) { _, n in
                            if n > 0 { proxy.scrollTo(n - 1, anchor: .bottom) }
                        }
                    }
                    .padding(.top, 4)
                }
                .font(.system(size: 12))
                .foregroundStyle(.secondary)
            }

            Spacer(minLength: 0)

            HStack {
                Spacer()
                if task.running {
                    Button("Cancel", role: .cancel) {
                        task.cancel()
                        onDismiss()
                    }
                    .keyboardShortcut(.escape, modifiers: [])
                } else {
                    Button(task.succeeded ? "Done" : "Close") {
                        onDismiss()
                    }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.return, modifiers: [])
                }
            }
        }
        .padding(20)
        .frame(width: 480)
        .frame(minHeight: 220)
    }

    private var statusColor: Color {
        if task.running { return accent }
        return task.succeeded ? .green : .orange
    }
}
