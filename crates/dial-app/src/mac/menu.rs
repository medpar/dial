//! Menus and controls that call closures.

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
            let (keep, items) = {
                let f = self.ivars().borrow();
                (f.keep, f.items.clone())
            };
            // The new ones come first: whatever enters an empty menu of a
            // toolbar button is taken for its title and hidden.
            let old = menu.numberOfItems() - keep;
            if let Some(items) = items {
                fill(menu, items(), self.mtm());
            }
            for _ in 0..old {
                menu.removeItemAtIndex(keep);
            }
            if keep < menu.numberOfItems() {
                if let Some(first) = menu.itemAtIndex(keep) {
                    first.setHidden(false);
                }
            }
        }
    }
);

#[derive(Default)]
pub struct Filling {
    /// Items at the top that stay, such as a pull-down's title.
    keep: isize,
    items: Option<MenuFn>,
}

impl Filler {
    pub fn new(keep: isize, mtm: MainThreadMarker) -> Retained<Filler> {
        let this = Filler::alloc(mtm).set_ivars(RefCell::new(Filling { keep, items: None }));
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

pub fn fill(menu: &NSMenu, items: Vec<MenuItem>, mtm: MainThreadMarker) {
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
    let below = view.bounds().size.height / 2.0 + 17.0;
    build(items, view.mtm()).popUpMenuPositioningItem_atLocation_inView(
        None,
        NSPoint::new(0.0, below),
        Some(view),
    );
}
