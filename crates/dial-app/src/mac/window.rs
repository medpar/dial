//! The Dial window: a split view with a toolbar, sheets and a toast.

use super::host::{animate, Host, Sizing};
use super::menu::{Filler, Target, Top};
use super::sidebar::Sidebar;
use crate::store::Store;
use crate::ui::screen::Screen;
use crate::ui::window::{Toast, Window};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct MainWindow {
    pub window: Retained<NSWindow>,
    pub ui: Rc<Window>,
    detail: Rc<Host>,
    toast: Rc<Host>,
    sidebar: Sidebar,
    toolbar: Retained<Tools>,
    sheet: RefCell<Option<Sheet>>,
    /// A sheet is on its way out; the next one waits for it.
    open: Cell<bool>,
}

struct Sheet {
    host: Rc<Host>,
    window: Retained<NSWindow>,
}

fn controller(view: &NSView, mtm: MainThreadMarker) -> Retained<NSViewController> {
    let c = NSViewController::new(mtm);
    c.setView(view);
    c
}

pub fn new_window(
    size: NSSize,
    style: NSWindowStyleMask,
    mtm: MainThreadMarker,
) -> Retained<NSWindow> {
    let w = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::ZERO, size),
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { w.setReleasedWhenClosed(false) };
    w
}

impl MainWindow {
    pub fn new(
        store: &Rc<Store>,
        delegate: &ProtocolObject<dyn NSWindowDelegate>,
    ) -> Rc<MainWindow> {
        let mtm = super::mtm();
        let ui = Window::new(store);
        let detail = Host::new(ui.clone(), Sizing::Fill, false);
        let sidebar = Sidebar::new(&ui, mtm);

        let split = NSSplitViewController::new(mtm);
        let side = NSSplitViewItem::sidebarWithViewController(&controller(&sidebar.view, mtm));
        side.setMinimumThickness(210.0);
        side.setMaximumThickness(300.0);
        let main = NSSplitViewItem::splitViewItemWithViewController(&controller(&detail.view, mtm));
        main.setMinimumThickness(460.0);
        main.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::Line);
        split.addSplitViewItem(&side);
        split.addSplitViewItem(&main);

        let size = NSSize::new(900.0, 620.0);
        let window = new_window(
            size,
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable
                | NSWindowStyleMask::FullSizeContentView,
            mtm,
        );
        window.setTitle(&NSString::from_str("Dial"));
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setToolbarStyle(NSWindowToolbarStyle::Unified);
        let toolbar = Tools::new(&ui, mtm);
        let bar = toolbar.toolbar(mtm);
        window.setToolbar(Some(&bar));
        window.setMinSize(NSSize::new(720.0, 480.0));
        window.setContentViewController(Some(&split));
        window.setContentSize(size);
        split.splitView().setPosition_ofDividerAtIndex(230.0, 0);
        toolbar.follow_sidebar(&split.splitView(), &side);
        window.setDelegate(Some(delegate));
        window.center();
        window.setFrameAutosaveName(&NSString::from_str("DialWindowV2"));

        let me = Rc::new_cyclic(|me: &Weak<MainWindow>| {
            let place = me.clone();
            let toast = Host::new(
                Toast::new(store),
                Sizing::Fit(
                    Toast::WIDTH,
                    Box::new(move |s| {
                        if let Some(w) = place.upgrade() {
                            w.place_toast(NSSize::new(s.w, s.h));
                        }
                    }),
                ),
                false,
            );
            MainWindow {
                window,
                ui,
                detail,
                toast,
                sidebar,
                toolbar,
                sheet: RefCell::default(),
                open: Cell::new(true),
            }
        });
        if let Some(root) = me.window.contentView() {
            root.addSubview(&me.toast.view);
        }
        me.toast.view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin
                | NSAutoresizingMaskOptions::ViewMaxXMargin
                | if root_flipped(&me.toast.view) {
                    NSAutoresizingMaskOptions::ViewMinYMargin
                } else {
                    NSAutoresizingMaskOptions::ViewMaxYMargin
                },
        );
        let weak = Rc::downgrade(&me);
        me.detail.after_drawing(move || {
            if let Some(w) = weak.upgrade() {
                w.settle();
            }
        });
        me.settle();
        me.sidebar.focus(&me.window);
        me.redraw();
        me
    }

    /// The store changed.
    pub fn redraw(&self) {
        self.detail.mark();
        self.toast.mark();
        if let Some(s) = self.sheet.borrow().as_ref() {
            s.host.mark();
        }
    }

    /// Brings everything around the page in line with it.
    fn settle(self: &Rc<Self>) {
        if !self.open.get() {
            return;
        }
        self.ui.settle(true);
        self.sidebar.show(self.ui.sidebar(), self.ui.section());
        self.toolbar.loading(self.ui.store.state().loading);
        self.show_sheet();
    }

    fn place_toast(&self, s: NSSize) {
        let v = &self.toast.view;
        let Some(root) = (unsafe { v.superview() }) else {
            return;
        };
        let room = root.bounds().size;
        let y = if root.isFlipped() {
            room.height - Toast::BOTTOM - s.height
        } else {
            Toast::BOTTOM
        };
        let x = ((room.width - s.width) / 2.0).round();
        let frame = NSRect::new(NSPoint::new(x, y), s);
        // Comes up from the bottom edge.
        if v.frame().size.width == 0.0 && s.width > 0.0 {
            let mut below = frame;
            below.origin.y += if root.isFlipped() { 24.0 } else { -24.0 };
            v.setFrame(below);
            let v = v.clone();
            animate(0.18, move || v.setFrame(frame));
        } else {
            v.setFrame(frame);
        }
    }

    fn show_sheet(self: &Rc<Self>) {
        let want = self.ui.sheet();
        let is = |a: &Rc<dyn Screen>, b: &Rc<dyn Screen>| {
            std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b))
        };
        let current = self.sheet.borrow().as_ref().map(|s| s.host.screen.clone());
        match (&current, &want) {
            (None, None) => return,
            (Some(a), Some(b)) if is(a, b) => return,
            _ => {}
        }
        if let Some(old) = self.sheet.take() {
            self.window.endSheet(&old.window);
            old.window.orderOut(None);
        }
        let Some(screen) = want else { return };
        let mtm = super::mtm();
        let window = new_window(NSSize::new(10.0, 10.0), NSWindowStyleMask::Titled, mtm);
        let resize = window.clone();
        let host = Host::new(
            screen,
            Sizing::Fit(
                600.0,
                Box::new(move |s| fit(&resize, NSSize::new(s.w, s.h))),
            ),
            false,
        );
        window.setContentViewController(Some(&controller(&host.view, mtm)));
        window.setAutorecalculatesKeyViewLoop(true);
        host.draw();
        self.window.beginSheet_completionHandler(&window, None);
        *self.sheet.borrow_mut() = Some(Sheet { host, window });
    }

    /// Another window came to the front, or this one did.
    pub fn key_changed(&self) {
        self.sidebar.retint();
    }

    pub fn show(&self) {
        super::come_forward();
        self.window.makeKeyAndOrderFront(None);
    }

    /// Lets go of the views and stops what only the window needs.
    pub fn close(&self) {
        self.open.set(false);
        if let Some(s) = self.sheet.take() {
            self.window.endSheet(&s.window);
        }
        self.ui.settle(false);
        self.window.setDelegate(None);
        self.window.setContentViewController(None);
    }
}

fn root_flipped(v: &NSView) -> bool {
    unsafe { v.superview() }.is_some_and(|r| r.isFlipped())
}

/// Gives a window's content this size and keeps its top edge where it is.
pub fn fit(w: &NSWindow, s: NSSize) {
    let now = w.frame();
    let mut to = w.frameRectForContentRect(NSRect::new(NSPoint::ZERO, s));
    if to.size == now.size {
        return;
    }
    to.origin.x = now.origin.x + (now.size.width - to.size.width) / 2.0;
    to.origin.y = now.origin.y + now.size.height - to.size.height;
    w.setFrame_display_animate(to, true, w.isVisible() && !super::host::reduce_motion());
}

// The toolbar

const SIDEBAR: &str = "sidebar";
const REFRESH: &str = "refresh";
const ADD: &str = "add";

pub struct ToolState {
    toggle: Retained<NSButton>,
    refresh: Retained<NSButton>,
    items: [(&'static str, Retained<NSToolbarItem>); 3],
    side: RefCell<Option<Retained<NSSplitViewItem>>>,
    _keep: (Retained<Target>, Retained<Filler>),
}

define_class!(
    /// Holds a button of the toolbar. In a box AppKit doesn't disable it below
    /// a sheet, which would dim it twice.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialToolBox"]
    struct ToolBox;

    impl ToolBox {
        #[unsafe(method(viewDidMoveToWindow))]
        fn moved(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidMoveToWindow];
            }
            self.flatten();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn changed(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidChangeEffectiveAppearance];
            }
            self.flatten();
        }
    }
);

impl ToolBox {
    /// Keeps the symbol from blending with the sidebar and the title bar.
    fn flatten(&self) {
        let (plain, strong) = unsafe {
            (
                [NSAppearanceNameAqua, NSAppearanceNameDarkAqua],
                [
                    NSAppearanceNameAccessibilityHighContrastAqua,
                    NSAppearanceNameAccessibilityHighContrastDarkAqua,
                ],
            )
        };
        let names = NSArray::from_slice(&[plain, strong].concat());
        let best = self
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&names)
            .filter(|n| plain.contains(&&**n))
            .and_then(|n| NSAppearance::appearanceNamed(&n));
        for v in self.subviews().iter() {
            v.setAppearance(best.as_deref());
            // With one of its own it forgets how large the toolbar made it.
            if let Some(b) = v.downcast_ref::<NSControl>() {
                b.setControlSize(NSControlSize::Large);
            }
        }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialToolbar"]
    #[ivars = ToolState]
    struct Tools;

    unsafe impl NSObjectProtocol for Tools {}

    impl Tools {
        #[unsafe(method(sidebarMoved:))]
        fn sidebar_moved(&self, _n: &NSNotification) {
            self.explain_sidebar();
        }
    }

    unsafe impl NSToolbarDelegate for Tools {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn item(
            &self,
            _t: &NSToolbar,
            id: &NSToolbarItemIdentifier,
            _inserted: bool,
        ) -> Option<Retained<NSToolbarItem>> {
            let id = id.to_string();
            let all = &self.ivars().items;
            all.iter().find(|i| i.0 == id).map(|i| i.1.clone())
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn defaults(&self, _t: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            items()
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed(&self, _t: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            items()
        }
    }
);

fn items() -> Retained<NSArray<NSToolbarItemIdentifier>> {
    let own = [SIDEBAR, REFRESH, ADD].map(NSString::from_str);
    unsafe {
        NSArray::from_slice(&[
            &*own[0],
            NSToolbarSidebarTrackingSeparatorItemIdentifier,
            &own[1],
            &own[2],
        ])
    }
}

/// A symbol to put on a button of the toolbar.
fn dress(b: &NSButton, name: &str, label: &str) -> Option<Retained<NSImage>> {
    let s = NSString::from_str;
    b.setBezelStyle(NSBezelStyle::Toolbar);
    b.setImagePosition(NSCellImagePosition::ImageOnly);
    b.setAccessibilityLabel(Some(&s(label)));
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&s(name), Some(&s(label)))
}

fn tool_item(
    id: &str,
    label: &str,
    b: &NSButton,
    width: f64,
    frame: NSRect,
    mtm: MainThreadMarker,
) -> Retained<NSToolbarItem> {
    let v: Retained<ToolBox> = unsafe { msg_send![ToolBox::alloc(mtm), init] };
    v.setFrameSize(NSSize::new(width, 28.0));
    let sides = [
        v.widthAnchor().constraintEqualToConstant(width),
        v.heightAnchor().constraintEqualToConstant(28.0),
    ];
    sides.iter().for_each(|c| c.setActive(true));
    b.setFrame(frame);
    v.addSubview(b);
    let id = NSString::from_str(id);
    let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), &id);
    item.setLabel(&NSString::from_str(label));
    item.setView(Some(&v));
    item
}

impl Tools {
    fn new(ui: &Rc<Window>, mtm: MainThreadMarker) -> Retained<Tools> {
        let s = NSString::from_str;
        let button = || {
            let b = NSButton::new(mtm);
            b.setButtonType(NSButtonType::MomentaryPushIn);
            b
        };
        let bounds = |x: f64, w: f64| NSRect::new(NSPoint::new(x, -6.0), NSSize::new(w, 40.0));

        let toggle = button();
        toggle.setImage(dress(&toggle, "sidebar.leading", "Sidebar").as_deref());
        // To whatever holds the sidebar, along the chain of responders.
        unsafe { toggle.setAction(Some(sel!(toggleSidebar:))) };

        let refresh = button();
        let arrow = dress(&refresh, "arrow.clockwise", "Refresh Usage");
        if let Some(i) = &arrow {
            // Center the whole symbol, not only the part it aligns by.
            i.setAlignmentRect(NSRect::new(NSPoint::ZERO, i.size()));
        }
        refresh.setImage(arrow.as_deref());
        refresh.setToolTip(Some(&s("Refresh usage")));
        let target = Target::new(mtm);
        let w = Rc::downgrade(ui);
        target.set(move |_| {
            if let Some(w) = w.upgrade() {
                w.refresh();
            }
        });
        target.wire(&refresh);

        let add =
            NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, true);
        add.setToolTip(Some(&s("Add an account or server")));
        let plus = dress(&add, "plus", "Add");
        add.addItemWithTitle(&s(""));
        if let Some(face) = add.itemAtIndex(0) {
            face.setImage(plus.as_deref());
        }
        let filler = Filler::new(Top::Title, mtm);
        let w = Rc::downgrade(ui);
        filler.set(Rc::new(move || {
            w.upgrade().map_or(vec![], |w| w.add_menu())
        }));
        if let Some(m) = add.menu() {
            filler.attach(&m);
        }

        let items = [
            (SIDEBAR, "Sidebar", &*toggle, 33.5, bounds(-6.5, 46.0)),
            (
                REFRESH,
                "Refresh Usage",
                &*refresh,
                27.5,
                bounds(-6.5, 40.0),
            ),
            (ADD, "Add", &**add, 48.0, bounds(-5.0, 58.0)),
        ]
        .map(|(id, label, b, width, frame)| (id, tool_item(id, label, b, width, frame, mtm)));
        let this = Tools::alloc(mtm).set_ivars(ToolState {
            toggle,
            refresh,
            items,
            side: RefCell::default(),
            _keep: (target, filler),
        });
        unsafe { msg_send![super(this), init] }
    }

    /// Keeps what explains the sidebar's button in line with the sidebar.
    fn follow_sidebar(&self, split: &NSSplitView, side: &NSSplitViewItem) {
        self.ivars().side.replace(Some(side.retain()));
        self.explain_sidebar();
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                self,
                sel!(sidebarMoved:),
                Some(NSSplitViewDidResizeSubviewsNotification),
                Some(split),
            );
        }
    }

    fn explain_sidebar(&self) {
        let side = self.ivars().side.borrow();
        let words = match side.as_ref().is_some_and(|s| s.isCollapsed()) {
            true => "Show Sidebar",
            false => "Hide Sidebar",
        };
        self.ivars()
            .toggle
            .setToolTip(Some(&NSString::from_str(words)));
    }

    fn toolbar(&self, mtm: MainThreadMarker) -> Retained<NSToolbar> {
        let t = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), &NSString::from_str("Dial"));
        t.setDelegate(Some(ProtocolObject::from_ref(self)));
        t.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        t.setAllowsUserCustomization(false);
        t
    }

    fn loading(&self, on: bool) {
        self.ivars().refresh.setEnabled(!on);
    }
}
