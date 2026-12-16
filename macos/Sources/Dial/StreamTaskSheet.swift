import AppKit
import SwiftUI

/// Native modal sheet that drives long-running CLI tasks (`add`, `login`,
/// `desktop add`, `remote seed`, `remote install`) over NDJSON without ever
/// opening Terminal.app.
struct StreamTaskSheet: View {
    @ObservedObject var task: StreamTaskState
    var onDismiss: () -> Void

    @State private var showLogs: Bool
    @State private var codeInput = ""
    @State private var hideInput = false
    @State private var copiedURL = false
    @State private var copiedCode = false
    @State private var copiedLog = false

    init(task: StreamTaskState, initialShowLogs: Bool = false, onDismiss: @escaping () -> Void) {
        self.task = task
        self._showLogs = State(initialValue: initialShowLogs)
        self.onDismiss = onDismiss
    }

    private var accent: Color { task.provider?.accent ?? .accentColor }
    private var isInputEmpty: Bool {
        (hideInput || task.isSecretPrompt
            ? codeInput.trimmingCharacters(in: .newlines)
            : codeInput.trimmingCharacters(in: .whitespacesAndNewlines)).isEmpty
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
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
                    .foregroundStyle(task.errorText != nil ? Color.orange : Color.primary)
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
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(accent.opacity(0.08))
                )
            }

            // Browser sign-in URL card
            if let urlStr = task.url, let url = URL(string: urlStr), task.running {
                VStack(alignment: .leading, spacing: 8) {
                    Text("If your browser didn't open (or to pick a different account in a private window):")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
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
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(Color.primary.opacity(0.04))
                )
            }

            // Always-available manual paste / code / callback URL / password input
            if task.allowCodeInput && task.running {
                VStack(alignment: .leading, spacing: 6) {
                    Text(task.promptLabel ?? "Paste redirect link, auth code, or password")
                        .font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(.secondary)
                        .lineLimit(2)

                    HStack(spacing: 6) {
                        Group {
                            if hideInput {
                                SecureField("Enter password or passphrase…", text: $codeInput)
                                    .onSubmit { submit() }
                            } else {
                                TextField("Paste callback URL, code, or password…", text: $codeInput)
                                    .onSubmit { submit() }
                            }
                        }
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 12))

                        Button {
                            hideInput.toggle()
                        } label: {
                            Image(systemName: hideInput ? "eye.slash" : "eye")
                                .font(.system(size: 12))
                                .foregroundStyle(.secondary)
                                .frame(width: 24, height: 22)
                        }
                        .buttonStyle(.borderless)
                        .help(hideInput ? "Show input" : "Hide input")

                        Button("Paste") {
                            if let s = NSPasteboard.general.string(forType: .string) {
                                codeInput = s
                            }
                        }
                        .buttonStyle(.bordered)
                        .help("Paste from clipboard")

                        Button("Submit", action: submit)
                            .buttonStyle(.borderedProminent)
                            .tint(accent)
                            .disabled(isInputEmpty)
                    }

                    if let fb = task.submittedFeedback, !fb.isEmpty {
                        HStack(spacing: 5) {
                            Image(systemName: "checkmark.circle")
                                .font(.system(size: 10.5))
                                .foregroundStyle(.green)
                            Text(fb)
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                        }
                    } else {
                        Text("Supports localhost callback links, OAuth codes (including code#state), and passwords.")
                            .font(.system(size: 10.5))
                            .foregroundStyle(.tertiary)
                    }
                }
                .padding(11)
                .background(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(Color.primary.opacity(0.03))
                        .overlay(
                            RoundedRectangle(cornerRadius: 9, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.75)
                        )
                )
            }

            // Collapsible output log (fixed height when open so macOS sheets expand reliably)
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Button {
                        showLogs.toggle()
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: showLogs ? "chevron.down" : "chevron.right")
                                .font(.system(size: 10, weight: .semibold))
                                .frame(width: 10, alignment: .center)
                            Text(task.logs.isEmpty ? "Details" : "Details (\(task.logs.count))")
                                .font(.system(size: 12, weight: .medium))
                            Spacer(minLength: 0)
                        }
                        .foregroundStyle(.secondary)
                        .contentShape(Rectangle())
                        .padding(.vertical, 2)
                    }
                    .buttonStyle(.plain)

                    if showLogs && !task.logs.isEmpty {
                        Button(copiedLog ? "Copied" : "Copy Log") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(task.logs.joined(separator: "\n"), forType: .string)
                            copiedLog = true
                        }
                        .buttonStyle(.borderless)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                    }
                }

                if showLogs {
                    ScrollViewReader { proxy in
                        ScrollView(.vertical) {
                            if task.logs.isEmpty {
                                Text("Waiting for output…")
                                    .font(.system(size: 11, design: .monospaced))
                                    .foregroundStyle(.tertiary)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(10)
                            } else {
                                LazyVStack(alignment: .leading, spacing: 3) {
                                    ForEach(Array(task.logs.enumerated()), id: \.offset) { i, line in
                                        Text(line)
                                            .font(.system(size: 11, design: .monospaced))
                                            .foregroundStyle(.primary.opacity(0.85))
                                            .textSelection(.enabled)
                                            .frame(maxWidth: .infinity, alignment: .leading)
                                            .id(i)
                                    }
                                }
                                .padding(10)
                            }
                        }
                        .frame(height: 170)
                        .background(
                            RoundedRectangle(cornerRadius: 7, style: .continuous)
                                .fill(Color(nsColor: .textBackgroundColor))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                                        .strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75)
                                )
                        )
                        .onAppear {
                            if !task.logs.isEmpty {
                                proxy.scrollTo(task.logs.count - 1, anchor: .bottom)
                            }
                        }
                        .onChange(of: task.logs.count) { _, n in
                            if n > 0 { proxy.scrollTo(n - 1, anchor: .bottom) }
                        }
                    }
                }
            }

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
            .padding(.top, 2)
        }
        .padding(20)
        .frame(width: 500)
        .fixedSize(horizontal: false, vertical: true)
        .onAppear {
            if task.isSecretPrompt { hideInput = true }
            if task.errorText != nil && !task.logs.isEmpty { showLogs = true }
        }
        .onChange(of: task.isSecretPrompt) { _, sec in
            if sec { hideInput = true }
        }
        .onChange(of: task.errorText) { _, err in
            if err != nil && !task.logs.isEmpty { showLogs = true }
        }
    }

    private func submit() {
        guard !isInputEmpty else { return }
        if hideInput { task.isSecretPrompt = true }
        task.sendCode(codeInput)
        codeInput = ""
        hideInput = false
    }

    private var statusColor: Color {
        if task.running { return accent }
        return task.succeeded ? .green : .orange
    }
}
