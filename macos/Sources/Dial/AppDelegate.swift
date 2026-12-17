import AppKit
import Carbon
import SwiftUI

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSPopoverDelegate, NSWindowDelegate {
    private var statusItem: NSStatusItem!
    private var popover: NSPopover?
    private var managerWindow: NSWindow?
    private var settingsWindow: SettingsWindowController?
    private let store = Store()
    private var hotKey: HotKey?
    private var outsideClicks: Any?
    private var lastClosed = Date.distantPast

    func applicationDidFinishLaunching(_ note: Notification) {
        installMainMenu()

        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        if let b = statusItem.button {
            b.image = StatusIcon.image(values: [nil, nil])
            b.imagePosition = .imageLeading
            b.target = self
            b.action = #selector(togglePopover(_:))
            b.sendAction(on: [.leftMouseDown, .rightMouseDown])
        }

        store.onChange = { [weak self] in self?.updateIcon() }
        store.closePopover = { [weak self] in self?.closePopover() }
        store.openManagerWindow = { [weak self] section in self?.showManager(section: section) }
        store.openSettings = { [weak self] in self?.openSettings() }

        store.start()

        // ⌥⌘D toggles the menu bar popover from anywhere.
        hotKey = HotKey(keyCode: UInt32(kVK_ANSI_D), modifiers: UInt32(optionKey | cmdKey)) { [weak self] in
            Task { @MainActor in self?.togglePopover(nil) }
        }

        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.store.handleWake() }
        }

        let env = ProcessInfo.processInfo.environment
        if env["DIAL_OPEN_ON_LAUNCH"] != nil {
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) { [weak self] in self?.togglePopover(nil) }
        } else if let open = env["DIAL_OPEN_MANAGER"] {
            let section: ManagerSection? = open == "tokens" ? .tokens : (open == "activity" ? .activity : nil)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in self?.showManager(section: section) }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        showManager(section: nil)
        return true
    }

    /// Standard menu bar items so ⌘C / ⌘V / ⌘A / ⌘Z / ⌘W / ⌘Q work cleanly
    /// inside TextFields in the Manager window and sheets.
    private func installMainMenu() {
        let main = NSMenu()

        let appItem = NSMenuItem()
        let appMenu = NSMenu()
        appMenu.addItem(withTitle: "About Dial", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        appMenu.addItem(.separator())
        appMenu.addItem(withTitle: "Settings…", action: #selector(openSettings), keyEquivalent: ",")
        appMenu.addItem(.separator())
        appMenu.addItem(withTitle: "Hide Dial", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
        appMenu.addItem(.separator())
        appMenu.addItem(withTitle: "Quit Dial", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu
        main.addItem(appItem)

        let editItem = NSMenuItem()
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        editMenu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        editMenu.addItem(.separator())
        editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        editMenu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        editItem.submenu = editMenu
        main.addItem(editItem)

        let winItem = NSMenuItem()
        let winMenu = NSMenu(title: "Window")
        winMenu.addItem(withTitle: "Close Window", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        winMenu.addItem(withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
        winItem.submenu = winMenu
        main.addItem(winItem)

        NSApp.mainMenu = main
    }

    @objc private func openSettings() {
        closePopover()
        if settingsWindow == nil {
            let controller = SettingsWindowController(store: store)
            controller.onClose = { [weak self] in
                self?.settingsWindow = nil
                self?.restoreAccessoryIfIdle()
            }
            settingsWindow = controller
        }
        settingsWindow?.show()
    }

    /// Back to a menu-bar-only app once no regular window is open.
    private func restoreAccessoryIfIdle() {
        if managerWindow == nil && settingsWindow == nil {
            NSApp.setActivationPolicy(.accessory)
        }
    }

    private func updateIcon() {
        guard let b = statusItem.button else { return }
        var activePeaks: [(ProviderKind, Double?, String?)] = []
        for kind in ProviderKind.allCases {
            if let ps = store.status?.provider(kind.rawValue), !ps.profiles.isEmpty {
                activePeaks.append((kind, ps.activeProfile?.maxUsed, ps.activeProfile?.label))
            }
        }
        let values = activePeaks.map(\.1)
        let alert = values.compactMap { $0 }.contains { $0 >= 90 }
        b.image = StatusIcon.image(values: values, alert: alert)

        let title: String
        switch store.barReadout {
        case .none:
            title = ""
        case .peak:
            if let m = values.compactMap({ $0 }).max() { title = " \(Int(m.rounded()))%" } else { title = "" }
        case .all:
            let parts = values.compactMap { $0.map { "\(Int($0.rounded()))" } }
            title = parts.isEmpty ? "" : " " + parts.joined(separator: "·")
        case .activeName:
            if let cur = store.status?.provider(store.selectedProvider.rawValue)?.activeProfile {
                let short = cur.label.split(separator: "@").first.map(String.init) ?? cur.label
                title = " " + String(short.prefix(14))
            } else {
                title = ""
            }
        }
        b.attributedTitle = NSAttributedString(
            string: title,
            attributes: [.font: NSFont.monospacedDigitSystemFont(ofSize: 11.5, weight: .medium)]
        )

        var tip = "Dial"
        for (kind, peak, label) in activePeaks {
            if let label {
                let pct = peak.map { " · \(Int($0.rounded()))%" } ?? ""
                tip += "\n\(kind.title): \(label)\(pct)"
            }
        }
        b.toolTip = tip
    }

    // MARK: Popover

    @objc private func togglePopover(_ sender: Any?) {
        if let p = popover, p.isShown {
            closePopover()
            return
        }
        if sender is NSStatusBarButton, Date().timeIntervalSince(lastClosed) < 0.25 { return }
        guard let b = statusItem.button else { return }
        let p = popover ?? makePopover()
        popover = p
        Task { await store.load(refresh: false) }
        NSApp.activate(ignoringOtherApps: true)
        p.show(relativeTo: b.bounds, of: b, preferredEdge: .minY)
        p.contentViewController?.view.window?.makeKey()
        outsideClicks = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown]) { [weak self] _ in
            Task { @MainActor in self?.closePopover() }
        }
        Task { await store.load(refresh: true) }
    }

    func closePopover() {
        popover?.performClose(nil)
        if let m = outsideClicks {
            NSEvent.removeMonitor(m)
            outsideClicks = nil
        }
    }

    private func makePopover() -> NSPopover {
        let p = NSPopover()
        p.behavior = .transient
        p.animates = false
        p.delegate = self
        let view = PopoverView(
            store: store,
            openWindow: { [weak self] sec in self?.showManager(section: sec) },
            openSettings: { [weak self] in self?.openSettings() },
            quit: { NSApp.terminate(nil) }
        )
        let host = NSHostingController(rootView: view)
        host.sizingOptions = [.preferredContentSize]
        p.contentViewController = host
        return p
    }

    func popoverDidClose(_ notification: Notification) {
        lastClosed = Date()
        if let m = outsideClicks {
            NSEvent.removeMonitor(m)
            outsideClicks = nil
        }
        // Release the SwiftUI hierarchy while closed to keep idle RAM tiny.
        popover = nil
    }

    // MARK: Native Manager Window

    func showManager(section: ManagerSection?) {
        closePopover()
        if let section { store.managerSection = section }
        if let w = managerWindow {
            NSApp.setActivationPolicy(.regular)
            NSApp.activate(ignoringOtherApps: true)
            w.makeKeyAndOrderFront(nil)
            return
        }
        let view = MainWindowView(store: store)
        let host = NSHostingController(rootView: view)
        host.sizingOptions = []
        host.sceneBridgingOptions = [.toolbars]
        let w = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 900, height: 620),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        w.title = "Dial"
        w.titleVisibility = .hidden
        w.toolbarStyle = .unified
        w.minSize = NSSize(width: 720, height: 480)
        w.contentViewController = host
        w.setContentSize(NSSize(width: 900, height: 620))
        w.isReleasedWhenClosed = false
        w.delegate = self
        w.center()
        w.setFrameAutosaveName("DialWindowV2")
        managerWindow = w

        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        w.makeKeyAndOrderFront(nil)
        DispatchQueue.main.async {
            NSApp.activate(ignoringOtherApps: true)
            w.makeKeyAndOrderFront(nil)
        }
    }

    func windowWillClose(_ notification: Notification) {
        if (notification.object as? NSWindow) === managerWindow {
            // Destroy view tree & return to menu-bar-only accessory to keep RAM tiny.
            managerWindow?.contentViewController = nil
            managerWindow = nil
            restoreAccessoryIfIdle()
        }
    }
}
