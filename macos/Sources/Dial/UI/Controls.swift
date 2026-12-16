import AppKit
import SwiftUI

/// Native NSSearchField that forwards arrow keys, Return and Escape so the
/// account list stays keyboard-driven while typing.
struct SearchField: NSViewRepresentable {
    @Binding var text: String
    var placeholder: String
    /// Increment to move focus into the field.
    var focusToken: Int
    var onMove: (Int) -> Void = { _ in }
    var onSubmit: () -> Void = {}
    var onCancel: () -> Void = {}

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSSearchField {
        let field = NSSearchField()
        field.delegate = context.coordinator
        field.sendsSearchStringImmediately = true
        field.placeholderString = placeholder
        field.stringValue = text
        return field
    }

    func updateNSView(_ field: NSSearchField, context: Context) {
        context.coordinator.parent = self
        if field.stringValue != text { field.stringValue = text }
        field.placeholderString = placeholder
        if context.coordinator.focused != focusToken {
            context.coordinator.focused = focusToken
            DispatchQueue.main.async {
                guard let window = field.window else { return }
                window.makeFirstResponder(field)
                let end = field.stringValue.utf16.count
                field.currentEditor()?.selectedRange = NSRange(location: end, length: 0)
            }
        }
    }

    final class Coordinator: NSObject, NSSearchFieldDelegate {
        var parent: SearchField
        var focused = 0

        init(_ parent: SearchField) { self.parent = parent }

        func controlTextDidChange(_ note: Notification) {
            guard let field = note.object as? NSSearchField else { return }
            parent.text = field.stringValue
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            switch selector {
            case #selector(NSResponder.moveUp(_:)): parent.onMove(-1)
            case #selector(NSResponder.moveDown(_:)): parent.onMove(1)
            case #selector(NSResponder.insertNewline(_:)): parent.onSubmit()
            case #selector(NSResponder.cancelOperation(_:)): parent.onCancel()
            default: return false
            }
            return true
        }
    }
}

/// Borderless icon button that darkens under the pointer.
struct IconButton: View {
    var symbol: String
    var help: String
    var tint: Color = .secondary
    var action: () -> Void

    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(hovering ? Color.primary : tint)
                .frame(width: 22, height: 22)
                .background(
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .fill(Color.primary.opacity(hovering ? 0.08 : 0))
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusable(false)
        .onHover { hovering = $0 }
        .help(help)
        .accessibilityLabel(help)
    }
}

/// "More" menu rendered as a quiet icon, matching IconButton.
struct MoreMenu<Content: View>: View {
    var help: String = "More"
    @ViewBuilder var content: () -> Content

    var body: some View {
        Menu(content: content) {
            Image(systemName: "ellipsis.circle")
                .font(.system(size: 13))
                .foregroundStyle(.secondary)
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .help(help)
        .accessibilityLabel(help)
    }
}

/// One inline notice: what happened, plus at most one way to fix it.
struct Notice: View {
    var symbol: String
    var tint: Color
    var text: String
    var actionTitle: String? = nil
    var onDismiss: (() -> Void)? = nil
    var action: (() -> Void)? = nil

    init(symbol: String, tint: Color, text: String, actionTitle: String? = nil,
         onDismiss: (() -> Void)? = nil, action: (() -> Void)? = nil) {
        self.symbol = symbol
        self.tint = tint
        self.text = text
        self.actionTitle = actionTitle
        self.onDismiss = onDismiss
        self.action = action
    }

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            Image(systemName: symbol)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(tint)
            Text(text)
                .font(TypeScale.small)
                .foregroundStyle(.primary)
                .lineLimit(3)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
            Spacer(minLength: 4)
            if let actionTitle, let action {
                Button(actionTitle, action: action)
                    .controlSize(.small)
            }
            if let onDismiss {
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundStyle(.secondary)
                        .frame(width: 16, height: 16)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("Dismiss")
            }
        }
        .noticeSurface()
    }
}

/// Notices about a provider's live login, shared by the popover and window.
struct ProviderNotices: View {
    @ObservedObject var store: Store
    let ps: ProviderStatus

    var body: some View {
        if ps.pendingReload == true {
            Notice(symbol: "arrow.triangle.2.circlepath", tint: .accentColor,
                   text: "Antigravity is still using the previous account.",
                   actionTitle: "Reload", action: { Task { await store.reloadAntigravity() } })
        }
        switch ps.liveState {
        case "unsaved":
            Notice(symbol: "person.crop.circle.badge.plus", tint: .accentColor,
                   text: "\(ps.liveEmail ?? "A new login") is signed in but not saved.",
                   actionTitle: "Save", action: { Task { await store.importCurrentLogins() } })
        case "signed_out" where !ps.profiles.isEmpty:
            Notice(symbol: "person.crop.circle.badge.questionmark", tint: .secondary,
                   text: "\(ps.displayName) is signed out. Choose an account to use.")
        case "env":
            Notice(symbol: "exclamationmark.triangle.fill", tint: Level.caution,
                   text: "\(ps.liveEnvVar ?? "An API key variable") overrides your saved accounts.")
        case "unidentified":
            Notice(symbol: "questionmark.circle", tint: Level.caution,
                   text: "Can't tell which account is signed in yet. Refresh when online.")
        case "error":
            Notice(symbol: "lock.fill", tint: Level.limit,
                   text: ps.liveError ?? "Can't read the current login.")
        default:
            EmptyView()
        }
    }
}
