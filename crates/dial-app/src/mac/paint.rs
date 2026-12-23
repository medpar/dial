//! The app's colors, type and symbols as AppKit objects.

use crate::ui::el::{self, Align, Text, Truncate};
use crate::ui::style::*;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::Message;
use objc2_app_kit::*;
use objc2_core_foundation::CFAttributedString;
use objc2_core_text::{CTLine, CTLineTruncationType};
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::Rc;

type FontKey = (u64, Weight, Design, bool);
type SymbolKey = (String, u64, Weight);

thread_local! {
    static COLORS: RefCell<HashMap<(Base, u64), Retained<NSColor>>> = RefCell::default();
    static FONTS: RefCell<HashMap<FontKey, Retained<NSFont>>> = RefCell::default();
    static SYMBOLS: RefCell<HashMap<SymbolKey, Option<Retained<NSImage>>>> = RefCell::default();
}

pub fn color(c: Color) -> Retained<NSColor> {
    COLORS.with(|m| {
        let mut m = m.borrow_mut();
        let key = (c.base, c.alpha.to_bits());
        m.entry(key).or_insert_with(|| make_color(c)).clone()
    })
}

fn make_color(c: Color) -> Retained<NSColor> {
    let named = match c.base {
        Base::Primary | Base::Menu => NSColor::labelColor(),
        Base::Secondary | Base::SecondaryMix => NSColor::secondaryLabelColor(),
        Base::Tertiary | Base::TertiaryMix => NSColor::tertiaryLabelColor(),
        Base::Accent => NSColor::controlAccentColor(),
        Base::Link => NSColor::linkColor(),
        Base::TextBackground => NSColor::textBackgroundColor(),
        Base::WindowBackground => NSColor::windowBackgroundColor(),
        Base::Orange | Base::Caution => NSColor::systemOrangeColor(),
        Base::Red | Base::Limit => NSColor::systemRedColor(),
        Base::Yellow => NSColor::systemYellowColor(),
        Base::Green => NSColor::systemGreenColor(),
        Base::Teal => NSColor::systemTealColor(),
        Base::Blue => NSColor::systemBlueColor(),
        Base::Purple => NSColor::systemPurpleColor(),
        Base::Pink => NSColor::systemPinkColor(),
        Base::Pair(light, dark) => {
            return dynamic(move |a| {
                let v = if is_dark(a) { dark } else { light };
                hex(v, c.alpha)
            });
        }
    };
    // Only these blend with what is behind a blurred window.
    if matches!(c.base, Base::Secondary | Base::Tertiary) && c.alpha == 1.0 {
        return named;
    }
    // On such windows AppKit brightens its colors, SwiftUI has its own idea
    // of them, and some must look the same everywhere.
    dynamic(move |a| {
        let dark = is_dark(a);
        let fixed = match c.base {
            Base::Caution | Base::Limit | Base::Secondary | Base::Tertiary => true,
            Base::Primary => c.alpha < 1.0 && !dark,
            _ => false,
        };
        let mixed = match c.base {
            Base::SecondaryMix => Some(if dark { 0xffff_ffa5 } else { 0x0000_0087 }),
            Base::TertiaryMix => Some(if dark { 0xffff_ff56 } else { 0x0000_0045 }),
            Base::Menu if dark => Some(0xffff_ffff),
            b => blurred(b).map(|(l, d)| if dark { d } else { l } << 8 | 0xff),
        };
        if let Some(v) = mixed.filter(|_| is_blurred(a)) {
            return hex(v, c.alpha);
        }
        let plain = fixed.then(|| plain(a)).flatten();
        faded(plain.as_deref().unwrap_or(a), &named, c.alpha)
    })
}

/// SwiftUI's own colors on a blurred window, light and dark.
fn blurred(b: Base) -> Option<(u32, u32)> {
    if !since_26() {
        let c = match b {
            Base::Orange => 0xff9500,
            Base::Red => 0xff3b30,
            Base::Blue => 0x007aff,
            Base::Yellow => 0xffcc00,
            Base::Green => 0x28cd41,
            Base::Teal => 0x59adc4,
            Base::Purple => 0xaf52de,
            Base::Pink => 0xff2d55,
            _ => return None,
        };
        return Some((c, c));
    }
    Some(match b {
        Base::Orange => (0xf58625, 0xff9e33),
        Base::Red => (0xf52f32, 0xff4747),
        Base::Blue => (0x0078f0, 0x0a99ff),
        Base::Yellow => (0xf5c200, 0xffe014),
        Base::Green => (0x26bf4d, 0x3bdb63),
        Base::Teal => (0x00b3bf, 0x2dd7e0),
        Base::Purple => (0xb72bc9, 0xe647fc),
        Base::Pink => (0xf5234b, 0xff4169),
        _ => return None,
    })
}

fn hex(v: u32, alpha: f64) -> Retained<NSColor> {
    let part = |shift: u32| (v >> shift & 0xff) as f64 / 255.0;
    srgb(part(24), part(16), part(8), part(0) * alpha)
}

fn srgb(r: f64, g: f64, b: f64, a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a)
}

fn is_dark(a: &NSAppearance) -> bool {
    let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let best = a.bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[light, dark]));
    best.is_some_and(|n| *n == *dark)
}

fn is_blurred(a: &NSAppearance) -> bool {
    a.name().to_string().contains("Vibrant")
}

/// The appearance without what blurred backgrounds change about it.
fn plain(a: &NSAppearance) -> Option<Retained<NSAppearance>> {
    let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    NSAppearance::appearanceNamed(if is_dark(a) { dark } else { light })
}

/// `c` as it looks under `a`, with its opacity scaled.
fn faded(a: &NSAppearance, c: &NSColor, alpha: f64) -> Retained<NSColor> {
    let seen: Cell<Option<Retained<NSColor>>> = Cell::new(None);
    a.performAsCurrentDrawingAppearance(&block2::StackBlock::new(|| {
        seen.set(c.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()));
    }));
    match seen.take() {
        Some(c) => c.colorWithAlphaComponent(c.alphaComponent() * alpha),
        None => c.colorWithAlphaComponent(alpha),
    }
}

fn dynamic(f: impl Fn(&NSAppearance) -> Retained<NSColor> + 'static) -> Retained<NSColor> {
    let block = RcBlock::new(move |a: NonNull<NSAppearance>| {
        let c = Retained::autorelease_ptr(f(unsafe { a.as_ref() }));
        NonNull::new(c).expect("a color")
    });
    unsafe { NSColor::colorWithName_dynamicProvider(None, &block) }
}

fn weight(w: Weight) -> NSFontWeight {
    unsafe {
        match w {
            Weight::Regular => NSFontWeightRegular,
            Weight::Medium => NSFontWeightMedium,
            Weight::Semibold => NSFontWeightSemibold,
            Weight::Bold => NSFontWeightBold,
        }
    }
}

pub fn font(f: Font) -> Retained<NSFont> {
    FONTS.with(|m| {
        let mut m = m.borrow_mut();
        let key = (f.size.to_bits(), f.weight, f.design, f.digits);
        m.entry(key).or_insert_with(|| make_font(f)).clone()
    })
}

fn make_font(f: Font) -> Retained<NSFont> {
    let w = weight(f.weight);
    let plain = if f.digits {
        NSFont::monospacedDigitSystemFontOfSize_weight(f.size, w)
    } else {
        NSFont::systemFontOfSize_weight(f.size, w)
    };
    match f.design {
        Design::Default => plain,
        Design::Mono => NSFont::monospacedSystemFontOfSize_weight(f.size, w),
        Design::Rounded => {
            let round = unsafe { NSFontDescriptorSystemDesignRounded };
            let design = plain.fontDescriptor().fontDescriptorWithDesign(round);
            design
                .and_then(|d| NSFont::fontWithDescriptor_size(&d, f.size))
                .unwrap_or(plain)
        }
    }
}

pub fn symbol(name: &str, size: f64, w: Weight) -> Option<Retained<NSImage>> {
    SYMBOLS.with(|m| {
        let mut m = m.borrow_mut();
        let key = (name.to_string(), size.to_bits(), w);
        m.entry(key)
            .or_insert_with(|| {
                let style =
                    NSImageSymbolConfiguration::configurationWithPointSize_weight(size, weight(w));
                NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &NSString::from_str(name),
                    None,
                )?
                .imageWithSymbolConfiguration(&style)
            })
            .clone()
    })
}

/// The same with room on its right, for buttons that keep their title close.
pub fn spaced(image: &NSImage, room: f64) -> Retained<NSImage> {
    let (s, inner) = (image.size(), image.retain());
    let block = RcBlock::new(move |_: NSRect| {
        inner.drawInRect(NSRect::new(NSPoint::ZERO, s));
        true.into()
    });
    let size = NSSize::new(s.width + room, s.height);
    let out = NSImage::imageWithSize_flipped_drawingHandler(size, false, &block);
    out.setTemplate(true);
    out
}

/// The part of a symbol that counts for layout, inside its image. Badges
/// stick out at the sides.
pub fn symbol_core(i: &NSImage) -> Rect {
    let r = i.alignmentRect();
    rect(r.origin.x, 0.0, r.size.width, i.size().height)
}

type Attributes = Retained<NSDictionary<NSAttributedStringKey, AnyObject>>;

pub fn attributes(f: Font, c: Color, more: &[(&NSAttributedStringKey, &AnyObject)]) -> Attributes {
    let (font, color) = (font(f), color(c));
    let mut keys = unsafe { vec![NSFontAttributeName, NSForegroundColorAttributeName] };
    let mut values: Vec<&AnyObject> = vec![&font, &color];
    for (k, v) in more {
        keys.push(k);
        values.push(v);
    }
    NSDictionary::from_slices(&keys, &values)
}

pub fn styled(s: &str, f: Font, c: Color) -> Retained<NSAttributedString> {
    let attrs = attributes(f, c, &[]);
    unsafe { NSAttributedString::new_with_attributes(&NSString::from_str(s), &attrs) }
}

pub fn attributed(t: &Text) -> Retained<NSAttributedString> {
    let style = NSMutableParagraphStyle::new();
    style.setAlignment(match t.align {
        Align::Center => NSTextAlignment::Center,
        Align::End => NSTextAlignment::Right,
        _ => NSTextAlignment::Natural,
    });
    style.setLineBreakMode(match (t.lines, t.truncate) {
        (Some(1), Truncate::Middle) => NSLineBreakMode::ByTruncatingMiddle,
        (Some(1), Truncate::Tail) => NSLineBreakMode::ByTruncatingTail,
        _ => NSLineBreakMode::ByWordWrapping,
    });
    let kern = NSNumber::new_f64(t.tracking);
    let mut more: Vec<(&NSAttributedStringKey, &AnyObject)> =
        vec![(unsafe { NSParagraphStyleAttributeName }, &style)];
    if t.tracking != 0.0 {
        more.push((unsafe { NSKernAttributeName }, &kern));
    }
    let out = NSMutableAttributedString::new();
    let mixed = t.spans.iter().any(|s| s.color != t.spans[0].color);
    for s in &t.spans {
        let color = if mixed { s.color.mix() } else { s.color };
        let attrs = attributes(s.font, color, &more);
        let run = unsafe {
            NSAttributedString::new_with_attributes(&NSString::from_str(&s.text), &attrs)
        };
        out.appendAttributedString(&run);
    }
    Retained::into_super(out)
}

fn path(s: &Shape) -> Retained<NSBezierPath> {
    let ns = |r: &Rect| NSRect::new(NSPoint::new(r.x, r.y), NSSize::new(r.w, r.h));
    let at = |p: &Point| NSPoint::new(p.x, p.y);
    match s {
        Shape::Rect(r) => NSBezierPath::bezierPathWithRect(ns(r)),
        Shape::Round(r, c) => {
            let c = c.min(r.w / 2.0).min(r.h / 2.0);
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(ns(r), c, c)
        }
        Shape::Bar(r, c) => {
            let c = c.min(r.w / 2.0).min(r.h);
            let p = NSBezierPath::bezierPath();
            let (left, right) = (r.x, r.max_x());
            p.moveToPoint(NSPoint::new(left, r.max_y()));
            let corner = |x: f64| NSPoint::new(x, r.y);
            p.appendBezierPathWithArcFromPoint_toPoint_radius(corner(left), corner(right), c);
            let base = NSPoint::new(right, r.max_y());
            p.appendBezierPathWithArcFromPoint_toPoint_radius(corner(right), base, c);
            p.lineToPoint(base);
            p.closePath();
            p
        }
        Shape::Line(points) | Shape::Area(points) => {
            let p = NSBezierPath::bezierPath();
            for (i, v) in points.iter().enumerate() {
                if i == 0 {
                    p.moveToPoint(at(v));
                } else {
                    p.lineToPoint(at(v));
                }
            }
            if matches!(s, Shape::Area(_)) && !points.is_empty() {
                p.closePath();
            }
            p
        }
    }
}

/// Draws into the current view, which must be flipped.
pub fn draw(ops: &[Op]) {
    for op in ops {
        match op {
            Op::Fill(s, c) => {
                color(*c).setFill();
                path(s).fill();
            }
            Op::Stroke(s, c, width) => {
                color(*c).setStroke();
                let p = path(s);
                p.setLineWidth(*width);
                p.setLineJoinStyle(NSLineJoinStyle::Round);
                p.setLineCapStyle(NSLineCapStyle::Round);
                p.stroke();
            }
            Op::Text(s, f, c, at, anchor) => {
                let s = styled(s, *f, *c);
                let size = s.size();
                let (dx, dy) = match anchor {
                    Anchor::TopLeading => (0.0, 0.0),
                    Anchor::Top => (size.width / 2.0, 0.0),
                    Anchor::Leading => (0.0, size.height / 2.0),
                    Anchor::Trailing => (size.width, size.height / 2.0),
                };
                s.drawAtPoint(NSPoint::new(at.x - dx, at.y - dy));
            }
        }
    }
}

pub use crate::sys::since_26;

/// Sizes shared by every screen; text is measured once per wording and width.
pub struct Meter {
    field: Retained<NSTextField>,
    known: RefCell<HashMap<u64, Size>>,
    pub scale: Cell<f64>,
}

/// NSTextField keeps this much air on both sides of its text.
pub const TEXT_PADDING: f64 = 2.0;

impl Meter {
    pub fn shared() -> Rc<Meter> {
        thread_local! {
            static METER: Rc<Meter> = Rc::new(Meter {
                field: super::views::plain_label(super::mtm()),
                known: RefCell::default(),
                scale: Cell::new(2.0),
            });
        }
        METER.with(Rc::clone)
    }

    fn once(&self, key: u64, f: impl FnOnce() -> Size) -> Size {
        if let Some(s) = self.known.borrow().get(&key) {
            return *s;
        }
        let s = f();
        let mut known = self.known.borrow_mut();
        // Years of changing numbers must not pile up.
        if known.len() > 6000 {
            known.clear();
        }
        known.insert(key, s);
        s
    }

    fn cell_size(&self, t: &Text, width: f64) -> Size {
        self.field.setAttributedStringValue(&attributed(t));
        let room = NSRect::new(NSPoint::ZERO, NSSize::new(width + 2.0 * TEXT_PADDING, 1e5));
        let s = self
            .field
            .cell()
            .map_or(NSSize::ZERO, |c| c.cellSizeForBounds(room));
        let mut w = s.width - 2.0 * TEXT_PADDING;
        // Cells only know whole points.
        let exact = self.field.attributedStringValue().size().width;
        if (w - exact).abs() < 1.5 {
            w = exact;
        }
        size(self.whole(w.max(0.0)), s.height)
    }

    /// The width a line has left once it is shortened to fit.
    fn cut_width(&self, t: &Text, width: f64) -> f64 {
        let line = |s: &NSAttributedString| {
            // The same object to both frameworks.
            let s = unsafe { &*(s as *const NSAttributedString).cast::<CFAttributedString>() };
            unsafe { CTLine::with_attributed_string(s) }
        };
        let end = t.spans.last().map_or(BODY, |s| s.font);
        let kind = match t.truncate {
            Truncate::Middle => CTLineTruncationType::Middle,
            Truncate::Tail => CTLineTruncationType::End,
        };
        let (whole, dots) = (line(&attributed(t)), line(&styled("…", end, PRIMARY)));
        let none = std::ptr::null_mut();
        unsafe { whole.truncated_line(width, kind, Some(&dots)) }.map_or(width, |l| {
            self.whole(unsafe { l.typographic_bounds(none, none, none) })
        })
    }

    /// Up to the next device pixel, as SwiftUI does it.
    fn whole(&self, w: f64) -> f64 {
        let scale = crate::ui::layout::Measure::scale(self);
        (w * scale - 0.01).ceil() / scale
    }

    fn metrics(&self, f: Font) -> Size {
        let key = hash(&("line", f.size.to_bits(), f.weight, f.design, f.digits));
        self.once(key, || {
            let t = Text {
                spans: vec![el::Span {
                    text: "Xg".into(),
                    font: f,
                    color: PRIMARY,
                }],
                lines: Some(1),
                truncate: Truncate::Tail,
                align: Align::Start,
                selectable: false,
                tracking: 0.0,
                soft: false,
            };
            let s = self.cell_size(&t, 1e5);
            self.field.setFrameSize(NSSize::new(200.0, s.h));
            // Width slot: where the baseline is.
            size(self.field.firstBaselineOffsetFromTop(), s.h)
        })
    }
}

pub fn hash(v: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::hash::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

impl crate::ui::layout::Measure for Meter {
    fn text(&self, t: &Text, width: Option<f64>) -> Size {
        let words: Vec<_> = t
            .spans
            .iter()
            .map(|s| {
                let f = s.font;
                (&s.text, f.size.to_bits(), f.weight, f.design, f.digits)
            })
            .collect();
        let key = hash(&(&words, t.tracking.to_bits(), t.lines));
        let natural = self.once(key, || self.cell_size(t, 1e5));
        let Some(w) = width.filter(|w| *w < natural.w) else {
            return natural;
        };
        let line = self.line_height(t.font());
        if t.lines == Some(1) {
            let cut = hash(&(key, w.to_bits(), t.truncate == Truncate::Middle));
            return self.once(cut, || size(self.cut_width(t, w).min(w), natural.h));
        }
        let s = self.once(hash(&(key, w.to_bits())), || self.cell_size(t, w));
        let most = t.lines.map_or(f64::INFINITY, |n| n as f64 * line);
        size(s.w.min(w), s.h.min(most))
    }

    fn line_height(&self, f: Font) -> f64 {
        self.metrics(f).h
    }

    fn ascent(&self, f: Font) -> f64 {
        self.metrics(f).w
    }

    fn symbol(&self, s: &el::Symbol) -> Size {
        symbol(&s.name, s.size, s.weight).map_or(size(s.size, s.size), |i| {
            let r = symbol_core(&i);
            size(r.w, r.h)
        })
    }

    fn control(&self, k: &el::Kind) -> Size {
        let Some(key) = super::controls::size_key(k) else {
            return size(0.0, 0.0);
        };
        self.once(hash(&("control", key)), || super::controls::natural_size(k))
    }

    fn switch_drop(&self) -> f64 {
        if since_26() {
            0.5
        } else {
            1.5
        }
    }

    fn page_width(&self) -> f64 {
        if since_26() {
            744.0
        } else {
            640.0
        }
    }

    fn scale(&self) -> f64 {
        self.scale.get()
    }
}
