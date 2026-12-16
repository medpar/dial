import AppKit
import SwiftUI

/// Drives a long-running dial task (sign-in, server setup, install) in a sheet:
/// live status, the sign-in link or code, a field to paste a code back, and
/// the raw output tucked away under Details.
struct TaskSheet: View {
    @ObservedObject var task: StreamTaskState
    var onDismiss: () -> Void

    @State private var input = ""
    @State private var showLog = false
    @State private var copied: String?

    private var secret: Bool { task.isSecretPrompt }
    private var trimmedInput: String {
        secret ? input.trimmingCharacters(in: .newlines) : input.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(alignment: .top, spacing: 14) {
                statusIcon
                    .frame(width: 28, height: 28)
                VStack(alignment: .leading, spacing: 3) {
                    Text(task.title)
                        .font(TypeScale.bodyStrong)
                    Text(task.statusText)
                        .font(TypeScale.body)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if task.running, !task.subtitle.isEmpty {
                        Text(task.subtitle)
                            .font(TypeScale.small)
                            .foregroundStyle(.tertiary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }

            if let err = task.errorText, !err.isEmpty, err != task.statusText {
                Text(err)
                    .font(TypeScale.body)
                    .foregroundStyle(Level.caution)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if task.running {
                if let code = task.code { codeBlock(code) }
                if let link = task.url, let url = URL(string: link) { linkRow(link, url) }
                if task.allowCodeInput { inputRow }
            }

            if !task.logs.isEmpty {
                DisclosureGroup(isExpanded: $showLog) {
                    logView
                } label: {
                    Text("Details").font(TypeScale.small).foregroundStyle(.secondary)
                }
            }

            HStack {
                if showLog && !task.logs.isEmpty {
                    Button(copied == "log" ? "Copied" : "Copy Details") {
                        copy(task.logs.joined(separator: "\n"), tag: "log")
                    }
                    .buttonStyle(.link)
                    .font(TypeScale.small)
                }
                Spacer()
                if task.running {
                    Button("Cancel", role: .cancel) {
                        task.cancel()
                        onDismiss()
                    }
                    .keyboardShortcut(.cancelAction)
                } else {
                    Button(task.succeeded ? "Done" : "Close", action: onDismiss)
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(.defaultAction)
                }
            }
        }
        .padding(20)
        .frame(width: 440)
        .fixedSize(horizontal: false, vertical: true)
        .onChange(of: task.errorText) { _, err in
            if err != nil && !task.logs.isEmpty { showLog = true }
        }
    }

    @ViewBuilder
    private var statusIcon: some View {
        if task.running {
            ProgressView().controlSize(.small)
        } else if task.succeeded {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 22))
                .foregroundStyle(.green)
        } else {
            Image(systemName: "xmark.circle.fill")
                .font(.system(size: 22))
                .foregroundStyle(Level.caution)
        }
    }

    private func codeBlock(_ code: String) -> some View {
        HStack(spacing: 12) {
            Text(code)
                .font(TypeScale.readout(20))
                .tracking(1.5)
                .textSelection(.enabled)
            Spacer()
            Button(copied == "code" ? "Copied" : "Copy Code") { copy(code, tag: "code") }
        }
        .noticeSurface()
        .accessibilityLabel("Verification code \(code)")
    }

    private func linkRow(_ link: String, _ url: URL) -> some View {
        HStack(spacing: 8) {
            Button("Open Sign-In Page") { NSWorkspace.shared.open(url) }
                .buttonStyle(.borderedProminent)
            Button(copied == "url" ? "Copied" : "Copy Link") { copy(link, tag: "url") }
                .help("Paste it into another browser or a private window to sign in with a different account")
        }
    }

    private var inputRow: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Group {
                    if secret {
                        SecureField(task.promptLabel ?? "Password", text: $input)
                    } else {
                        TextField(task.promptLabel ?? "Paste the code or link from your browser", text: $input)
                    }
                }
                .textFieldStyle(.roundedBorder)
                .onSubmit(submit)
                Button("Submit", action: submit)
                    .disabled(trimmedInput.isEmpty)
            }
            if let fb = task.submittedFeedback {
                Text(fb)
                    .font(TypeScale.small)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var logView: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 3) {
                    ForEach(Array(task.logs.enumerated()), id: \.offset) { i, line in
                        Text(line)
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .id(i)
                    }
                }
                .padding(10)
            }
            .frame(height: 140)
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Color.primary.opacity(0.1)))
            .onAppear { proxy.scrollTo(task.logs.count - 1, anchor: .bottom) }
            .onChange(of: task.logs.count) { _, n in proxy.scrollTo(n - 1, anchor: .bottom) }
        }
        .padding(.top, 6)
    }

    private func submit() {
        guard !trimmedInput.isEmpty else { return }
        task.sendCode(input)
        input = ""
    }

    private func copy(_ text: String, tag: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        copied = tag
    }
}

/// Asks only what a sign-in can't work out by itself.
struct AddAccountSheet: View {
    let kind: ProviderKind
    var onStart: (_ label: String, _ device: Bool, _ manualCode: Bool) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var label = ""
    @State private var device = false
    @State private var manualCode = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Add \(kind.title) Account")
                .font(TypeScale.bodyStrong)
                .padding([.horizontal, .top], 20)

            Form {
                Section {
                    TextField("Name", text: $label, prompt: Text("Optional, defaults to the email"))
                    if kind == .codex {
                        Toggle("Sign in with a device code", isOn: $device)
                    }
                    if kind == .antigravity {
                        Toggle("Enter the code by hand", isOn: $manualCode)
                    }
                } footer: {
                    Text("Your browser opens to sign in. Make sure it's signed in to the account you want to add.")
                        .font(TypeScale.small)
                        .foregroundStyle(.secondary)
                }
            }
            .formStyle(.grouped)
            .scrollDisabled(true)
            .frame(height: kind == .claude ? 120 : 150)

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Continue") {
                    onStart(label.trimmingCharacters(in: .whitespaces), device, manualCode)
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
            }
            .padding([.horizontal, .bottom], 20)
        }
        .frame(width: 420)
    }
}

/// Adds a server reached over SSH.
struct AddServerSheet: View {
    @ObservedObject var store: Store
    @Environment(\.dismiss) private var dismiss

    @State private var name = ""
    @State private var ssh = ""
    @State private var follow = true
    @State private var claude = true
    @State private var codex = true
    @State private var antigravity = true
    @State private var dialPath = ""
    @State private var saving = false

    private var suggestions: [DiscoveredHost] {
        let taken = Set((store.status?.remotes ?? []).map(\.name))
        return store.discoveredHosts.filter { !taken.contains($0.alias) }
    }

    private var canSave: Bool {
        !saving && !name.trimmingCharacters(in: .whitespaces).isEmpty && !ssh.trimmingCharacters(in: .whitespaces).isEmpty
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Add Server")
                    .font(TypeScale.bodyStrong)
                Spacer()
                if !suggestions.isEmpty {
                    Menu("From SSH Config") {
                        ForEach(suggestions) { h in
                            Button(h.alias) {
                                name = h.alias
                                ssh = h.alias
                            }
                        }
                    }
                    .fixedSize()
                    .controlSize(.small)
                }
            }
            .padding([.horizontal, .top], 20)

            Form {
                Section {
                    TextField("Name", text: $name, prompt: Text("vps"))
                    TextField("SSH host", text: $ssh, prompt: Text("user@host"))
                }
                Section {
                    Toggle("Follow my account switches", isOn: $follow)
                    Toggle("Claude", isOn: $claude)
                    Toggle("Codex", isOn: $codex)
                    Toggle("Antigravity", isOn: $antigravity)
                } header: {
                    Text("Sync")
                }
                Section {
                    TextField("dial on the server", text: $dialPath, prompt: Text("~/.local/bin/dial"))
                } footer: {
                    Text("Only needed if dial lives somewhere unusual.")
                        .font(TypeScale.small)
                        .foregroundStyle(.secondary)
                }
            }
            .formStyle(.grouped)
            .scrollDisabled(true)
            .frame(height: 386)

            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(saving ? "Adding…" : "Add Server", action: save)
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canSave)
            }
            .padding([.horizontal, .bottom], 20)
        }
        .frame(width: 440)
        .task { await store.refreshRemotes() }
    }

    private func save() {
        saving = true
        var providers: [String] = []
        if claude { providers.append("claude") }
        if codex { providers.append("codex") }
        if antigravity { providers.append("antigravity") }
        Task {
            let ok = await store.addRemote(
                name: name.trimmingCharacters(in: .whitespaces),
                ssh: ssh.trimmingCharacters(in: .whitespaces),
                providers: providers.count == 3 ? [] : providers,
                auto: follow,
                dialPath: dialPath.trimmingCharacters(in: .whitespaces)
            )
            saving = false
            if ok {
                store.managerSection = .server(name.trimmingCharacters(in: .whitespaces))
                dismiss()
            }
        }
    }
}
