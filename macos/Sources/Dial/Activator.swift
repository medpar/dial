import AppKit

/// Brings one specific process to the front, even when several instances of
/// the same Electron app are running side by side.
enum Activator {
    @discardableResult
    static func activate(pid: Int32) -> Bool {
        guard let app = NSRunningApplication(processIdentifier: pid) else { return false }
        NSApp.yieldActivation(to: app)
        return app.activate(options: [.activateAllWindows])
    }
}

/// One-time migration helper invoked during install to remove the deprecated
/// per-account Dock launchers from v0.3.x and restore the original Claude and
/// ChatGPT/Codex Dock icons.
enum DockCleanup {
    static let folder = URL(fileURLWithPath: NSHomeDirectory())
        .appendingPathComponent("Applications/Dial", isDirectory: true)

    static func removeLegacyLaunchers() {
        let key = "persistent-apps" as CFString
        let domain = "com.apple.dock" as CFString
        var tiles = (CFPreferencesCopyAppValue(key, domain) as? [[String: Any]]) ?? []
        func url(of tile: [String: Any]) -> String {
            ((tile["tile-data"] as? [String: Any])?["file-data"] as? [String: Any])?["_CFURLString"] as? String ?? ""
        }
        let ours = folder.absoluteString
        let firstIdx = tiles.firstIndex { url(of: $0).hasPrefix(ours) }
        let before = tiles.count
        tiles.removeAll { url(of: $0).hasPrefix(ours) }
        var changed = tiles.count != before

        if let at = firstIdx {
            var insertAt = min(at, tiles.count)
            for bundleID in ["com.anthropic.claudefordesktop", "com.openai.codex"] {
                guard let app = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) else { continue }
                let u = app.absoluteString.hasSuffix("/") ? app.absoluteString : app.absoluteString + "/"
                if tiles.contains(where: { url(of: $0) == u }) { continue }
                tiles.insert([
                    "tile-data": [
                        "file-data": ["_CFURLString": u, "_CFURLStringType": 15],
                        "file-label": app.deletingPathExtension().lastPathComponent,
                        "bundle-identifier": bundleID,
                    ],
                    "tile-type": "file-tile",
                ], at: insertAt)
                insertAt += 1
                changed = true
            }
        }
        if changed {
            CFPreferencesSetAppValue(key, tiles as CFArray, domain)
            CFPreferencesAppSynchronize(domain)
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/bin/killall")
            p.arguments = ["Dock"]
            try? p.run()
            p.waitUntilExit()
        }
        try? FileManager.default.removeItem(at: folder)
    }
}
