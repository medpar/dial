import AppKit

let app = NSApplication.shared
let args = CommandLine.arguments

// Helper modes invoked by the dial CLI or installer; never launch the UI.
if let i = args.firstIndex(of: "--activate-pid"), i + 1 < args.count, let pid = Int32(args[i + 1]) {
    exit(Activator.activate(pid: pid) ? 0 : 1)
}
if args.contains("--cleanup-dock") {
    DockCleanup.removeLegacyLaunchers()
    exit(0)
}

app.setActivationPolicy(.accessory)
let delegate = MainActor.assumeIsolated { AppDelegate() }
app.delegate = delegate
app.run()
