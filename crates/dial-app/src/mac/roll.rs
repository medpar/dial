//! Draws a figure while it changes, over the label that shows it.

use super::paint::{self, TEXT_PADDING};
use crate::ui::el::Text;
use crate::ui::roll::{self, Move, Pose};
use crate::ui::style::{Font, PRIMARY, WHITE};
use objc2::rc::Retained;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::CADisplayLink;
use std::cell::{Cell, RefCell};
use std::time::Instant;

struct Glyph {
    text: Retained<NSAttributedString>,
    /// The same without any transparency, to cast a shadow.
    shape: Retained<NSAttributedString>,
    step: Move,
    delay: f64,
    /// The left edge in the old and in the new text.
    from: f64,
    to: f64,
    /// What it covers, from the left edge and the top of the line.
    ink: NSRect,
}

#[derive(Default)]
pub struct RollState {
    glyphs: RefCell<Vec<Glyph>>,
    label: RefCell<Option<Retained<NSTextField>>>,
    link: RefCell<Option<Retained<CADisplayLink>>>,
    began: Cell<Option<Instant>>,
    /// New characters come from below.
    up: Cell<bool>,
    margin: Cell<NSPoint>,
    length: Cell<f64>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialRoll"]
    #[ivars = RollState]
    struct Roll;

    impl Roll {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        #[unsafe(method_id(hitTest:))]
        fn hit(&self, _p: NSPoint) -> Option<Retained<NSView>> {
            None
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _link: &CADisplayLink) {
            if self.age() > self.ivars().length.get() {
                self.end();
            } else {
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(viewDidMoveToWindow))]
        fn moved(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidMoveToWindow];
            }
            if self.window().is_none() {
                self.end();
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _r: NSRect) {
            let t = self.age();
            for g in self.ivars().glyphs.borrow().iter() {
                self.draw_glyph(g, t - g.delay);
            }
        }
    }
);

/// Something blurred is the shadow of a character this far out of sight.
const AWAY: f64 = 4000.0;

impl Roll {
    fn age(&self) -> f64 {
        let began = self.ivars().began.get();
        began.map_or(0.0, |b| b.elapsed().as_secs_f64())
    }

    /// Shows the label again.
    fn end(&self) {
        let s = self.ivars();
        if let Some(l) = s.link.take() {
            l.invalidate();
        }
        if let Some(l) = s.label.take() {
            l.setAlphaValue(1.0);
            self.removeFromSuperview();
        }
    }

    fn draw_glyph(&self, g: &Glyph, t: f64) {
        let s = self.ivars();
        let still = Pose {
            rise: 0.0,
            scale: 1.0,
            alpha: 1.0,
            blur: 0.0,
        };
        let (pose, x) = match g.step {
            Move::Stays(..) => (still, g.from + (g.to - g.from) * roll::spring(t)),
            Move::Leaves(_) => (roll::leaves(t), g.from),
            Move::Comes(_) => (roll::comes(t), g.to),
        };
        let Some(c) = NSGraphicsContext::currentContext().filter(|_| pose.alpha > 0.004) else {
            return;
        };
        let height = g.ink.size.height;
        let rise = pose.rise * height * if s.up.get() { 1.0 } else { -1.0 };
        let blur = pose.blur * height;
        let origin = NSPoint::new(s.margin.get().x + x, s.margin.get().y);
        let middle = NSPoint::new(
            origin.x + g.ink.origin.x + g.ink.size.width / 2.0,
            origin.y + g.ink.origin.y + height / 2.0,
        );
        c.saveGraphicsState();
        let cg = c.CGContext();
        objc2_core_graphics::CGContext::set_alpha(Some(&cg), pose.alpha);
        let blurred = blur > 0.15;
        if blurred {
            let shadow = NSShadow::new();
            shadow.setShadowColor(Some(&paint::color(PRIMARY)));
            shadow.setShadowOffset(NSSize::new(AWAY, 0.0));
            shadow.setShadowBlurRadius(2.0 * blur);
            shadow.set();
        }
        let m = NSAffineTransform::new();
        let away = if blurred { AWAY } else { 0.0 };
        m.translateXBy_yBy(middle.x - away, middle.y - rise);
        m.scaleBy(pose.scale);
        m.translateXBy_yBy(-middle.x, -middle.y);
        m.concat();
        let text = if blurred { &g.shape } else { &g.text };
        text.drawAtPoint(origin);
        c.restoreGraphicsState();
    }
}

fn ink(text: &NSAttributedString, f: Font) -> NSRect {
    let most = NSSize::new(1e4, 1e4);
    let options = NSStringDrawingOptions::UsesDeviceMetrics;
    let r = text.boundingRectWithSize_options_context(most, options, None);
    // From the baseline up to from the top down.
    let top = paint::font(f).ascender() - r.origin.y - r.size.height;
    NSRect::new(NSPoint::new(r.origin.x, top), r.size)
}

/// Changes `label`, which shows `new` already, from `old` to that.
pub fn roll(label: &NSTextField, old: &Text, new: &Text, up: bool) {
    let Some(parent) = (unsafe { label.superview() }) else {
        return;
    };
    // One that hasn't finished gives way.
    for v in parent.subviews().iter() {
        if let Some(r) = v.downcast_ref::<Roll>() {
            let its = r.ivars().label.borrow().clone();
            if its.is_some_and(|l| std::ptr::eq(&*l, label)) {
                r.end();
            }
        }
    }
    let f = new.font();
    let chars = |t: &Text| -> Vec<(char, f64)> {
        let s = t.string();
        s.char_indices()
            .map(|(i, c)| (c, paint::styled(&s[..i], f, PRIMARY).size().width))
            .collect()
    };
    let (a, b) = (chars(old), chars(new));
    let steps = roll::moves(&old.string(), &new.string());
    let length = roll::length(&steps);
    let glyphs = steps
        .into_iter()
        .map(|(step, delay)| {
            let ((c, from), to) = match step {
                Move::Stays(i, j) => (a[i], b[j].1),
                Move::Leaves(i) => (a[i], a[i].1),
                Move::Comes(j) => (b[j], b[j].1),
            };
            let text = paint::styled(&c.to_string(), f, PRIMARY);
            Glyph {
                ink: ink(&text, f),
                shape: paint::styled(&c.to_string(), f, WHITE),
                text,
                step,
                delay,
                from,
                to,
            }
        })
        .collect();

    let mtm = label.mtm();
    let v: Retained<Roll> = {
        let this = Roll::alloc(mtm).set_ivars(RollState::default());
        unsafe { msg_send![super(this), init] }
    };
    let frame = label.frame();
    let old_width = a.last().map_or(0.0, |l| l.1 + f.size);
    let margin = NSPoint::new(f.size / 2.0, f.size / 2.0);
    v.setFrame(NSRect::new(
        NSPoint::new(frame.origin.x - margin.x, frame.origin.y - margin.y),
        NSSize::new(
            frame.size.width.max(old_width) + 2.0 * margin.x,
            frame.size.height + 2.0 * margin.y,
        ),
    ));
    let s = v.ivars();
    s.glyphs.replace(glyphs);
    s.label.replace(Some(label.retain()));
    s.began.set(Some(Instant::now()));
    s.up.set(up);
    s.margin
        .set(NSPoint::new(margin.x + TEXT_PADDING, margin.y));
    s.length.set(length);
    parent.addSubview_positioned_relativeTo(&v, NSWindowOrderingMode::Above, Some(label));
    label.setAlphaValue(0.0);
    let link = unsafe { v.displayLinkWithTarget_selector(&v, sel!(tick:)) };
    unsafe { link.addToRunLoop_forMode(&NSRunLoop::currentRunLoop(), NSRunLoopCommonModes) };
    s.link.replace(Some(link));
}
