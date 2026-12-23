//! Native controls behind buttons, popups, switches and fields.

use super::menu::{Filler, Target, Top};
use super::paint;
use super::views::LinkButton;
use crate::rt;
use crate::ui::el::*;
use crate::ui::style::{size, Font, Size, Weight, BODY, BODY_STRONG, LINK, PRIMARY, SMALL, WHITE};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;
use std::rc::Rc;

pub enum Control {
    Button(Retained<NSButton>, Retained<Target>),
    Menu(Retained<NSPopUpButton>, Retained<Filler>),
    Popup(
        Retained<NSPopUpButton>,
        Retained<Target>,
        Vec<Option<String>>,
    ),
    Segments(Retained<NSSegmentedControl>, Retained<Target>),
    Switch(Retained<NSSwitch>, Retained<Target>),
    Field(Retained<NSTextField>, Retained<FieldDelegate>, u64),
    Day(Retained<NSDatePicker>, Retained<Target>),
    Spinner(Retained<NSProgressIndicator>),
}

fn text(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

fn set_size(c: &NSControl, small: bool) {
    let (size, font) = if small {
        (NSControlSize::Small, SMALL)
    } else {
        (NSControlSize::Regular, BODY)
    };
    c.setControlSize(size);
    c.setFont(Some(&paint::font(font)));
}

fn name(v: &NSView, label: &str) {
    v.setAccessibilityLabel(Some(&text(label)));
}

impl Control {
    pub fn new(k: &Kind, mtm: MainThreadMarker) -> Option<Control> {
        let target = || Target::new(mtm);
        Some(match k {
            Kind::Button(b) if b.menu.is_some() => {
                let v = NSPopUpButton::initWithFrame_pullsDown(
                    NSPopUpButton::alloc(mtm),
                    NSRect::ZERO,
                    true,
                );
                let filler = Filler::new(Top::Title, mtm);
                if let Some(m) = v.menu() {
                    filler.attach(&m);
                }
                Control::Menu(v, filler)
            }
            Kind::Button(b) => {
                let v = match b.look {
                    ButtonLook::Link => Retained::into_super(LinkButton::new(mtm)),
                    _ => NSButton::new(mtm),
                };
                v.setButtonType(NSButtonType::MomentaryPushIn);
                v.setBordered(b.look != ButtonLook::Link);
                let t = target();
                t.wire(&v);
                Control::Button(v, t)
            }
            Kind::Popup(p) => {
                let v = NSPopUpButton::initWithFrame_pullsDown(
                    NSPopUpButton::alloc(mtm),
                    NSRect::ZERO,
                    false,
                );
                v.setAutoenablesItems(false);
                // The form draws what a quiet one looks like.
                v.setTransparent(p.quiet);
                name(&v, p.label);
                let t = target();
                t.wire(&v);
                Control::Popup(v, t, vec![])
            }
            Kind::Segments(s) => {
                let v = NSSegmentedControl::new(mtm);
                v.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
                v.setSegmentDistribution(NSSegmentDistribution::FillEqually);
                name(&v, s.label);
                let t = target();
                t.wire(&v);
                Control::Segments(v, t)
            }
            Kind::Switch(_) => {
                let v = NSSwitch::new(mtm);
                v.setControlSize(NSControlSize::Mini);
                let t = target();
                t.wire(&v);
                Control::Switch(v, t)
            }
            Kind::Field(f) => {
                let v: Retained<NSTextField> = match (f.look, f.secret) {
                    (FieldLook::Search, _) => Retained::into_super(NSSearchField::new(mtm)),
                    (_, true) => Retained::into_super(Retained::into_super(SecretField::new(mtm))),
                    _ => Retained::into_super(TextField::new(mtm)),
                };
                set_size(&v, false);
                if f.look != FieldLook::Search {
                    v.setTextColor(Some(&NSColor::labelColor()));
                }
                if f.look == FieldLook::Row {
                    v.setBordered(false);
                    v.setBezeled(false);
                    v.setDrawsBackground(false);
                    v.setFocusRingType(NSFocusRingType::None);
                    v.setAlignment(NSTextAlignment::Right);
                } else if f.look == FieldLook::Rounded {
                    v.setBezeled(true);
                    v.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
                }
                if let Some(c) = v.cell() {
                    c.setScrollable(true);
                    c.setWraps(false);
                }
                let d = FieldDelegate::new(mtm);
                unsafe { v.setDelegate(Some(ProtocolObject::from_ref(&*d))) };
                Control::Field(v, d, 0)
            }
            Kind::DayPicker(d) => {
                let v = NSDatePicker::new(mtm);
                v.setDatePickerStyle(NSDatePickerStyle::TextFieldAndStepper);
                v.setDatePickerElements(NSDatePickerElementFlags::YearMonthDay);
                v.setTimeZone(Some(&NSTimeZone::timeZoneForSecondsFromGMT(0)));
                name(&v, d.label);
                let t = target();
                t.wire(&v);
                Control::Day(v, t)
            }
            Kind::Spinner { small } => {
                let v = NSProgressIndicator::new(mtm);
                v.setStyle(NSProgressIndicatorStyle::Spinning);
                v.setControlSize(if *small {
                    NSControlSize::Mini
                } else {
                    NSControlSize::Small
                });
                unsafe { v.startAnimation(None) };
                Control::Spinner(v)
            }
            _ => return None,
        })
    }

    pub fn view(&self) -> &NSView {
        match self {
            Control::Button(v, _) => v,
            Control::Menu(v, _) | Control::Popup(v, _, _) => v,
            Control::Segments(v, _) => v,
            Control::Switch(v, _) => v,
            Control::Field(v, _, _) => v,
            Control::Day(v, _) => v,
            Control::Spinner(v) => v,
        }
    }

    pub fn update(&mut self, k: &Kind) {
        match (self, k) {
            (Control::Button(v, t), Kind::Button(b)) => {
                set_size(v, b.small);
                let font = label_font(b);
                if b.look != ButtonLook::Link {
                    // A plain one doesn't grow with its words.
                    v.setBezelStyle(match b.small && font != SMALL {
                        true => NSBezelStyle::FlexiblePush,
                        false => NSBezelStyle::Push,
                    });
                }
                v.setFont(Some(&paint::font(font)));
                match b.look {
                    ButtonLook::Plain => v.setTitle(&text(&b.title)),
                    ButtonLook::Link => {
                        v.setAttributedTitle(&paint::styled(&b.title, font, LINK));
                    }
                    ButtonLook::Prominent => {
                        let tint = b.tint.map(paint::color);
                        v.setBezelColor(Some(&tint.unwrap_or_else(NSColor::controlAccentColor)));
                        if b.enabled {
                            // AppKit picks the ink, also for windows in the back.
                            v.setTitle(&text(&b.title));
                        } else {
                            let ink = WHITE.opacity(0.5);
                            v.setAttributedTitle(&paint::styled(&b.title, font, ink));
                        }
                    }
                }
                if let Some(s) = b.symbol {
                    let image = paint::symbol(s, font.size, Weight::Regular);
                    v.setImage(image.map(|i| paint::spaced(&i, 6.0)).as_deref());
                    v.setImagePosition(NSCellImagePosition::ImageLeading);
                }
                v.setEnabled(b.enabled);
                v.setKeyEquivalent(&text(match b.shortcut {
                    Shortcut::None => "",
                    Shortcut::Return => "\r",
                    Shortcut::Escape => "\u{1b}",
                }));
                let action = b.action.clone();
                t.set(move |_| action());
            }
            (Control::Menu(v, filler), Kind::Button(b)) => {
                set_size(v, b.small);
                if v.titleOfSelectedItem().map(|s| s.to_string()).as_deref() != Some(&b.title)
                    || v.numberOfItems() == 0
                {
                    v.removeAllItems();
                    v.addItemWithTitle(&text(&b.title));
                }
                v.setEnabled(b.enabled);
                if let Some(m) = &b.menu {
                    filler.set(m.clone());
                }
            }
            (Control::Popup(v, t, items), Kind::Popup(p)) => {
                set_size(v, p.small);
                if *items != p.items {
                    fill_popup(v, &p.items);
                    *items = p.items.clone();
                }
                v.selectItemAtIndex(p.selected.map_or(-1, |i| i as isize));
                v.setEnabled(p.enabled);
                let pick = p.pick.clone();
                let me = v.clone();
                t.set(move |_| {
                    if let Ok(i) = usize::try_from(me.indexOfSelectedItem()) {
                        pick(i);
                    }
                });
            }
            (Control::Segments(v, t), Kind::Segments(s)) => {
                set_size(v, s.small);
                if v.segmentCount() != s.items.len() as isize {
                    v.setSegmentCount(s.items.len() as isize);
                    for (i, title) in s.items.iter().enumerate() {
                        v.setLabel_forSegment(&text(title), i as isize);
                    }
                }
                v.setSelectedSegment(s.selected as isize);
                let pick = s.pick.clone();
                let me = v.clone();
                t.set(move |_| {
                    if let Ok(i) = usize::try_from(me.selectedSegment()) {
                        pick(i);
                    }
                });
            }
            (Control::Switch(v, t), Kind::Switch(s)) => {
                let state = if s.on {
                    NSControlStateValueOn
                } else {
                    NSControlStateValueOff
                };
                if v.state() != state {
                    v.setState(state);
                }
                name(v, &s.label);
                let flip = s.flip.clone();
                let me = v.clone();
                t.set(move |_| flip(me.state() == NSControlStateValueOn));
            }
            (Control::Field(v, d, focus), Kind::Field(f)) => {
                *d.ivars().borrow_mut() = Some(Typing {
                    change: f.change.clone(),
                    key: f.key.clone(),
                });
                // Rewriting what is being typed would move the cursor.
                if v.stringValue().to_string() != f.text {
                    v.setStringValue(&text(&f.text));
                }
                v.setPlaceholderString(Some(&text(&f.placeholder)));
                v.setEnabled(f.enabled);
                if f.focus != *focus {
                    *focus = f.focus;
                    let v = v.clone();
                    // It has no window until this drawing is done.
                    rt::later(move || {
                        if let Some(w) = v.window() {
                            w.makeFirstResponder(Some(&v));
                        }
                    });
                }
            }
            (Control::Day(v, t), Kind::DayPicker(d)) => {
                let date =
                    |day: i64| NSDate::dateWithTimeIntervalSince1970((day * 86400 + 43200) as f64);
                v.setMinDate(d.min.map(|m| date(m - 1)).as_deref());
                v.setDateValue(&date(d.day));
                let change = d.change.clone();
                let me = v.clone();
                t.set(move |_| {
                    let secs = me.dateValue().timeIntervalSince1970();
                    change((secs / 86400.0).floor() as i64);
                });
            }
            _ => {}
        }
    }
}

fn fill_popup(v: &NSPopUpButton, items: &[Option<String>]) {
    let mtm = v.mtm();
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    for it in items {
        let made = match it {
            None => NSMenuItem::separatorItem(mtm),
            Some(s) => {
                let made = NSMenuItem::new(mtm);
                made.setTitle(&text(s));
                made
            }
        };
        menu.addItem(&made);
    }
    v.setMenu(Some(&menu));
}

/// What a control's size depends on; `None` for things without one.
pub fn size_key(k: &Kind) -> Option<String> {
    Some(match k {
        Kind::Button(b) => format!(
            "b|{}|{:?}|{:?}|{}|{}|{}",
            b.title,
            b.symbol,
            b.look,
            b.small,
            b.heading,
            b.menu.is_some()
        ),
        Kind::Popup(p) if p.quiet => return None,
        Kind::Popup(p) => format!("p|{:?}|{}", p.items, p.small),
        Kind::Segments(s) => format!("s|{:?}|{}", s.items, s.small),
        Kind::Switch(_) => "w".into(),
        Kind::Field(f) => format!("f|{:?}|{}", f.look, f.secret),
        Kind::DayPicker(_) => "d".into(),
        Kind::Spinner { small } => format!("r|{small}"),
        _ => return None,
    })
}

pub fn natural_size(k: &Kind) -> Size {
    let Some(mut c) = Control::new(k, super::mtm()) else {
        return size(0.0, 0.0);
    };
    c.update(k);
    let s = c.view().intrinsicContentSize();
    let small = matches!(k, Kind::Spinner { small: true });
    match k {
        Kind::Field(_) => size(0.0, s.height),
        Kind::Spinner { .. } => {
            let d = s.width.max(s.height);
            let d = if d > 0.0 {
                d
            } else if small {
                10.0
            } else {
                16.0
            };
            size(d, d)
        }
        Kind::Switch(_) => SWITCH,
        Kind::Button(b) if b.look == ButtonLook::Link => {
            let words = paint::styled(&b.title, label_font(b), LINK).size().width;
            size((words * 2.0).ceil() / 2.0, s.height.max(0.0))
        }
        Kind::Button(b) if b.menu.is_none() => bordered(b),
        _ => size(s.width.max(0.0), s.height.max(0.0)),
    }
}

fn label_font(b: &Button) -> Font {
    if b.heading && !paint::since_26() {
        BODY_STRONG
    } else if b.small {
        SMALL
    } else {
        BODY
    }
}

/// SwiftUI's buttons are narrower than AppKit makes them.
fn bordered(b: &Button) -> Size {
    let font = label_font(b);
    let (around, height) = match (b.small, font == SMALL) {
        (true, true) => (6.0, 16.0),
        (true, false) => (6.0, 18.0),
        _ => (8.0, 20.0),
    };
    let words = paint::styled(&b.title, font, PRIMARY).size().width;
    let symbol = if b.symbol.is_some() { 19.0 } else { 0.0 };
    let w = symbol + (words * 2.0).ceil() / 2.0;
    size(w + 2.0 * around, height)
}

/// A mini switch reports the size of a regular one until it is in a window.
const SWITCH: Size = size(26.0, 15.0);

impl Control {
    /// Puts what the control shows at `r`, with its shadow around that.
    pub fn place(&self, r: NSRect) {
        let v = self.view();
        let around = match self {
            Control::Switch(..) => NSEdgeInsets {
                top: 0.0,
                left: 1.0,
                bottom: 1.0,
                right: 1.0,
            },
            // AppKit wants more room than the words take.
            Control::Button(b, _) if !b.isBordered() => NSEdgeInsets {
                left: 4.0,
                right: 4.0,
                ..b.alignmentRectInsets()
            },
            _ => v.alignmentRectInsets(),
        };
        // `frameForAlignmentRect:` takes the top for the bottom in here.
        v.setFrame(NSRect::new(
            NSPoint::new(r.origin.x - around.left, r.origin.y - around.top),
            NSSize::new(
                r.size.width + around.left + around.right,
                r.size.height + around.top + around.bottom,
            ),
        ));
    }
}

fn key_of(command: Sel) -> Option<FieldKey> {
    let keys = [
        (sel!(moveUp:), FieldKey::Up),
        (sel!(moveDown:), FieldKey::Down),
        (sel!(insertNewline:), FieldKey::Return),
        (sel!(cancelOperation:), FieldKey::Escape),
    ];
    keys.iter().find(|k| k.0 == command).map(|k| k.1)
}

pub struct Typing {
    change: Rc<dyn Fn(String)>,
    key: Rc<dyn Fn(FieldKey) -> bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialFieldDelegate"]
    #[ivars = RefCell<Option<Typing>>]
    pub struct FieldDelegate;

    unsafe impl NSObjectProtocol for FieldDelegate {}

    unsafe impl NSControlTextEditingDelegate for FieldDelegate {
        #[unsafe(method(controlTextDidChange:))]
        fn changed(&self, note: &NSNotification) {
            let change = self.ivars().borrow().as_ref().map(|t| t.change.clone());
            let field = note.object().and_then(|o| o.downcast::<NSTextField>().ok());
            if let (Some(change), Some(field)) = (change, field) {
                change(field.stringValue().to_string());
            }
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, _c: &NSControl, _t: &NSTextView, command: Sel) -> bool {
            let f = self.ivars().borrow().as_ref().map(|t| t.key.clone());
            f.zip(key_of(command)).is_some_and(|(f, k)| f(k))
        }
    }

    unsafe impl NSTextFieldDelegate for FieldDelegate {}
);

impl FieldDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<FieldDelegate> {
        let this = FieldDelegate::alloc(mtm).set_ivars(RefCell::default());
        unsafe { msg_send![super(this), init] }
    }
}

/// Fields whose text keeps its color while it is selected, as in SwiftUI.
macro_rules! field {
    ($name:ident, $kind:ty, $class:literal) => {
        define_class!(
            #[unsafe(super($kind))]
            #[thread_kind = MainThreadOnly]
            #[name = $class]
            struct $name;

            impl $name {
                #[unsafe(method(becomeFirstResponder))]
                fn focus(&self) -> bool {
                    let took: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
                    if let Some(e) = self.currentEditor() {
                        keep_ink(&e);
                    }
                    took
                }
            }
        );

        impl $name {
            fn new(mtm: MainThreadMarker) -> Retained<$name> {
                unsafe { msg_send![$name::alloc(mtm), init] }
            }
        }
    };
}

field!(TextField, NSTextField, "DialTextField");
field!(SecretField, NSSecureTextField, "DialSecretField");

fn keep_ink(editor: &NSText) {
    let (back, ink) = (
        NSColor::selectedTextBackgroundColor(),
        NSColor::labelColor(),
    );
    let names = unsafe {
        [
            NSBackgroundColorAttributeName,
            NSForegroundColorAttributeName,
        ]
    };
    let colors: [&AnyObject; 2] = [&back, &ink];
    if let Some(v) = editor.downcast_ref::<NSTextView>() {
        unsafe { v.setSelectedTextAttributes(&NSDictionary::from_slices(&names, &colors)) };
    }
}
