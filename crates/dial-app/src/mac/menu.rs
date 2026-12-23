//! Menus and controls that call closures.

use super::paint;
use crate::ui::el::{Action, MenuFn, MenuItem};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;
use std::rc::Rc;

type Handler = Rc<dyn Fn(&AnyObject)>;

define_class!(
    /// What a control or menu item sends its action to.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialTarget"]
    #[ivars = RefCell<Option<Handler>>]
    pub struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(fire:))]
        fn fire(&self, sender: &AnyObject) {
            // The action may replace itself while it runs.
            let f = self.ivars().borrow().clone();
            if let Some(f) = f {
                f(sender);
            }
        }
    }
);

impl Target {
    pub fn new(mtm: MainThreadMarker) -> Retained<Target> {
        let this = Target::alloc(mtm).set_ivars(RefCell::default());
        unsafe { msg_send![super(this), init] }
    }

    pub fn set(&self, f: impl Fn(&AnyObject) + 'static) {
        *self.ivars().borrow_mut() = Some(Rc::new(f));
    }

    pub fn wire(&self, c: &NSControl) {
        unsafe {
            c.setTarget(Some(self));
            c.setAction(Some(sel!(fire:)));
        }
    }
}

define_class!(
    /// Fills a menu when it is about to open.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialMenuFiller"]
    #[ivars = RefCell<Filling>]
    pub struct Filler;

    unsafe impl NSObjectProtocol for Filler {}

    unsafe impl NSMenuDelegate for Filler {
        #[unsafe(method(menuNeedsUpdate:))]
        fn needs_update(&self, menu: &NSMenu) {
            let (top, items) = {
                let f = self.ivars().borrow();
                (f.top, f.items.clone())
            };
            let keep = isize::from(top == Top::Title);
            while menu.numberOfItems() > keep {
                menu.removeItemAtIndex(keep);
            }
            if let Some(items) = items {
                fill(menu, items(), self.mtm());
            }
            if top == Top::Title && paint::since_26() {
                mark(menu);
            }
        }
    }
);

/// What comes before a menu's items.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Top {
    #[default]
    Nothing,
    /// The title of a pull-down button, which stays.
    Title,
}

#[derive(Default)]
pub struct Filling {
    top: Top,
    items: Option<MenuFn>,
}

impl Filler {
    pub fn new(top: Top, mtm: MainThreadMarker) -> Retained<Filler> {
        let this = Filler::alloc(mtm).set_ivars(RefCell::new(Filling { top, items: None }));
        unsafe { msg_send![super(this), init] }
    }

    pub fn set(&self, items: MenuFn) {
        self.ivars().borrow_mut().items = Some(items);
    }

    pub fn attach(&self, menu: &NSMenu) {
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
    }
}

/// Marks the titles as English, as SwiftUI does in the toolbar. macOS 26 makes
/// such a menu a bit wider.
fn mark(menu: &NSMenu) {
    let english = NSString::from_str("en");
    let marks = NSDictionary::from_slices(
        &[unsafe { NSLanguageIdentifierAttributeName }],
        &[&*english as &AnyObject],
    );
    for it in menu.itemArray().iter() {
        let title = it.title();
        if !title.is_empty() {
            let title = unsafe { NSAttributedString::new_with_attributes(&title, &marks) };
            it.setAttributedTitle(Some(&title));
        }
    }
}

fn entry(title: &str, action: Option<Action>, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let it = NSMenuItem::new(mtm);
    it.setTitle(&NSString::from_str(title));
    if let Some(action) = action {
        let target = Target::new(mtm);
        target.set(move |_| action());
        unsafe {
            it.setTarget(Some(&target));
            it.setAction(Some(sel!(fire:)));
            // Menu items don't keep their targets alive.
            it.setRepresentedObject(Some(&target));
        }
    }
    it
}

fn fill(menu: &NSMenu, items: Vec<MenuItem>, mtm: MainThreadMarker) {
    for it in items {
        let made = match it {
            MenuItem::Separator => NSMenuItem::separatorItem(mtm),
            MenuItem::Note(s) => {
                let made = entry(&s, None, mtm);
                made.setEnabled(false);
                made
            }
            MenuItem::Sub { title, items } => {
                let made = entry(&title, None, mtm);
                made.setSubmenu(Some(&build(items, mtm)));
                made
            }
            MenuItem::Item {
                title,
                checked,
                enabled,
                action,
            } => {
                let made = entry(&title, Some(action), mtm);
                made.setEnabled(enabled);
                if checked {
                    made.setState(NSControlStateValueOn);
                }
                made
            }
        };
        menu.addItem(&made);
    }
}

pub fn build(items: Vec<MenuItem>, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    fill(&menu, items, mtm);
    menu
}

/// Opens a menu below `view`.
pub fn drop_down(items: Vec<MenuItem>, view: &NSView) {
    // Where SwiftUI's menus open, in a popover and on a page.
    let popover = view.window().is_some_and(|w| !w.canBecomeMainWindow());
    let gap = match (popover, paint::since_26()) {
        (true, true) => 17.0,
        (true, false) => 19.0,
        (false, true) => 16.0,
        (false, false) => 17.0,
    };
    let below = view.bounds().size.height / 2.0 + gap;
    build(items, view.mtm()).popUpMenuPositioningItem_atLocation_inView(
        None,
        NSPoint::new(0.0, below),
        Some(view),
    );
}
