import Foundation
import Security

/// Watches auth files via kqueue (surviving atomic rename) AND polls lightweight
/// Keychain attribute modification timestamps via SecItemCopyMatching (never
/// reads secret bytes, never prompts) so external CLI/Desktop logins update the
/// active indicator within seconds with near-zero CPU.
final class FileWatcher {
    private let paths: [String]
    private let debounce: TimeInterval
    private let handler: () -> Void
    private var sources: [String: DispatchSourceFileSystemObject] = [:]
    private var pending: DispatchWorkItem?
    private let queue = DispatchQueue(label: "dial.filewatcher", qos: .utility)
    private var keychainTimer: DispatchSourceTimer?
    private var lastKeychainStamp: String = ""

    private static let watchedKeychainItems: [(String, String?)] = [
        ("Claude Code-credentials", nil),
        ("gemini", "antigravity-unified"),
        ("gemini", "antigravity"),
    ]

    init(paths: [String], debounce: TimeInterval = 1.5, handler: @escaping () -> Void) {
        self.paths = paths
        self.debounce = debounce
        self.handler = handler
        queue.async { [weak self] in
            guard let self else { return }
            self.paths.forEach(self.arm)
            self.lastKeychainStamp = Self.keychainStamp()
            self.startKeychainPoll()
        }
    }

    deinit {
        keychainTimer?.cancel()
        sources.values.forEach { $0.cancel() }
    }

    private func startKeychainPoll() {
        let t = DispatchSource.makeTimerSource(queue: queue)
        t.schedule(deadline: .now() + 5, repeating: 5, leeway: .seconds(1))
        t.setEventHandler { [weak self] in
            guard let self else { return }
            let stamp = Self.keychainStamp()
            if stamp != self.lastKeychainStamp {
                self.lastKeychainStamp = stamp
                self.fire()
            }
        }
        keychainTimer = t
        t.resume()
    }

    private static func keychainStamp() -> String {
        var parts: [String] = []
        for (service, account) in watchedKeychainItems {
            var q: [CFString: Any] = [
                kSecClass: kSecClassGenericPassword,
                kSecAttrService: service,
                kSecReturnAttributes: true,
                kSecMatchLimit: kSecMatchLimitOne,
            ]
            if let account { q[kSecAttrAccount] = account }
            var out: CFTypeRef?
            let status = SecItemCopyMatching(q as CFDictionary, &out)
            if status == errSecSuccess, let dict = out as? [CFString: Any],
               let mod = dict[kSecAttrModificationDate] as? Date {
                parts.append("\(service)/\(account ?? "*"):\(mod.timeIntervalSince1970)")
            } else {
                parts.append("\(service)/\(account ?? "*"):none")
            }
        }
        return parts.joined(separator: "|")
    }

    private func arm(_ path: String) {
        sources[path]?.cancel()
        sources[path] = nil
        let fd = open(path, O_EVTONLY)
        guard fd >= 0 else {
            queue.asyncAfter(deadline: .now() + 30) { [weak self] in self?.arm(path) }
            return
        }
        let src = DispatchSource.makeFileSystemObjectSource(fileDescriptor: fd, eventMask: [.write, .rename, .delete, .extend], queue: queue)
        src.setEventHandler { [weak self, weak src] in
            guard let self, let src else { return }
            if !src.data.intersection([.rename, .delete]).isEmpty {
                self.queue.asyncAfter(deadline: .now() + 0.3) { self.arm(path) }
            }
            self.fire()
        }
        src.setCancelHandler { close(fd) }
        sources[path] = src
        src.resume()
    }

    private func fire() {
        pending?.cancel()
        let item = DispatchWorkItem { [handler] in DispatchQueue.main.async(execute: handler) }
        pending = item
        queue.asyncAfter(deadline: .now() + debounce, execute: item)
    }
}
