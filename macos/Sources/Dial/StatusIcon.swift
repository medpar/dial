import AppKit

/// Menu bar template glyph: concentric 270° dial gauge arcs for active
/// providers. Draws only the arcs of providers the user actually has accounts
/// for (1, 2, or 3 arcs), keeping the icon razor-sharp in light & dark mode.
enum StatusIcon {
    static let size = NSSize(width: 18, height: 18)
    private static let start: CGFloat = 225
    private static let sweep: CGFloat = 270

    static func image(values: [Double?], alert: Bool = false) -> NSImage {
        let activeValues = values.isEmpty ? [nil, nil] : values
        let img = NSImage(size: size, flipped: false) { rect in
            let c = NSPoint(x: rect.midX, y: rect.midY)
            func arc(radius: CGFloat, width: CGFloat, fraction: CGFloat, alpha: CGFloat) {
                guard fraction > 0 else { return }
                let p = NSBezierPath()
                p.appendArc(withCenter: c, radius: radius, startAngle: start, endAngle: start - sweep * min(fraction, 1), clockwise: true)
                p.lineWidth = width
                p.lineCapStyle = .round
                NSColor.black.withAlphaComponent(alpha).setStroke()
                p.stroke()
            }

            let radii: [(CGFloat, CGFloat)]
            switch activeValues.count {
            case 1:
                radii = [(6.8, 2.0)]
            case 2:
                radii = [(7.5, 1.65), (4.4, 1.65)]
            default:
                radii = [(7.8, 1.35), (5.3, 1.35), (2.9, 1.25)]
            }

            for (idx, spec) in radii.enumerated() {
                let (r, w) = spec
                arc(radius: r, width: w, fraction: 1, alpha: 0.25)
                if idx < activeValues.count, let v = activeValues[idx] {
                    arc(radius: r, width: w + 0.2, fraction: max(CGFloat(v) / 100, 0.05), alpha: 1.0)
                }
            }

            let knobR: CGFloat = alert ? (activeValues.count >= 3 ? 1.3 : 2.0) : (activeValues.count >= 3 ? 0.9 : 1.35)
            NSColor.black.setFill()
            NSBezierPath(ovalIn: NSRect(x: c.x - knobR, y: c.y - knobR, width: knobR * 2, height: knobR * 2)).fill()
            return true
        }
        img.isTemplate = true
        img.accessibilityDescription = "Dial"
        return img
    }
}
