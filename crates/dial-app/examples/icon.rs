//! Renders the Dial app icon into an .iconset: a graphite squircle with two
//! concentric gauge arcs (Claude orange outside, Codex teal inside) and a knob.
//!
//!     cargo run -p dial-app --example icon -- Dial.iconset
//!     iconutil -c icns Dial.iconset -o crates/dial-app/resources/Dial.icns

#[cfg(target_os = "macos")]
fn main() {
    let out = std::env::args().nth(1).unwrap_or("Dial.iconset".into());
    std::fs::create_dir_all(&out).expect("create the folder");
    for points in [16, 32, 128, 256, 512] {
        for (scale, suffix) in [(1, ""), (2, "@2x")] {
            let file = format!("{out}/icon_{points}x{points}{suffix}.png");
            std::fs::write(file, mac::render(points * scale)).expect("write the picture");
        }
    }
    println!("wrote {out}");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Only macOS can draw the icon.");
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::Retained;
    use objc2::AnyThread;
    use objc2_app_kit::*;
    use objc2_foundation::*;

    fn rgb(r: f64, g: f64, b: f64) -> Retained<NSColor> {
        NSColor::colorWithCalibratedRed_green_blue_alpha(r, g, b, 1.0)
    }

    fn gray(w: f64, a: f64) -> Retained<NSColor> {
        NSColor::colorWithCalibratedWhite_alpha(w, a)
    }

    /// Draws with a shadow below, in pixels.
    fn shadowed(drop: f64, blur: f64, alpha: f64, draw: impl Fn()) {
        NSGraphicsContext::saveGraphicsState_class();
        let s = NSShadow::new();
        s.setShadowOffset(NSSize::new(0.0, -drop));
        s.setShadowBlurRadius(blur);
        s.setShadowColor(Some(&gray(0.0, alpha)));
        s.set();
        draw();
        NSGraphicsContext::restoreGraphicsState_class();
    }

    pub fn render(px: isize) -> Vec<u8> {
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                px,
                px,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                0,
                0,
            )
        }
        .expect("a bitmap");
        NSGraphicsContext::saveGraphicsState_class();
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep);
        NSGraphicsContext::setCurrentContext(context.as_deref());
        draw(px as f64);
        NSGraphicsContext::restoreGraphicsState_class();
        unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        }
        .expect("a PNG")
        .to_vec()
    }

    fn draw(s: f64) {
        // macOS icon grid: 824/1024 body with a soft drop shadow.
        let inset = s * 100.0 / 1024.0;
        let unit = s - inset * 2.0;
        let (x, y) = (inset, inset * 1.12);
        let body = NSRect::new(NSPoint::new(x, y), NSSize::new(unit, unit));
        let radius = unit * 0.225;
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(body, radius, radius);
        shadowed(s * 0.012, s * 0.03, 0.35, || {
            gray(0.11, 1.0).setFill();
            path.fill();
        });
        let shade = NSGradient::initWithStartingColor_endingColor(
            NSGradient::alloc(),
            &rgb(0.19, 0.19, 0.21),
            &rgb(0.08, 0.08, 0.09),
        );
        if let Some(g) = shade {
            g.drawInBezierPath_angle(&path, -90.0);
        }

        let c = NSPoint::new(x + unit / 2.0, y + unit / 2.0);
        let (start, sweep) = (225.0_f64, 270.0);
        let arc = |r: f64, fraction: f64, color: Retained<NSColor>| {
            let p = NSBezierPath::new();
            p.setLineWidth(unit * 0.072);
            p.setLineCapStyle(NSLineCapStyle::Round);
            p.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                c,
                unit * r,
                start,
                start - sweep * fraction,
                true,
            );
            color.setStroke();
            p.stroke();
        };
        arc(0.33, 1.0, gray(1.0, 0.09));
        arc(0.205, 1.0, gray(1.0, 0.09));
        arc(0.33, 0.72, rgb(0.85, 0.47, 0.34));
        arc(0.205, 0.46, rgb(0.16, 0.72, 0.64));

        // Knob with a pointer notch.
        let knob = unit * 0.085;
        shadowed(unit * 0.008, unit * 0.02, 0.5, || {
            gray(0.96, 1.0).setFill();
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(c.x - knob, c.y - knob),
                NSSize::new(knob * 2.0, knob * 2.0),
            ))
            .fill();
        });
        let (sin, cos) = (start - sweep * 0.72).to_radians().sin_cos();
        let at = |r: f64| NSPoint::new(c.x + cos * knob * r, c.y + sin * knob * r);
        let notch = NSBezierPath::new();
        notch.setLineWidth(unit * 0.018);
        notch.setLineCapStyle(NSLineCapStyle::Round);
        notch.moveToPoint(at(0.2));
        notch.lineToPoint(at(0.72));
        gray(0.15, 1.0).setStroke();
        notch.stroke();
    }
}
