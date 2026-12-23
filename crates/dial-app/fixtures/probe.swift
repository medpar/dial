import AppKit
import SwiftUI

func hex(_ c: NSColor) -> String {
    guard let s = c.usingColorSpace(.sRGB) else { return "\(c)" }
    return String(format: "%02x%02x%02x/%.3f", Int((s.redComponent * 255).rounded()), Int((s.greenComponent * 255).rounded()), Int((s.blueComponent * 255).rounded()), s.alphaComponent)
}
let colors: [(String, NSColor)] = [
    ("label", .labelColor), ("secondary", .secondaryLabelColor), ("tertiary", .tertiaryLabelColor), ("quaternary", .quaternaryLabelColor),
    ("accent", .controlAccentColor), ("orange", .systemOrange), ("red", .systemRed), ("blue", .systemBlue), ("green", .systemGreen),
    ("selected", .selectedContentBackgroundColor), ("unselected", .unemphasizedSelectedContentBackgroundColor),
    ("su.primary", NSColor(Color.primary)), ("su.secondary", NSColor(Color.secondary)), ("su.orange", NSColor(Color.orange)), ("su.red", NSColor(Color.red)), ("su.blue", NSColor(Color.blue)), ("su.accent", NSColor(Color.accentColor)), ("su.yellow", NSColor(Color.yellow)), ("su.green", NSColor(Color.green)), ("su.teal", NSColor(Color.teal)), ("su.purple", NSColor(Color.purple)), ("su.pink", NSColor(Color.pink)), ("green", .systemGreen), ("teal", .systemTeal), ("yellow", .systemYellow), ("window", .windowBackgroundColor), ("text bg", .textBackgroundColor), ("under", .underPageBackgroundColor),
]
for name in [NSAppearance.Name.aqua, .darkAqua, .vibrantLight, .vibrantDark] {
    print("==", name.rawValue)
    NSAppearance(named: name)!.performAsCurrentDrawingAppearance {
        for (n, c) in colors { print("  ", n, hex(c)) }
    }
}

struct Page: View {
    @State var a = 1
    @State var on = true
    var body: some View {
        VStack(alignment: .leading) {
            Form {
                Section {
                    Toggle("Toggle", isOn: $on)
                    LabeledContent("Text", value: "Value")
                    LabeledContent("Button") { Button("Set Up…") {} }
                    LabeledContent("Small") { Button("Edit") {}.controlSize(.small) }
                    Picker("Picker", selection: $a) { Text("Dial only").tag(1); Text("A much longer choice").tag(2) }
                    LabeledContent { Text("V") } label: { Label("Clock", systemImage: "clock") }
                    LabeledContent { Text("V") } label: { Label("Bolt", systemImage: "bolt") }
                    LabeledContent { Text("V") } label: { Label("Chart", systemImage: "chart.line.uptrend.xyaxis") }
                    LabeledContent { Text("V") } label: { Label("Rack", systemImage: "server.rack") }
                }
            }.formStyle(.grouped).frame(height: 460)
            HStack {
                Picker("P", selection: $a) { Text("Dial only").tag(1); Text("A much longer choice").tag(2) }.labelsHidden().fixedSize().controlSize(.small)
                Menu { Button("x") {} } label: { Image(systemName: "ellipsis.circle").font(.system(size: 14)) }.menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                Menu { Button("x") {} } label: { Image(systemName: "ellipsis").font(.system(size: 10, weight: .semibold)).frame(width: 26, height: 26) }.menuStyle(.borderlessButton).menuIndicator(.hidden).frame(width: 26, height: 26)
                Menu("Connected") { Button("x") {} }.fixedSize()
                Button { } label: { Label("Add Claude", systemImage: "plus") }.controlSize(.small)
                Button("Go") {}.buttonStyle(.borderedProminent)
                TextField("x", text: .constant("abc")).textFieldStyle(.roundedBorder).frame(width: 60)
                ProgressView().controlSize(.small)
            }.padding()
            Picker("Range", selection: $a) { Text("7D").tag(1); Text("30D").tag(2); Text("All").tag(3) }.pickerStyle(.segmented).labelsHidden().frame(maxWidth: 380)
            HStack(spacing: 8) {
                Text("Over time")
                Picker("M", selection: $a) { Text("Tokens").tag(1); Text("Cost").tag(2) }.pickerStyle(.segmented).labelsHidden().fixedSize()
                Picker("P", selection: $a) { Text("By provider").tag(1); Text("By model").tag(2) }.labelsHidden().fixedSize()
                Menu("From SSH Config") { Button("x") {} }.fixedSize()
                Toggle("", isOn: $on).toggleStyle(.switch).labelsHidden()
            }.controlSize(.small)
            HStack { Picker("P", selection: $a) { Text("Regular").tag(1); Text("By model").tag(2) }.labelsHidden().fixedSize(); Button("Cancel") {}; Button("Save") {}.keyboardShortcut(.defaultAction)
                DatePicker("", selection: .constant(Date()), displayedComponents: .date).labelsHidden(); SecureField("k", text: .constant("")).textFieldStyle(.roundedBorder).frame(width: 90) }
        }.frame(width: 640)
    }
}
func dump(_ v: NSView, _ depth: Int) {
    var s = String(repeating: "  ", count: depth) + "\(type(of: v)) \(v.frame) intrinsic \(v.intrinsicContentSize) insets \(v.alignmentRectInsets) flipped \(v.isFlipped) base \(v.firstBaselineOffsetFromTop)"
    if let c = v as? NSControl { s += " size \(c.controlSize.rawValue) font \(c.font?.pointSize ?? 0)" }
    if let b = v as? NSButton {
        s += " title '\(b.title)' bezel \(b.bezelStyle.rawValue) bordered \(b.isBordered) hover \(b.showsBorderOnlyWhileMouseInside) pos \(b.imagePosition.rawValue) hugs \(b.imageHugsTitle) image \(b.image?.size ?? .zero) tint \(String(describing: b.contentTintColor)) sym \(String(describing: b.symbolConfiguration)) insets \(b.alignmentRectInsets)"
        if let i = b.image { s += " align \(i.alignmentRect)" }
    }
    if let p = v as? NSPopUpButton, let c = p.cell as? NSPopUpButtonCell { s += " pulls \(p.pullsDown) arrow \(c.arrowPosition.rawValue) cell \(type(of: c)) prefersEdge \(p.preferredEdge.rawValue) usesItem \(c.usesItemFromMenu)" }
    if let i = v as? NSImageView { s += " image \(i.image?.size ?? .zero)" }
    print(s)
    for x in v.subviews { dump(x, depth + 1) }
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let w = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 640, height: 560), styleMask: [.titled], backing: .buffered, defer: false)
w.contentView = NSHostingView(rootView: Page())
w.makeKeyAndOrderFront(nil)

// The same popup made by hand, in every way that could give the same look.
let w2 = NSWindow(contentRect: NSRect(x: 760, y: 100, width: 520, height: 560), styleMask: [.titled], backing: .buffered, defer: false)
let root = NSView()
w2.contentView = root
var y = 10.0
func add(_ v: NSView, _ x: Double) { v.setFrameSize(v.intrinsicContentSize); v.setFrameOrigin(NSPoint(x: x, y: y)); root.addSubview(v) }
for bezel in [1, 2, 5, 6, 7, 11, 12, 13, 14, 15] as [UInt] {
    for (i, mode) in [0, 1, 2].enumerated() {
        let p = NSPopUpButton(frame: .zero, pullsDown: false)
        p.addItems(withTitles: ["b\(bezel) m\(mode)"])
        if let b = NSButton.BezelStyle(rawValue: bezel) { p.bezelStyle = b }
        if mode == 1 { p.isBordered = false }
        if mode == 2 { p.showsBorderOnlyWhileMouseInside = true }
        add(p, 10 + Double(i) * 120)
    }
    let s = NSSwitch(); s.controlSize = [.mini, .small, .regular][Int(bezel) % 3]; add(s, 390)
    y += 34
}
for size in [NSControl.ControlSize.small, .regular] {
    let p = NSPopUpButton(frame: .zero, pullsDown: false); p.addItems(withTitles: ["By provider"]); p.controlSize = size; p.font = .systemFont(ofSize: NSFont.systemFontSize(for: size)); add(p, 10)
    let s = NSSegmentedControl(labels: ["Tokens", "Cost"], trackingMode: .selectOne, target: nil, action: nil); s.segmentDistribution = .fillEqually; s.controlSize = size; s.font = p.font; add(s, 140)
    let b = NSButton(title: "Edit", target: nil, action: nil); b.controlSize = size; b.font = p.font; add(b, 280)
    let q = NSPopUpButton(frame: .zero, pullsDown: true); q.addItems(withTitles: ["Menu"]); q.controlSize = size; q.font = p.font; add(q, 340)
    y += 34
}
// Shadows around a material, in every way that could work.
final class Flat: NSView { override var isFlipped: Bool { true }; override var wantsUpdateLayer: Bool { true } }
let w4 = NSWindow(contentRect: NSRect(x: 760, y: 680, width: 520, height: 140), styleMask: [.titled], backing: .buffered, defer: false)
let stage = Flat(); stage.wantsLayer = true; w4.contentView = stage
print("clips by default", NSView().clipsToBounds)
for k in 0..<4 {
    let holder = Flat(frame: NSRect(x: 20 + Double(k) * 125, y: 40, width: 100, height: 60))
    let box = Flat(frame: holder.bounds); box.wantsLayer = true
    let blur = NSVisualEffectView(frame: box.bounds); blur.material = .popover; blur.blendingMode = .withinWindow; blur.state = .active; blur.wantsLayer = true; blur.layer!.cornerRadius = 8; blur.layer!.masksToBounds = true
    box.addSubview(blur); holder.addSubview(box); stage.addSubview(holder)
    if k != 1 { holder.clipsToBounds = false; box.clipsToBounds = false }
    let l = box.layer!, shape = NSBezierPath(roundedRect: box.bounds, xRadius: 8, yRadius: 8)
    if k < 2 {
        let shade = CALayer(), mask = CAShapeLayer(); mask.fillRule = .evenOdd; shade.mask = mask; l.insertSublayer(shade, at: 0)
        shade.frame = box.bounds; shade.shadowPath = shape.cgPath; shade.shadowColor = .black; shade.shadowOpacity = 0.6; shade.shadowRadius = 4
        let around = NSBezierPath(rect: box.bounds.insetBy(dx: -30, dy: -30)); around.append(shape); mask.frame = box.bounds; mask.path = around.cgPath
    } else {
        l.shadowColor = .black; l.shadowOpacity = 0.6; l.shadowRadius = 4
        if k == 2 { l.shadowPath = shape.cgPath }
    }
}
w4.makeKeyAndOrderFront(nil)
w2.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps: true)
DispatchQueue.main.asyncAfter(deadline: .now() + 3) {
    for (n, s) in [("chart.bar.xaxis", 13.0), ("chart.bar.fill", 13.0), ("server.rack", 13.0), ("clock", 13.0), ("circle", 14.0), ("checkmark.circle.fill", 14.0), ("arrow.left.arrow.right", 13.0), ("trash", 13.0), ("arrow.clockwise", 13.0)] {
        let i = NSImage(systemSymbolName: n, accessibilityDescription: nil)!.withSymbolConfiguration(.init(pointSize: s, weight: .regular))!
        print("symbol", n, s, i.size, i.alignmentRect)
    }
    // How wide a form gets.
    struct Wide: View {
        let w: Double
        var body: some View {
            Form { Section { Color.clear.frame(height: 20).background(GeometryReader { g in let _ = print("form", w, g.frame(in: .global).minX, g.frame(in: .global).maxX); Color.clear }) } }.formStyle(.grouped)
        }
    }
    let w3 = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1400, height: 300), styleMask: [.titled], backing: .buffered, defer: false)
    for k in 0..<30 {
        let x = 400.0 + Double(k) * 50
        w3.setContentSize(NSSize(width: x, height: 300))
        w3.contentView = NSHostingView(rootView: Wide(w: x)); w3.contentView!.layoutSubtreeIfNeeded(); w3.displayIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
    }
    print("scroller", NSScroller.preferredScrollerStyle.rawValue)
    dump(w.contentView!, 0)
    print("-- by hand")
    dump(root, 0)
    fflush(stdout)
    let t = Process(); t.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture"); t.arguments = ["-x", "-m", CommandLine.arguments[1]]
    try? t.run(); t.waitUntilExit()
    exit(0)
}
app.run()
