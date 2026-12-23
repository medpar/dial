//! Shows a screen: lays it out and makes the native views match, touching
//! only what changed.

use super::controls::Control;
use super::paint::{self, Meter, TEXT_PADDING};
use super::roll;
use super::views::*;
use crate::rt;
use crate::ui::el::*;
use crate::ui::layout::{place, size_of, tag, Measure, Placed};
use crate::ui::screen::Screen;
use crate::ui::style::{point, size, Point, Rect, Size};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::Message;
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::{kCATransitionFade, CAMediaTiming, CATransaction, CATransition};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

pub enum Sizing {
    /// As big as its container.
    Fill,
    /// As big as it wants to be, at most this wide; the callback makes room.
    Fit(f64, Box<dyn Fn(Size)>),
}

/// A scroll is over when the page stayed put for this long.
const REST: Duration = Duration::from_millis(150);

/// Handles a selector such as `moveDown:`, or says it doesn't.
type Command = Box<dyn Fn(&str) -> bool>;

pub struct Host {
    pub view: Retained<HostView>,
    pub screen: Rc<dyn Screen>,
    sizing: Sizing,
    /// Wants arrow keys and Return.
    pub keys: bool,
    commands: RefCell<Option<Command>>,
    /// Runs after each drawing.
    after: RefCell<Option<Rc<dyn Fn()>>>,
    nodes: RefCell<Vec<Node>>,
    tip: RefCell<Option<(Retained<Float>, Vec<Node>)>>,
    pending: Cell<bool>,
    /// Where the page is, and when it last moved.
    scroll: Cell<(f64, Option<Instant>)>,
    settling: Cell<bool>,
    meter: Rc<Meter>,
    me: Weak<Host>,
}

struct Node {
    id: u64,
    tag: u8,
    frame: Rect,
    native: Native,
    children: Vec<Node>,
}

enum Native {
    Box(Retained<BoxView>),
    Scroll(Retained<NSScrollView>, Retained<Flipped>, Shown),
    Label(Retained<NSTextField>, Option<Text>),
    Glyph(Retained<Glyph>, Option<Symbol>),
    Plot(Retained<Plot>),
    Control(Control),
}

#[derive(Default)]
struct Shown {
    end: Option<usize>,
    show: Option<String>,
}

fn ns(r: Rect) -> NSRect {
    NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h))
}

pub fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Lets view changes made in `f` move instead of jump.
pub fn animate(secs: f64, f: impl Fn() + 'static) {
    if reduce_motion() {
        return f();
    }
    let block = RcBlock::new(move |c: NonNull<NSAnimationContext>| {
        let c = unsafe { c.as_ref() };
        c.setDuration(secs);
        c.setAllowsImplicitAnimation(true);
        f();
    });
    NSAnimationContext::runAnimationGroup(&block);
}

impl Host {
    pub fn new(screen: Rc<dyn Screen>, sizing: Sizing, keys: bool) -> Rc<Host> {
        let view = HostView::new(super::mtm());
        let host = Rc::new_cyclic(|me: &Weak<Host>| Host {
            view,
            screen,
            sizing,
            keys,
            commands: RefCell::default(),
            after: RefCell::default(),
            nodes: RefCell::default(),
            tip: RefCell::default(),
            pending: Cell::default(),
            scroll: Cell::default(),
            settling: Cell::default(),
            meter: Meter::shared(),
            me: me.clone(),
        });
        host.view.attach(Rc::downgrade(&host));
        let me = Rc::downgrade(&host);
        host.screen.ui().attach(move || {
            if let Some(h) = me.upgrade() {
                h.mark();
            }
        });
        host
    }

    pub fn on_command(&self, f: impl Fn(&str) -> bool + 'static) {
        *self.commands.borrow_mut() = Some(Box::new(f));
    }

    pub fn after_drawing(&self, f: impl Fn() + 'static) {
        *self.after.borrow_mut() = Some(Rc::new(f));
    }

    pub fn floats(&self) -> bool {
        matches!(self.sizing, Sizing::Fit(..)) && !self.keys
    }

    pub fn key(&self, k: FieldKey) -> bool {
        self.screen.clone().key(k)
    }

    pub fn command(&self, k: &str) -> bool {
        self.commands.borrow().as_ref().is_some_and(|f| f(k))
    }

    /// Draws again soon; many changes at once are drawn once.
    pub fn mark(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let me = Rc::downgrade(self);
        rt::later(move || {
            if let Some(h) = me.upgrade() {
                if h.pending.get() {
                    h.draw();
                }
            }
        });
    }

    /// Follows a resize at once, or the content would lag behind the window.
    pub fn resized(self: &Rc<Self>) {
        if matches!(self.sizing, Sizing::Fill) && !self.nodes.borrow().is_empty() {
            self.draw();
        }
    }

    pub fn draw(self: &Rc<Self>) {
        self.pending.set(false);
        let scale = self.view.window().map(|w| w.backingScaleFactor());
        self.meter.scale.set(scale.unwrap_or(2.0).max(1.0));
        let el = self.screen.clone().view();
        let m = &*self.meter;
        let (room, top) = match &self.sizing {
            Sizing::Fill => {
                let s = self.view.bounds().size;
                let top = self.view.safeAreaInsets().top;
                (size(s.width, (s.height - top).max(0.0)), top)
            }
            Sizing::Fit(most, _) => {
                let s = size_of(&el, Some(*most), None, m);
                (size(s.w.ceil(), s.h.ceil()), 0.0)
            }
        };
        if let Sizing::Fit(_, resize) = &self.sizing {
            resize(room);
        }
        if room.w <= 0.0 || room.h <= 0.0 {
            return;
        }
        let mut placed = place(&el, room, m);
        for p in &mut placed {
            // What scrolls goes on below the toolbar.
            if top > 0.0 && p.frame.y == 0.0 && matches!(p.el.kind, Kind::Scroll { .. }) {
                p.frame.h += top;
            } else {
                p.frame.y += top;
            }
        }
        // A callback from a view being changed must not start over halfway.
        let Ok(mut nodes) = self.nodes.try_borrow_mut() else {
            return self.mark();
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.sync(&self.view, None, &mut nodes, &placed);
        CATransaction::commit();
        drop(nodes);
        let after = self.after.borrow().clone();
        if let Some(f) = after {
            f();
        }
    }

    fn sync(&self, parent: &NSView, floor: Option<&NSView>, nodes: &mut Vec<Node>, to: &[Placed]) {
        let mut old: HashMap<u64, (usize, Node)> = nodes
            .drain(..)
            .enumerate()
            .map(|(i, n)| (n.id, (i, n)))
            .collect();
        let mut below: Option<Retained<NSView>> = floor.map(|v| v.retain());
        let mut last = None;
        for p in to {
            let t = tag(&p.el.kind);
            let kept = match old.remove(&p.id) {
                Some((i, n)) if n.tag == t => Some((i, n)),
                Some((_, n)) => {
                    n.remove();
                    None
                }
                None => None,
            };
            let fresh = kept.is_none();
            let (at, mut node) = match kept {
                Some((i, n)) => (Some(i), n),
                None => (None, self.make(p, t)),
            };
            self.update(&mut node, p, fresh);
            // Adding a view again would take the cursor out of a field, so
            // only views that changed places move.
            let in_order = at.is_some() && at > last;
            if in_order {
                last = at;
            } else {
                let v = node.native.view();
                let mode = if below.is_some() {
                    NSWindowOrderingMode::Above
                } else {
                    NSWindowOrderingMode::Below
                };
                parent.addSubview_positioned_relativeTo(v, mode, below.as_deref());
                if fresh {
                    appear(v, p);
                }
            }
            below = Some(node.native.view().retain());
            nodes.push(node);
        }
        for (_, n) in old.into_values() {
            n.remove();
        }
    }

    fn make(&self, p: &Placed, tag: u8) -> Node {
        let mtm = super::mtm();
        let native = match &p.el.kind {
            Kind::Panel { .. } => Native::Box(BoxView::new(mtm)),
            Kind::Scroll { .. } => {
                let (v, doc) = (Scroller::new(self.me.clone(), mtm), Flipped::new(mtm));
                v.setDrawsBackground(false);
                v.setBorderType(NSBorderType::NoBorder);
                v.setHasVerticalScroller(true);
                v.setAutohidesScrollers(true);
                v.setDocumentView(Some(&doc));
                Native::Scroll(Retained::into_super(v), doc, Shown::default())
            }
            Kind::Text(_) => Native::Label(plain_label(mtm), None),
            Kind::Symbol(_) => Native::Glyph(Glyph::new(mtm), None),
            Kind::Canvas(_) => Native::Plot(Plot::new(self.me.clone(), mtm)),
            k => match Control::new(k, mtm) {
                Some(c) => Native::Control(c),
                None => unreachable!("layout places only things with a view"),
            },
        };
        Node {
            id: p.id,
            tag,
            frame: Rect::default(),
            native,
            children: vec![],
        }
    }

    fn update(&self, node: &mut Node, p: &Placed, fresh: bool) {
        let moved = fresh || node.frame != p.frame;
        node.frame = p.frame;
        let frame = ns(p.frame);
        match (&mut node.native, &p.el.kind) {
            (Native::Box(v), Kind::Panel { look, act, .. }) => {
                if moved && look.glide && !fresh {
                    let v = v.clone();
                    animate(0.35, move || v.setFrame(frame));
                } else if moved {
                    v.setFrame(frame);
                    v.setNeedsDisplay(true);
                }
                v.set(look, act);
                let floor = v.floor();
                self.sync(v, floor.as_deref(), &mut node.children, &p.children);
            }
            (Native::Scroll(v, doc, shown), Kind::Scroll { show, end, .. }) => {
                if moved {
                    v.setFrame(frame);
                }
                let s = NSSize::new(p.content.w, p.content.h);
                if doc.frame().size != s {
                    doc.setFrameSize(s);
                }
                if fresh {
                    // Start below the toolbar.
                    let top = -v.contentInsets().top;
                    v.contentView().scrollToPoint(NSPoint::new(0.0, top));
                }
                self.sync(doc, None, &mut node.children, &p.children);
                if shown.show != *show {
                    if let Some(r) = p.show {
                        doc.scrollRectToVisible(ns(r.outset(6.0)));
                    }
                    shown.show = show.clone();
                }
                if shown.end != *end {
                    shown.end = *end;
                    let bottom = (p.content.h - p.frame.h).max(0.0);
                    v.contentView().scrollToPoint(NSPoint::new(0.0, bottom));
                    v.reflectScrolledClipView(&v.contentView());
                }
            }
            (Native::Label(v, was), Kind::Text(t)) => {
                let changed = was.as_ref() != Some(t);
                if changed {
                    if t.soft && was.as_ref().is_some_and(|w| w.string() != t.string()) {
                        cross_fade(v);
                    }
                    v.setSelectable(t.selectable);
                    v.setAllowsEditingTextAttributes(t.selectable);
                    v.setMaximumNumberOfLines(t.lines.unwrap_or(0) as isize);
                    v.setAttributedStringValue(&paint::attributed(t));
                }
                if moved || changed {
                    // A point more than measured, or rounding could cut it off.
                    let mut slack = 1.0;
                    if t.lines == Some(1) && p.frame.w < self.meter.text(t, None).w {
                        // It is shortened once more, so for the same room.
                        slack += p.el.room(p.frame.w) - p.frame.w;
                    }
                    let mut f = frame;
                    f.origin.x -= TEXT_PADDING
                        + match t.align {
                            Align::End => slack,
                            Align::Center => slack / 2.0,
                            _ => 0.0,
                        };
                    f.size.width += 2.0 * TEXT_PADDING + slack;
                    v.setFrame(f);
                }
                if changed {
                    if let Some(old) = was.replace(t.clone()) {
                        let rolls = old.rolls.zip(t.rolls).filter(|_| !reduce_motion());
                        if let Some((a, b)) = rolls.filter(|_| old.string() != t.string()) {
                            roll::roll(v, &old, t, b >= a);
                        }
                    }
                }
            }
            (Native::Glyph(v, was), Kind::Symbol(s)) => {
                let changed = was.as_ref() != Some(s);
                if changed {
                    v.set(s);
                    *was = Some(s.clone());
                }
                if moved || changed {
                    let mut f = frame;
                    if let Some(i) = v.image() {
                        let (all, core) = (i.size(), paint::symbol_core(&i));
                        f.origin.x -= core.x;
                        f.size.width += all.width - core.w;
                    }
                    v.setFrame(f);
                }
            }
            (Native::Plot(v), Kind::Canvas(c)) => {
                if moved {
                    v.setFrame(frame);
                }
                v.set(c);
            }
            (Native::Control(c), k) => {
                c.update(k);
                if moved {
                    c.place(frame);
                }
            }
            _ => {}
        }
    }

    pub fn scrolling(&self) -> bool {
        self.scroll.get().1.is_some_and(|t| t.elapsed() < REST)
    }

    /// Tooltips hide while the page moves and come back once it rests.
    pub fn scrolled(&self, y: f64) {
        if self.scroll.get().0 == y {
            return;
        }
        self.scroll.set((y, Some(Instant::now())));
        self.show_tip(None);
        if !self.settling.replace(true) {
            self.settle_later();
        }
    }

    fn settle_later(&self) {
        let me = self.me.clone();
        rt::after(REST.as_secs_f64(), move || {
            let Some(h) = me.upgrade() else { return };
            if h.scrolling() {
                return h.settle_later();
            }
            h.settling.set(false);
            let Some(w) = h.view.window() else { return };
            let p = w.mouseLocationOutsideOfEventStream();
            let hit = unsafe { h.view.superview() }
                .and_then(|v| h.view.hitTest(v.convertPoint_fromView(p, None)));
            if let Some(plot) = hit.and_then(|v| v.downcast::<Plot>().ok()) {
                plot.rest(p);
            }
        });
    }

    /// Shows `tip` above everything else, at a place in this view.
    pub fn show_tip(&self, tip: Option<(Point, El)>) {
        let mut shown = self.tip.borrow_mut();
        let Some((at, el)) = tip else {
            if let Some((v, _)) = shown.take() {
                v.removeFromSuperview();
            }
            return;
        };
        let m = &*self.meter;
        let s = size_of(&el, None, None, m);
        let room = self.view.bounds().size;
        let at = point(
            at.x.min(room.width - s.w - 8.0).max(8.0),
            at.y.min(room.height - s.h - 8.0).max(8.0),
        );
        let (v, nodes) = shown.get_or_insert_with(|| (Float::new(super::mtm()), vec![]));
        v.setFrame(ns(Rect {
            x: at.x.round(),
            y: at.y.round(),
            w: s.w,
            h: s.h,
        }));
        self.sync(v, None, nodes, &place(&el, s, m));
        if unsafe { v.superview() }.is_none() {
            self.view.addSubview(v);
        }
    }
}

/// Blends the next change of `v` in.
fn cross_fade(v: &NSView) {
    let Some(layer) = v.layer().filter(|_| !reduce_motion()) else {
        return;
    };
    let fade = CATransition::new();
    fade.setType(unsafe { kCATransitionFade });
    fade.setDuration(0.25);
    layer.addAnimation_forKey(&fade, Some(&NSString::from_str("words")));
}

/// How something new comes into view.
fn appear(v: &NSView, p: &Placed) {
    let Kind::Panel { look, .. } = &p.el.kind else {
        return;
    };
    if !look.fade || reduce_motion() {
        return;
    }
    v.setAlphaValue(0.0);
    let (v, opacity) = (v.retain(), look.opacity);
    rt::later(move || {
        let v = v.clone();
        animate(0.18, move || v.setAlphaValue(opacity));
    });
}

impl Native {
    fn view(&self) -> &NSView {
        match self {
            Native::Box(v) => v,
            Native::Scroll(v, _, _) => v,
            Native::Label(v, _) => v,
            Native::Glyph(v, _) => v,
            Native::Plot(v) => v,
            Native::Control(c) => c.view(),
        }
    }
}

impl Node {
    fn leave(&self) {
        match &self.native {
            Native::Box(v) => v.leave(),
            Native::Plot(v) => v.leave(),
            _ => {}
        }
        for c in &self.children {
            c.leave();
        }
    }

    fn remove(self) {
        self.leave();
        self.native.view().removeFromSuperview();
    }
}
