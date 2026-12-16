import AppKit
import Foundation

/// Launches an interactive CLI session (`dial run <account>`) in the user's
/// preferred terminal app. Routine setup/login flows NEVER use this — they run
/// natively inside Dial's own StreamTaskSheet.
enum TerminalLauncher {
    static let options: [(id: String, name: String, app: String)] = [
        ("Terminal", "Terminal", "Terminal"),
        ("iTerm", "iTerm2", "iTerm"),
        ("Ghostty", "Ghostty", "Ghostty"),
        ("Warp", "Warp", "Warp"),
        ("Kitty", "kitty", "kitty"),
        ("WezTerm", "WezTerm", "WezTerm"),
    ]

    static func openSession(args: [String], title: String, preferred: String) {
        let dir = URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".dial/tmp", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let safe = title.replacingOccurrences(of: "/", with: "-")
        let file = dir.appendingPathComponent("\(safe).command")
        let quoted = ([DialClient.binary] + args)
            .map { "'" + $0.replacingOccurrences(of: "'", with: "'\\''") + "'" }
            .joined(separator: " ")
        let script = """
        #!/bin/zsh -l
        printf '\\e]0;dial · \(safe)\\a'
        clear
        \(quoted)
        code=$?
        if [ $code -ne 0 ]; then
          print -P "\\n%F{yellow}Exited with code $code.%f Press any key to close."
          read -k1 -s
        fi
        exit $code
        """
        try? script.write(to: file, atomically: true, encoding: .utf8)
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)

        let appName = options.first(where: { $0.id.caseInsensitiveCompare(preferred) == .orderedSame })?.app ?? "Terminal"
        let hasApp = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID(for: appName)) != nil
            || FileManager.default.fileExists(atPath: "/Applications/\(appName).app")
            || appName == "Terminal"

        let targetApp = hasApp ? appName : "Terminal"
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        switch targetApp {
        case "Ghostty":
            p.arguments = ["-na", "Ghostty", "--args", "-e", file.path]
        case "kitty":
            p.arguments = ["-na", "kitty", "--args", file.path]
        case "WezTerm":
            p.arguments = ["-na", "WezTerm", "--args", "start", "--", file.path]
        default:
            p.arguments = ["-a", targetApp, file.path]
        }
        try? p.run()
    }

    private static func bundleID(for app: String) -> String {
        switch app {
        case "iTerm": return "com.googlecode.iterm2"
        case "Ghostty": return "com.mitchellh.ghostty"
        case "Warp": return "dev.warp.Warp-Stable"
        case "kitty": return "net.kovidgoyal.kitty"
        case "WezTerm": return "com.github.wez.wezterm"
        default: return "com.apple.Terminal"
        }
    }
}
