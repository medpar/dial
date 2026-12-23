//! Views for everything that isn't a system control.

use super::host::Host;
use super::menu;
use super::paint;
use crate::ui::el::*;
use crate::ui::style::{point, size, Point};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::CGSize;
use objc2_foundation::*;
use objc2_quartz_core::*;
use std::cell::{Cell, RefCell};
use std::rc::Weak;

fn needs(v: &NSView) {
    v.setNeedsDisplay(true);
}

fn local(v: &NSView, e: &NSEvent) -> NSPoint {
    v.convertPoint_fromView(e.locationInWindow(), None)
}

fn inside(v: &NSView, e: &NSEvent) -> bool {
    NSMouseInRect(local(v, e), v.bounds(), true)
}

/// Follows the pointer over `v`, wherever it moves or scrolls.
fn watch_pointer(v: &NSView, moves: bool) {
    for a in v.trackingAreas() {
        v.removeTrackingArea(&a);
    }
    let mut options = NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveInActiveApp
        | NSTrackingAreaOptions::InVisibleRect;
    if moves {
        options |= NSTrackingAreaOptions::MouseMoved;
    }
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            options,
            Some(v),
            None,
        )
    };
    v.addTrackingArea(&area);
}

// Labels and symbols: they show, whatever is behind them gets the clicks.

define_class!(
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialLabel"]
    pub struct Label;

    impl Label {
        #[unsafe(method_id(hitTest:))]
        fn hit(&self, p: NSPoint) -> Option<Retained<NSView>> {
            if self.isSelectable() {
                unsafe { msg_send![super(self), hitTest: p] }
            } else {
                None
            }
        }
    }
);

/// A field set up to show text the way every label here does.
pub fn plain_label(mtm: MainThreadMarker) -> Retained<NSTextField> {
    let f: Retained<Label> = unsafe { msg_send![Label::alloc(mtm), init] };
    f.setEditable(false);
    f.setSelectable(false);
    f.setBordered(false);
    f.setBezeled(false);
    f.setDrawsBackground(false);
    if let Some(c) = f.cell() {
        c.setWraps(true);
        c.setScrollable(false);
        c.setTruncatesLastVisibleLine(true);
    }
    Retained::into_super(f)
}

define_class!(
    #[unsafe(super(NSImageView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialGlyph"]
    #[ivars = Cell<bool>]
    pub struct Glyph;

    impl Glyph {
        #[unsafe(method_id(hitTest:))]
        fn hit(&self, _p: NSPoint) -> Option<Retained<NSView>> {
            None
        }

        // Animations are lost whenever a view leaves its window.
        #[unsafe(method(viewDidMoveToWindow))]
        fn moved(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidMoveToWindow];
            }
            self.turn();
        }
    }
);

impl Glyph {
    pub fn new(mtm: MainThreadMarker) -> Retained<Glyph> {
        let this = Glyph::alloc(mtm).set_ivars(Cell::default());
        let v: Retained<Glyph> = unsafe { msg_send![super(this), init] };
        v.setImageScaling(NSImageScaling::ScaleNone);
        v.setImageAlignment(NSImageAlignment::AlignCenter);
        v.setWantsLayer(true);
        v
    }

    pub fn set(&self, s: &Symbol) {
        self.setImage(paint::symbol(&s.name, s.size, s.weight).as_deref());
        self.setContentTintColor(Some(&paint::color(s.color)));
        self.ivars().set(s.spin);
        self.turn();
    }

    fn turn(&self) {
        let Some(layer) = self.layer() else { return };
        let key = NSString::from_str("turn");
        if !self.ivars().get() {
            layer.removeAnimationForKey(&key);
            return;
        }
        let turning = unsafe { layer.animationForKey(&key) }.is_some();
        if self.window().is_none() || turning {
            return;
        }
        // Around the middle, wherever AppKit put the layer's anchor.
        let (s, a) = (self.frame().size, layer.anchorPoint());
        let (x, y) = (s.width * (0.5 - a.x), s.height * (0.5 - a.y));
        let steps: Vec<Retained<NSValue>> = (0..=36)
            .map(|i| {
                let angle = -(i as f64) * std::f64::consts::TAU / 36.0;
                let t = CATransform3D::new_translation(-x, -y, 0.0)
                    .concat(CATransform3D::new_rotation(angle, 0.0, 0.0, 1.0))
                    .concat(CATransform3D::new_translation(x, y, 0.0));
                unsafe { NSValue::valueWithCATransform3D(t) }
            })
            .collect();
        let path = NSString::from_str("transform");
        let turn = CAKeyframeAnimation::animationWithKeyPath(Some(&path));
        let steps: Vec<&AnyObject> = steps.iter().map(|v| v as &AnyObject).collect();
        unsafe { turn.setValues(Some(&NSArray::from_slice(&steps))) };
        turn.setDuration(0.9);
        turn.setRepeatCount(f32::INFINITY);
        layer.addAnimation_forKey(&turn, Some(&key));
    }
}

define_class!(
    /// A button that reads as a link.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialLinkButton"]
    pub struct LinkButton;

    impl LinkButton {
        #[unsafe(method(resetCursorRects))]
        fn cursor(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::pointingHandCursor());
        }
    }
);

impl LinkButton {
    pub fn new(mtm: MainThreadMarker) -> Retained<LinkButton> {
        unsafe { msg_send![LinkButton::alloc(mtm), init] }
    }
}

// Boxes: a painted background that may be clicked, hovered or opened.

#[derive(Default)]
pub struct BoxState {
    look: RefCell<Look>,
    act: RefCell<Act>,
    hovered: Cell<bool>,
    pressed: Cell<bool>,
    blur: RefCell<Option<Retained<NSVisualEffectView>>>,
    /// Only with a material: what draws its shadow.
    shade: RefCell<Option<(Retained<CALayer>, Retained<CAShapeLayer>)>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialBox"]
    #[ivars = BoxState]
    pub struct BoxView;

    impl BoxView {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update(&self) -> bool {
            true
        }

        #[unsafe(method(updateLayer))]
        fn update(&self) {
            self.paint();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidChangeEffectiveAppearance];
            }
            needs(self);
        }

        #[unsafe(method_id(hitTest:))]
        fn hit(&self, p: NSPoint) -> Option<Retained<NSView>> {
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: p] };
            let me: &NSView = self;
            // Boxes that only paint leave clicks to what they are part of.
            hit.filter(|v| !std::ptr::eq(&**v, me) || self.answers())
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            let (click, drop) = {
                let a = self.ivars().act.borrow();
                (a.click.is_some(), a.drop.clone())
            };
            if let Some(items) = drop {
                menu::drop_down(items(), self);
            } else if click {
                self.press(true);
            } else {
                unsafe { msg_send![super(self), mouseDown: e] }
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            if self.ivars().act.borrow().click.is_some() {
                self.press(inside(self, e));
            }
        }

        #[unsafe(method(mouseUp:))]
        fn up(&self, e: &NSEvent) {
            let click = self.ivars().act.borrow().click.clone();
            if self.ivars().pressed.get() {
                self.press(false);
                if let Some(f) = click.filter(|_| inside(self, e)) {
                    f();
                }
            }
        }

        #[unsafe(method_id(menuForEvent:))]
        fn menu_for(&self, _e: &NSEvent) -> Option<Retained<NSMenu>> {
            let items = self.ivars().act.borrow().context.clone();
            items.map(|f| menu::build(f(), self.mtm()))
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _e: &NSEvent) {
            self.hover(true);
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _e: &NSEvent) {
            self.hover(false);
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool {
            self.activate()
        }
    }
);

impl BoxView {
    pub fn new(mtm: MainThreadMarker) -> Retained<BoxView> {
        let this = BoxView::alloc(mtm).set_ivars(BoxState::default());
        let v: Retained<BoxView> = unsafe { msg_send![super(this), init] };
        v.setWantsLayer(true);
        v.setClipsToBounds(false);
        v.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::OnSetNeedsDisplay);
        v
    }

    fn activate(&self) -> bool {
        let (click, drop) = {
            let a = self.ivars().act.borrow();
            (a.click.clone(), a.drop.clone())
        };
        if let Some(items) = drop {
            menu::drop_down(items(), self);
            return true;
        }
        if let Some(f) = &click {
            f();
        }
        click.is_some()
    }

    fn answers(&self) -> bool {
        let a = self.ivars().act.borrow();
        a.click.is_some() || a.drop.is_some() || a.context.is_some()
    }

    /// The blurred background, which stays below everything else in the box.
    pub fn floor(&self) -> Option<Retained<NSView>> {
        let blur = self.ivars().blur.borrow().clone();
        blur.map(Retained::into_super)
    }

    pub fn set(&self, look: &Look, act: &Act) {
        let s = self.ivars();
        if *s.look.borrow() != *look {
            *s.look.borrow_mut() = look.clone();
            needs(self);
            self.fade();
        }
        if look.material && s.blur.borrow().is_none() {
            self.add_blur(look.radius);
        }
        let mut old = s.act.borrow_mut();
        if act.hover.is_some() && old.hover.is_none() {
            watch_pointer(self, false);
        }
        if act.help != old.help {
            self.setToolTip(act.help.as_deref().map(NSString::from_str).as_deref());
        }
        let button = act.click.is_some() || act.drop.is_some();
        self.setAccessibilityElement(button || act.label.is_some());
        if button {
            self.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
            self.setAccessibilitySelected(act.selected);
        }
        let label = act.label.as_ref().or(act.help.as_ref());
        self.setAccessibilityLabel(label.map(|l| NSString::from_str(l)).as_deref());
        *old = act.clone();
    }

    fn add_blur(&self, radius: f64) {
        let v = NSVisualEffectView::new(self.mtm());
        v.setMaterial(NSVisualEffectMaterial::Popover);
        v.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        v.setState(NSVisualEffectState::Active);
        v.setFrame(self.bounds());
        v.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        v.setWantsLayer(true);
        if let Some(l) = v.layer() {
            l.setMasksToBounds(true);
            l.setCornerRadius(self.radius(radius));
            l.setCornerCurve(unsafe { kCACornerCurveContinuous });
        }
        self.addSubview_positioned_relativeTo(&v, NSWindowOrderingMode::Below, None);
        *self.ivars().blur.borrow_mut() = Some(v);
    }

    /// Never rounder than a capsule.
    fn radius(&self, r: f64) -> f64 {
        let s = self.bounds().size;
        r.min(s.width / 2.0).min(s.height / 2.0).max(0.0)
    }

    fn paint(&self) {
        let look = self.ivars().look.borrow();
        let Some(l) = self.layer() else { return };
        let radius = self.radius(look.radius);
        let shaded = look.shadow.is_some() && std::env::var_os("DIAL_DUMP").is_some();
        let say = |at: &str| {
            if shaded {
                eprintln!(
                    "paint {at} clips {} masks {}",
                    self.clipsToBounds(),
                    l.masksToBounds()
                );
            }
        };
        say("start");
        l.setCornerRadius(radius);
        say("radius");
        l.setCornerCurve(unsafe { kCACornerCurveContinuous });
        say("curve");
        l.setBackgroundColor(look.fill.map(|c| paint::color(c).CGColor()).as_deref());
        match &look.border {
            Some(b) => {
                l.setBorderWidth(b.width);
                l.setBorderColor(Some(&paint::color(b.color).CGColor()));
            }
            None => l.setBorderWidth(0.0),
        }
        say("border");
        match &look.shadow {
            Some(s) => {
                l.setShadowColor(Some(&paint::color(s.color).CGColor()));
                l.setShadowOpacity(1.0);
                // SwiftUI's radius is twice Core Animation's.
                l.setShadowRadius(s.radius / 2.0);
                // The layer of a flipped view counts down as well.
                l.setShadowOffset(CGSize::new(0.0, s.y));
                if look.material {
                    l.setShadowOpacity(0.0);
                    self.shade(s, radius);
                }
            }
            None => l.setShadowOpacity(0.0),
        }
        if let Some(b) = self.ivars().blur.borrow().as_ref().and_then(|b| b.layer()) {
            b.setCornerRadius(radius);
        }
        say("shadow");
        // Shadows lie outside.
        self.setClipsToBounds(false);
        l.setMasksToBounds(false);
        say("end");
    }

    /// A material casts no shadow by itself. This one stays outside of it,
    /// where it can't darken what shines through.
    fn shade(&self, s: &Shadow, radius: f64) {
        let Some(l) = self.layer() else { return };
        let mut shade = self.ivars().shade.borrow_mut();
        let (shade, mask) = shade.get_or_insert_with(|| {
            let (shade, mask) = (CALayer::new(), CAShapeLayer::new());
            mask.setFillRule(unsafe { kCAFillRuleEvenOdd });
            unsafe { shade.setMask(Some(&mask)) };
            l.insertSublayer_atIndex(&shade, 0);
            (shade, mask)
        });
        let b = self.bounds();
        let shape = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, radius, radius);
        shade.setFrame(b);
        shade.setShadowPath(Some(&shape.CGPath()));
        shade.setShadowColor(Some(&paint::color(s.color).CGColor()));
        shade.setShadowOpacity(1.0);
        shade.setShadowRadius(s.radius / 2.0);
        shade.setShadowOffset(CGSize::new(0.0, s.y));
        let far = 3.0 * s.radius + s.y;
        let around = NSBezierPath::bezierPathWithRect(NSRect::new(
            NSPoint::new(-far, -far),
            NSSize::new(b.size.width + 2.0 * far, b.size.height + 2.0 * far),
        ));
        around.appendBezierPath(&shape);
        mask.setFrame(NSRect::new(NSPoint::ZERO, b.size));
        mask.setPath(Some(&around.CGPath()));
    }

    fn fade(&self) {
        let pressed = if self.ivars().pressed.get() { 0.7 } else { 1.0 };
        self.setAlphaValue(self.ivars().look.borrow().opacity * pressed);
    }

    fn press(&self, on: bool) {
        if self.ivars().pressed.replace(on) != on {
            self.fade();
        }
    }

    fn hover(&self, on: bool) {
        if self.ivars().hovered.replace(on) != on {
            let f = self.ivars().act.borrow().hover.clone();
            if let Some(f) = f {
                f(on);
            }
        }
    }

    /// The box is about to go: nothing may think it is still pointed at.
    pub fn leave(&self) {
        self.hover(false);
    }
}

// Canvases

#[derive(Default)]
pub struct PlotState {
    canvas: RefCell<Option<Canvas>>,
    pointer: Cell<Option<Point>>,
    host: RefCell<Weak<Host>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialPlot"]
    #[ivars = PlotState]
    pub struct Plot;

    impl Plot {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let canvas = self.ivars().canvas.borrow().clone();
            if let Some(c) = canvas {
                let s = self.bounds().size;
                paint::draw(&(c.draw)(size(s.width, s.height), self.ivars().pointer.get()));
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, e: &NSEvent) {
            self.point_at(Some(e));
        }

        #[unsafe(method(mouseMoved:))]
        fn moved(&self, e: &NSEvent) {
            self.point_at(Some(e));
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _e: &NSEvent) {
            self.point_at(None);
        }
    }
);

impl Plot {
    pub fn new(host: Weak<Host>, mtm: MainThreadMarker) -> Retained<Plot> {
        let this = Plot::alloc(mtm).set_ivars(PlotState {
            host: RefCell::new(host),
            ..PlotState::default()
        });
        let v: Retained<Plot> = unsafe { msg_send![super(this), init] };
        v.setAccessibilityElement(true);
        v.setAccessibilityRole(Some(unsafe { NSAccessibilityImageRole }));
        watch_pointer(&v, true);
        v
    }

    pub fn set(&self, c: &Canvas) {
        self.setAccessibilityLabel(Some(&NSString::from_str(&c.label)));
        *self.ivars().canvas.borrow_mut() = Some(c.clone());
        needs(self);
        // New numbers under a pointer that stays where it is.
        if self.ivars().pointer.get().is_some() {
            self.show_tip();
        }
    }

    fn point_at(&self, e: Option<&NSEvent>) {
        self.point(e.map(|e| local(self, e)));
    }

    /// The pointer rests here after a scroll.
    pub fn rest(&self, in_window: NSPoint) {
        self.point(Some(self.convertPoint_fromView(in_window, None)));
    }

    fn point(&self, p: Option<NSPoint>) {
        // What passes under the pointer during a scroll stays quiet.
        let host = self.ivars().host.borrow().upgrade();
        let p = p.filter(|_| !host.is_some_and(|h| h.scrolling()));
        self.ivars().pointer.set(p.map(|p| point(p.x, p.y)));
        needs(self);
        self.show_tip();
    }

    fn show_tip(&self) {
        let canvas = self.ivars().canvas.borrow().clone();
        let host = self.ivars().host.borrow().upgrade();
        let (Some(c), Some(host)) = (canvas, host) else {
            return;
        };
        let s = self.bounds().size;
        let p = self.ivars().pointer.get().filter(|_| !host.scrolling());
        let tip = p
            .zip(c.tip)
            .and_then(|(p, f)| f(size(s.width, s.height), p));
        host.show_tip(tip.map(|(at, el)| {
            let at = host
                .view
                .convertPoint_fromView(NSPoint::new(at.x, at.y), Some(self));
            (point(at.x, at.y), el)
        }));
    }

    pub fn leave(&self) {
        if self.ivars().pointer.take().is_some() {
            if let Some(h) = self.ivars().host.borrow().upgrade() {
                h.show_tip(None);
            }
        }
    }
}

// Containers

define_class!(
    /// Counts down from the top, as the layout does.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialFlipped"]
    pub struct Flipped;

    impl Flipped {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
    }
);

impl Flipped {
    pub fn new(mtm: MainThreadMarker) -> Retained<Flipped> {
        unsafe { msg_send![Flipped::alloc(mtm), init] }
    }
}

define_class!(
    /// Holds what floats under the pointer. Clicks and scrolling go to what
    /// is behind it.
    #[unsafe(super(Flipped, NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialFloat"]
    pub struct Float;

    impl Float {
        #[unsafe(method_id(hitTest:))]
        fn hit(&self, _p: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }
);

impl Float {
    pub fn new(mtm: MainThreadMarker) -> Retained<Float> {
        let v: Retained<Float> = unsafe { msg_send![Float::alloc(mtm), init] };
        // The shadow lies outside.
        v.setClipsToBounds(false);
        v
    }
}

define_class!(
    /// Scrolls below its scroller, also where that is always visible.
    #[unsafe(super(NSScrollView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialScroller"]
    #[ivars = Weak<Host>]
    pub struct Scroller;

    impl Scroller {
        #[unsafe(method(tile))]
        fn arrange(&self) {
            unsafe {
                let _: () = msg_send![super(self), tile];
            }
            let clip = self.contentView();
            if clip.frame().size.width < self.bounds().size.width {
                clip.setFrame(self.bounds());
            }
        }

        #[unsafe(method(reflectScrolledClipView:))]
        fn scrolled(&self, clip: &NSClipView) {
            unsafe {
                let _: () = msg_send![super(self), reflectScrolledClipView: clip];
            }
            if let Some(h) = self.ivars().upgrade() {
                h.scrolled(clip.bounds().origin.y);
            }
        }
    }
);

impl Scroller {
    pub fn new(host: Weak<Host>, mtm: MainThreadMarker) -> Retained<Scroller> {
        let this = Scroller::alloc(mtm).set_ivars(host);
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// The root of a screen.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialHost"]
    #[ivars = RefCell<Weak<Host>>]
    pub struct HostView;

    impl HostView {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts(&self) -> bool {
            self.host().is_some_and(|h| h.keys)
        }

        #[unsafe(method_id(hitTest:))]
        fn hit(&self, p: NSPoint) -> Option<Retained<NSView>> {
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: p] };
            let me: &NSView = self;
            let floats = self.host().is_some_and(|h| h.floats());
            hit.filter(|v| !floats || !std::ptr::eq(&**v, me))
        }

        #[unsafe(method(setFrameSize:))]
        fn resized(&self, s: NSSize) {
            unsafe {
                let _: () = msg_send![super(self), setFrameSize: s];
            }
            if let Some(h) = self.host() {
                h.resized();
            }
        }

        #[unsafe(method(viewDidMoveToWindow))]
        fn moved(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidMoveToWindow];
            }
            if let Some(h) = self.host() {
                h.mark();
            }
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn rescaled(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidChangeBackingProperties];
            }
            if let Some(h) = self.host() {
                h.mark();
            }
        }

        #[unsafe(method(keyDown:))]
        fn key(&self, e: &NSEvent) {
            let key = match e.keyCode() {
                126 => Some(FieldKey::Up),
                125 => Some(FieldKey::Down),
                36 | 76 => Some(FieldKey::Return),
                53 => Some(FieldKey::Escape),
                _ => None,
            };
            let used = key.zip(self.host()).is_some_and(|(k, h)| h.key(k));
            if !used {
                unsafe { msg_send![super(self), keyDown: e] }
            }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn command(&self, e: &NSEvent) -> bool {
            self.run(e) || unsafe { msg_send![super(self), performKeyEquivalent: e] }
        }
    }
);

impl HostView {
    pub fn new(mtm: MainThreadMarker) -> Retained<HostView> {
        let this = HostView::alloc(mtm).set_ivars(RefCell::default());
        let v: Retained<HostView> = unsafe { msg_send![super(this), init] };
        // A toast casts its shadow outside.
        v.setClipsToBounds(false);
        v
    }

    fn run(&self, e: &NSEvent) -> bool {
        let keys = e.charactersIgnoringModifiers();
        e.modifierFlags().contains(NSEventModifierFlags::Command)
            && keys
                .zip(self.host())
                .is_some_and(|(k, h)| h.command(&k.to_string()))
    }

    pub fn attach(&self, h: Weak<Host>) {
        *self.ivars().borrow_mut() = h;
    }

    fn host(&self) -> Option<std::rc::Rc<Host>> {
        self.ivars().borrow().upgrade()
    }
}
