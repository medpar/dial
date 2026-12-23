//! The menu bar glyph: 270° gauge arcs, one per provider that has accounts.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::*;

const SIZE: NSSize = NSSize::new(18.0, 18.0);
const START: f64 = 225.0;
const SWEEP: f64 = 270.0;

/// How full each provider's account in use is, 0 to 100, if known.
pub fn image(values: &[Option<f64>], alert: bool) -> Retained<NSImage> {
    let values = if values.is_empty() {
        &[None, None]
    } else {
        values
    }
    .to_vec();
    let draw = RcBlock::new(move |r: NSRect| {
        let c = NSPoint::new(r.size.width / 2.0, r.size.height / 2.0);
        gauge(&values, alert, c);
        objc2::runtime::Bool::YES
    });
    let img = NSImage::imageWithSize_flipped_drawingHandler(SIZE, false, &draw);
    img.setTemplate(true);
    img.setAccessibilityDescription(Some(&NSString::from_str("Dial")));
    img
}

fn gauge(values: &[Option<f64>], alert: bool, c: NSPoint) {
    let arc = |radius: f64, width: f64, fraction: f64, alpha: f64| {
        let p = NSBezierPath::bezierPath();
        p.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
            c,
            radius,
            START,
            START - SWEEP * fraction.min(1.0),
            true,
        );
        p.setLineWidth(width);
        p.setLineCapStyle(NSLineCapStyle::Round);
        NSColor::blackColor()
            .colorWithAlphaComponent(alpha)
            .setStroke();
        p.stroke();
    };
    let rings: &[(f64, f64)] = match values.len() {
        1 => &[(6.8, 2.0)],
        2 => &[(7.5, 1.65), (4.4, 1.65)],
        _ => &[(7.8, 1.35), (5.3, 1.35), (2.9, 1.25)],
    };
    for ((radius, width), v) in rings.iter().zip(values) {
        arc(*radius, *width, 1.0, 0.25);
        if let Some(v) = v {
            arc(*radius, width + 0.2, (v / 100.0).max(0.05), 1.0);
        }
    }
    let knob = match (alert, values.len() >= 3) {
        (true, true) => 1.3,
        (true, false) => 2.0,
        (false, true) => 0.9,
        (false, false) => 1.35,
    };
    NSColor::blackColor().setFill();
    let dot = NSRect::new(
        NSPoint::new(c.x - knob, c.y - knob),
        NSSize::new(knob * 2.0, knob * 2.0),
    );
    NSBezierPath::bezierPathWithOvalInRect(dot).fill();
}
