//! Dial's shell on macOS: the menu bar item with its popover, the windows,
//! the shortcut, and the native side of every screen.

mod controls;
pub mod desk;
mod dock;
mod host;
mod hotkey;
mod icon;
mod menu;
mod paint;
mod settings;
mod sidebar;
mod views;
mod watcher;
mod window;

use crate::model::ProviderKind;
use crate::rt;
use crate::store::{BarReadout, Hooks, Section, Store};
use crate::ui::popover::{Command, Popover, WIDTH};
use crate::ui::style::{font, Weight, PRIMARY};
use block2::RcBlock;
use host::{Host, Sizing};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use settings::SettingsWindow;
use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use window::MainWindow;

/// Everything here runs on the main thread.
fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("the main thread")
}

fn app() -> Retained<NSApplication> {
    NSApplication::sharedApplication(mtm())
}

/// Windows need a Dock icon and menu bar; without one Dial is only an item in
/// the menu bar.
fn come_forward() {
    app().setActivationPolicy(NSApplicationActivationPolicy::Regular);
    activate();
}

fn activate() {
    #[allow(deprecated)]
    app().activateIgnoringOtherApps(true);
}

/// Temporary: what happens to wheel events.
pub fn trace(s: &str) {
    static ON: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
    if let Some(t) = ON.get_or_init(|| std::env::var_os("DIAL_TRACE").map(|_| Instant::now())) {
        eprintln!("trace {:.3} {s}", t.elapsed().as_secs_f64());
    }
}

fn trace_events() {
    let b = RcBlock::new(|e: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { e.as_ref() };
        let w = ev.window(mtm());
        let hit = w.as_ref().and_then(|w| w.contentView()).and_then(|v| {
            let v = unsafe { v.superview() }.unwrap_or(v);
            v.hitTest(ev.locationInWindow())
        });
        trace(&format!(
            "event {:?} {:.3} at {:?} hit {:?}",
            ev.r#type(),
            ev.timestamp(),
            ev.locationInWindow(),
            hit.map(|v| v.class().name().to_owned())
        ));
        e.as_ptr()
    });
    let mask = NSEventMask::ScrollWheel | NSEventMask::MouseMoved;
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &b) });
}

pub fn run() {
    if std::env::var_os("DIAL_TRACE").is_some() {
        trace_events();
    }
    let args: Vec<String> = std::env::args().collect();
    let app = app();
    // Helper modes for the dial CLI and the installer; no window ever opens.
    if let Some(i) = args.iter().position(|a| a == "--activate-pid") {
        if let Some(pid) = args.get(i + 1).and_then(|p| p.parse().ok()) {
            std::process::exit(if desk::activate(pid) { 0 } else { 1 });
        }
    }
    if args.iter().any(|a| a == "--cleanup-dock") {
        return dock::remove_old_launchers();
    }
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let shell = Shell::new();
    app.setDelegate(Some(ProtocolObject::from_ref(&*shell.delegate)));
    app.run();
}

struct Open {
    popover: Retained<NSPopover>,
    host: Rc<Host>,
    /// Closes it on a click anywhere else.
    clicks: Option<Retained<AnyObject>>,
}

struct Shell {
    store: Rc<Store>,
    delegate: Retained<Delegate>,
    item: OnceCell<Retained<NSStatusItem>>,
    popover: RefCell<Option<Open>>,
    closed: Cell<Option<Instant>>,
    window: RefCell<Option<Rc<MainWindow>>>,
    settings: RefCell<Option<SettingsWindow>>,
    bar: RefCell<Option<Bar>>,
}

/// What the menu bar shows, to redraw it only when that changes.
#[derive(PartialEq)]
struct Bar {
    values: Vec<Option<f64>>,
    title: String,
    help: String,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialDelegate"]
    #[ivars = OnceCell<Weak<Shell>>]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _n: &NSNotification) {
            self.shell(Shell::launch);
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _a: &NSApplication, _visible: bool) -> bool {
            self.shell(|s| s.open_window(None));
            true
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure(&self, _a: &NSApplication) -> bool {
            true
        }
    }

    unsafe impl NSPopoverDelegate for Delegate {
        #[unsafe(method(popoverDidClose:))]
        fn popover_closed(&self, _n: &NSNotification) {
            self.shell(Shell::popover_closed);
        }
    }

    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowWillClose:))]
        fn closing(&self, n: &NSNotification) {
            if let Some(w) = n.object().and_then(|o| o.downcast::<NSWindow>().ok()) {
                self.shell(|s| s.window_closed(&w));
            }
        }

        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn occluded(&self, n: &NSNotification) {
            if let Some(w) = n.object().and_then(|o| o.downcast::<NSWindow>().ok()) {
                self.shell(|s| s.occlusion_changed(&w));
            }
        }
    }

    impl Delegate {
        #[unsafe(method(windowDidBecomeKey:))]
        fn became_key(&self, _n: &NSNotification) {
            self.shell(Shell::key_changed);
        }

        #[unsafe(method(windowDidResignKey:))]
        fn resigned_key(&self, _n: &NSNotification) {
            self.shell(Shell::key_changed);
        }

        #[unsafe(method(togglePopover:))]
        fn toggle(&self, _sender: Option<&AnyObject>) {
            self.shell(|s| s.toggle_popover(true));
        }

        #[unsafe(method(openSettings:))]
        fn settings(&self, _sender: Option<&AnyObject>) {
            self.shell(Shell::open_settings);
        }
    }
);

impl Delegate {
    fn new() -> Retained<Delegate> {
        let this = Delegate::alloc(mtm()).set_ivars(OnceCell::new());
        unsafe { msg_send![super(this), init] }
    }

    fn shell(&self, f: impl FnOnce(&Rc<Shell>)) {
        if let Some(s) = self.ivars().get().and_then(Weak::upgrade) {
            f(&s);
        }
    }
}

impl Shell {
    fn new() -> Rc<Shell> {
        let shell = Rc::new(Shell {
            store: Store::new(),
            delegate: Delegate::new(),
            item: OnceCell::new(),
            popover: RefCell::default(),
            closed: Cell::default(),
            window: RefCell::default(),
            settings: RefCell::default(),
            bar: RefCell::default(),
        });
        let _ = shell.delegate.ivars().set(Rc::downgrade(&shell));
        shell
    }

    /// Runs `f` on the shell from something that must not keep it alive.
    fn later(self: &Rc<Self>, f: impl Fn(&Rc<Shell>) + 'static) -> impl Fn() + 'static {
        let me = Rc::downgrade(self);
        move || {
            if let Some(s) = me.upgrade() {
                f(&s);
            }
        }
    }

    fn launch(self: &Rc<Self>) {
        app().setMainMenu(Some(&self.main_menu()));

        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(b) = item.button(mtm()) {
            b.setImage(Some(&icon::image(&[None, None], false)));
            b.setImagePosition(NSCellImagePosition::ImageLeading);
            unsafe {
                b.setTarget(Some(&self.delegate));
                b.setAction(Some(sel!(togglePopover:)));
            }
            b.sendActionOn(NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown);
        }
        let _ = self.item.set(item);

        let me = Rc::downgrade(self);
        self.store.set_hooks(Hooks {
            close_popover: Box::new(self.later(|s| s.close_popover())),
            open_window: Box::new(move |section| {
                if let Some(s) = me.upgrade() {
                    s.open_window(section);
                }
            }),
            open_settings: Box::new(self.later(Shell::open_settings)),
            activate: Box::new(|pid| {
                desk::activate(pid);
            }),
        });
        self.store.on_change(self.later(Shell::changed));
        self.store.start();

        hotkey::install(self.later(|s| s.toggle_popover(false)));
        desk::on_wake(self.later(|s| s.store.woke_up()));
        SHELL.with(|s| {
            let _ = s.set(Rc::downgrade(self));
        });
        watcher::watch(Store::watched_paths(), Duration::from_millis(1800), || {
            let shell = SHELL.with(|s| s.get().and_then(Weak::upgrade));
            if let Some(s) = shell {
                s.store.logins_changed_outside();
            }
        });

        if std::env::var_os("DIAL_OPEN_ON_LAUNCH").is_some() {
            rt::after(1.0, self.later(|s| s.toggle_popover(false)));
        } else if let Ok(open) = std::env::var("DIAL_OPEN_MANAGER") {
            let section = match open.as_str() {
                "tokens" => Some(Section::Tokens),
                "activity" => Some(Section::Activity),
                _ => None,
            };
            rt::after(0.6, self.later(move |s| s.open_window(section.clone())));
        }
    }

    fn changed(self: &Rc<Self>) {
        self.update_bar();
        if let Some(p) = self.popover.borrow().as_ref() {
            p.host.mark();
        }
        if let Some(w) = self.window.borrow().as_ref() {
            w.redraw();
        }
        if let Some(w) = self.settings.borrow().as_ref() {
            w.redraw();
        }
    }

    // Menu bar

    fn update_bar(&self) {
        let Some(b) = self.item.get().and_then(|i| i.button(mtm())) else {
            return;
        };
        let st = self.store.status();
        let mut values = Vec::new();
        let mut help = "Dial".to_string();
        for kind in ProviderKind::ALL {
            let ps = st.as_ref().and_then(|s| s.provider(kind));
            let Some(ps) = ps.filter(|p| !p.profiles.is_empty()) else {
                continue;
            };
            let active = ps.active_profile();
            let used = active.and_then(|p| p.max_used());
            if let Some(p) = active {
                help += &format!("\n{}: {}", kind.title(), p.label);
                help += &used.map_or(String::new(), |v| format!(" · {}%", v.round()));
            }
            values.push(used);
        }
        let title = match self.store.bar_readout() {
            BarReadout::None => String::new(),
            BarReadout::Peak => {
                let peak = values.iter().flatten().copied().reduce(f64::max);
                peak.map_or(String::new(), |v| format!(" {}%", v.round()))
            }
            BarReadout::All => {
                let all: Vec<_> = values
                    .iter()
                    .flatten()
                    .map(|v| v.round().to_string())
                    .collect();
                if all.is_empty() {
                    String::new()
                } else {
                    format!(" {}", all.join("·"))
                }
            }
            BarReadout::ActiveName => {
                let ps = st
                    .as_ref()
                    .and_then(|s| s.provider(self.store.provider.get()));
                let name = ps.and_then(|p| p.active_profile()).map(|p| {
                    let short = p.label.split('@').find(|s| !s.is_empty());
                    short
                        .unwrap_or(&p.label)
                        .chars()
                        .take(14)
                        .collect::<String>()
                });
                name.map_or(String::new(), |n| format!(" {n}"))
            }
        };
        let bar = Bar {
            values,
            title,
            help,
        };
        if self.bar.borrow().as_ref() == Some(&bar) {
            return;
        }
        let alert = bar.values.iter().flatten().any(|v| *v >= 90.0);
        b.setImage(Some(&icon::image(&bar.values, alert)));
        let style = font(11.5, Weight::Medium).digits();
        b.setAttributedTitle(&paint::styled(&bar.title, style, PRIMARY));
        b.setToolTip(Some(&NSString::from_str(&bar.help)));
        *self.bar.borrow_mut() = Some(bar);
    }

    // Popover

    fn toggle_popover(self: &Rc<Self>, from_bar: bool) {
        if self.popover.borrow().is_some() {
            return self.close_popover();
        }
        // The click that closed it lands on the item as well.
        let just_closed = |t: Instant| t.elapsed() < Duration::from_millis(250);
        if from_bar && self.closed.get().is_some_and(just_closed) {
            return;
        }
        let Some(b) = self.item.get().and_then(|i| i.button(mtm())) else {
            return;
        };
        let popover = NSPopover::new(mtm());
        popover.setBehavior(NSPopoverBehavior::Transient);
        popover.setAnimates(false);
        popover.setDelegate(Some(ProtocolObject::from_ref(&*self.delegate)));
        let screen = Popover::new(&self.store);
        let p = popover.clone();
        let host = Host::new(
            screen.clone(),
            Sizing::Fit(
                WIDTH,
                Box::new(move |s| {
                    let s = NSSize::new(s.w, s.h);
                    if p.contentSize() != s {
                        p.setContentSize(s);
                    }
                }),
            ),
            true,
        );
        host.on_command(move |k| Command::from_key(k).map(|c| screen.run(c)).is_some());
        let c = NSViewController::new(mtm());
        c.setView(&host.view);
        popover.setContentViewController(Some(&c));
        host.draw();

        self.store.go(|s| async move { s.load(false).await });
        activate();
        popover.showRelativeToRect_ofView_preferredEdge(b.bounds(), &b, NSRectEdge::MinY);
        if let Some(w) = host.view.window() {
            w.makeKeyWindow();
            w.makeFirstResponder(Some(&host.view));
        }
        let away = self.later(|s| s.close_popover());
        let block = RcBlock::new(move |_: NonNull<NSEvent>| away());
        let clicks = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
            NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown,
            &block,
        );
        *self.popover.borrow_mut() = Some(Open {
            popover,
            host,
            clicks,
        });
        self.store.go(|s| async move { s.load(true).await });
    }

    fn close_popover(self: &Rc<Self>) {
        let open = self.popover.borrow().as_ref().map(|p| p.popover.clone());
        if let Some(p) = open {
            unsafe { p.performClose(None) };
        }
    }

    /// Nothing of the popover stays in memory while it is closed.
    fn popover_closed(self: &Rc<Self>) {
        self.closed.set(Some(Instant::now()));
        if let Some(p) = self.popover.take() {
            if let Some(m) = p.clicks {
                unsafe { NSEvent::removeMonitor(&m) };
            }
            // Its views may still be on the stack of what closed it.
            rt::later(move || drop((p.popover, p.host)));
        }
    }

    // Windows

    fn open_window(self: &Rc<Self>, section: Option<Section>) {
        self.close_popover();
        if let Some(s) = section {
            self.store.set_section(s);
        }
        let open = self.window.borrow().clone();
        if let Some(w) = open {
            return w.show();
        }
        let w = MainWindow::new(&self.store, ProtocolObject::from_ref(&*self.delegate));
        *self.window.borrow_mut() = Some(w.clone());
        w.show();
        // The switch to a regular app takes a moment to settle.
        rt::later(move || {
            activate();
            w.window.makeKeyAndOrderFront(None);
        });
    }

    fn open_settings(self: &Rc<Self>) {
        self.close_popover();
        if self.settings.borrow().is_none() {
            let w = SettingsWindow::new(&self.store, ProtocolObject::from_ref(&*self.delegate));
            *self.settings.borrow_mut() = Some(w);
        }
        if let Some(w) = self.settings.borrow().as_ref() {
            w.show();
        }
    }

    fn window_closed(self: &Rc<Self>, w: &NSWindow) {
        let is = |o: &NSWindow| std::ptr::eq(o, w);
        if self.window.borrow().as_ref().is_some_and(|m| is(&m.window)) {
            if let Some(m) = self.window.take() {
                m.close();
                rt::later(move || drop(m));
            }
        }
        if self
            .settings
            .borrow()
            .as_ref()
            .is_some_and(|s| is(&s.window))
        {
            let s = self.settings.take();
            rt::later(move || drop(s));
        }
        if self.window.borrow().is_none() && self.settings.borrow().is_none() {
            app().setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        }
    }

    fn key_changed(self: &Rc<Self>) {
        if let Some(w) = self.window.borrow().as_ref() {
            w.key_changed();
        }
    }

    fn occlusion_changed(&self, w: &NSWindow) {
        let main = self.window.borrow().as_ref().map(|m| m.window.clone());
        if main.is_some_and(|m| std::ptr::eq(&*m, w)) {
            let seen = w.occlusionState().contains(NSWindowOcclusionState::Visible);
            self.store.tokens.set_on_screen(seen);
        }
    }

    /// The usual items, so ⌘C, ⌘V, ⌘Z and ⌘W work in text fields and windows.
    fn main_menu(&self) -> Retained<NSMenu> {
        let bar = NSMenu::new(mtm());
        let menu = |title: &str, items: &[Option<(&str, objc2::runtime::Sel, &str)>]| {
            let m = NSMenu::initWithTitle(NSMenu::alloc(mtm()), &NSString::from_str(title));
            for it in items {
                match it {
                    None => m.addItem(&NSMenuItem::separatorItem(mtm())),
                    Some((title, action, key)) => {
                        let it = unsafe {
                            m.addItemWithTitle_action_keyEquivalent(
                                &NSString::from_str(title),
                                Some(*action),
                                &NSString::from_str(key),
                            )
                        };
                        if *action == sel!(openSettings:) {
                            unsafe { it.setTarget(Some(&self.delegate)) };
                        }
                    }
                }
            }
            let top = NSMenuItem::new(mtm());
            top.setSubmenu(Some(&m));
            bar.addItem(&top);
        };
        menu(
            "Dial",
            &[
                Some(("About Dial", sel!(orderFrontStandardAboutPanel:), "")),
                None,
                Some(("Settings…", sel!(openSettings:), ",")),
                None,
                Some(("Hide Dial", sel!(hide:), "h")),
                None,
                Some(("Quit Dial", sel!(terminate:), "q")),
            ],
        );
        menu(
            "Edit",
            &[
                Some(("Undo", sel!(undo:), "z")),
                Some(("Redo", sel!(redo:), "Z")),
                None,
                Some(("Cut", sel!(cut:), "x")),
                Some(("Copy", sel!(copy:), "c")),
                Some(("Paste", sel!(paste:), "v")),
                Some(("Select All", sel!(selectAll:), "a")),
            ],
        );
        menu(
            "Window",
            &[
                Some(("Close Window", sel!(performClose:), "w")),
                Some(("Minimize", sel!(performMiniaturize:), "m")),
            ],
        );
        bar
    }
}

thread_local! {
    /// For callbacks that arrive from other threads.
    static SHELL: OnceCell<Weak<Shell>> = const { OnceCell::new() };
}
