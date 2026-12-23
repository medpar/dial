//! Temporary: how AppKit draws toolbar items and selected text.
#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    probe::run();
}

#[cfg(target_os = "macos")]
mod probe {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::*;
    use objc2_foundation::*;
    use std::cell::RefCell;
    use std::process::Command;
    use std::ptr::NonNull;
    use std::time::Duration;

    const IDS: [&str; 9] = [
        "1",
        "2",
        "3",
        "NSToolbarSidebarTrackingSeparatorItemIdentifier",
        "4",
        "5",
        "6",
        "7",
        "8",
    ];
    fn s(t: &str) -> Retained<NSString> {
        NSString::from_str(t)
    }
    fn ink() -> Retained<NSColor> {
        let b = RcBlock::new(|a: NonNull<NSAppearance>| {
            let names = NSArray::from_slice(&[unsafe { NSAppearanceNameAqua }, unsafe {
                NSAppearanceNameDarkAqua
            }]);
            let best = unsafe { a.as_ref() }.bestMatchFromAppearancesWithNames(&names);
            let dark = best.is_some_and(|n| &*n == unsafe { NSAppearanceNameDarkAqua });
            let c = if dark {
                NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.5)
            } else {
                NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.549)
            };
            NonNull::new(Retained::autorelease_return(c)).unwrap()
        });
        unsafe { NSColor::colorWithName_dynamicProvider(None, &b) }
    }
    fn plus() -> Retained<NSImage> {
        NSImage::imageWithSystemSymbolName_accessibilityDescription(&s("plus"), None).unwrap()
    }
    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ProbeBar"]
        struct Bar;
        unsafe impl NSObjectProtocol for Bar {}
        unsafe impl NSToolbarDelegate for Bar {
            #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
            fn item(
                &self,
                _t: &NSToolbar,
                id: &NSToolbarItemIdentifier,
                _i: bool,
            ) -> Option<Retained<NSToolbarItem>> {
                Some(make(&id.to_string(), self.mtm()))
            }
            #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
            fn defaults(&self, _t: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
                NSArray::from_retained_slice(&IDS.map(s))
            }
            #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
            fn allowed(&self, _t: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
                NSArray::from_retained_slice(&IDS.map(s))
            }
        }
        impl Bar {
            #[unsafe(method(go:))]
            fn go(&self, _s: Option<&AnyObject>) {}
        }
    );

    thread_local! {
        static BAR: RefCell<Option<Retained<Bar>>> = const { RefCell::new(None) };
        static WINDOWS: RefCell<Vec<Retained<NSWindow>>> = const { RefCell::new(vec![]) };
    }

    fn make(id: &str, mtm: MainThreadMarker) -> Retained<NSToolbarItem> {
        let i = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), &s(id));
        let b: Retained<NSButton> = if id >= "6" {
            let p = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                NSRect::ZERO,
                true,
            );
            p.addItemWithTitle(&s(""));
            if let Some(m) = p.itemAtIndex(0) {
                m.setImage(Some(&plus()));
            }
            Retained::into_super(p)
        } else {
            let b = NSButton::new(mtm);
            b.setTitle(&s(""));
            b.setImage(Some(&plus()));
            b
        };
        b.setBezelStyle(NSBezelStyle::Toolbar);
        b.setImagePosition(NSCellImagePosition::ImageOnly);
        match id {
            "2" | "5" | "7" => b.setContentTintColor(Some(&ink())),
            "3" | "8" => b.setContentTintColor(Some(&NSColor::secondaryLabelColor())),
            _ => {}
        }
        let v = NSView::new(mtm);
        v.widthAnchor()
            .constraintEqualToConstant(48.0)
            .setActive(true);
        v.heightAnchor()
            .constraintEqualToConstant(28.0)
            .setActive(true);
        b.setFrame(NSRect::new(
            NSPoint::new(-6.0, -6.0),
            NSSize::new(58.0, 40.0),
        ));
        v.addSubview(&b);
        i.setView(Some(&v));
        i
    }

    fn window(r: NSRect, mtm: MainThreadMarker) -> Retained<NSWindow> {
        let w = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                r,
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { w.setReleasedWhenClosed(false) };
        WINDOWS.with_borrow_mut(|v| v.push(w.clone()));
        w
    }

    fn on_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
        dispatch2::DispatchQueue::main().exec_async(move || f(MainThreadMarker::new().unwrap()));
    }

    fn shot(name: &str) {
        std::thread::sleep(Duration::from_millis(1500));
        let out = std::env::args().nth(1).unwrap_or_else(|| ".".into());
        let _ = Command::new("screencapture")
            .args(["-x", "-m", &format!("{out}/{name}.png")])
            .status();
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let bar: Retained<Bar> = unsafe { msg_send![Bar::alloc(mtm), init] };
        BAR.with_borrow_mut(|b| *b = Some(bar.clone()));
        let w = window(
            NSRect::new(NSPoint::new(200.0, 300.0), NSSize::new(900.0, 400.0)),
            mtm,
        );
        w.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        w.setStyleMask(w.styleMask() | NSWindowStyleMask::FullSizeContentView);
        let split = NSSplitViewController::new(mtm);
        let page = || {
            let c = NSViewController::new(mtm);
            c.setView(&NSView::new(mtm));
            c
        };
        let side = NSSplitViewItem::sidebarWithViewController(&page());
        side.setMinimumThickness(330.0);
        split.addSplitViewItem(&side);
        split.addSplitViewItem(&NSSplitViewItem::splitViewItemWithViewController(&page()));
        w.setToolbarStyle(NSWindowToolbarStyle::Unified);
        let t = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), &s("Probe"));
        t.setDelegate(Some(ProtocolObject::from_ref(&*bar)));
        t.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        w.setToolbar(Some(&t));
        w.setContentViewController(Some(&split));
        w.setContentSize(NSSize::new(900.0, 400.0));
        w.makeKeyAndOrderFront(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        std::thread::spawn(|| {
            shot("active");
            on_main(|mtm| {
                let sheet = window(NSRect::new(NSPoint::ZERO, NSSize::new(400.0, 200.0)), mtm);
                let w = WINDOWS.with_borrow(|w| w[0].clone());
                w.beginSheet_completionHandler(&sheet, None);
            });
            shot("sheet-0");
            on_main(|mtm| {
                let (w, sh) = WINDOWS.with_borrow(|w| (w[0].clone(), w[1].clone()));
                w.endSheet(&sh);
                let other = window(
                    NSRect::new(NSPoint::new(900.0, 100.0), NSSize::new(300.0, 100.0)),
                    mtm,
                );
                other.makeKeyAndOrderFront(None);
            });
            shot("behind");
            std::process::exit(0);
        });
        app.run();
    }
}
