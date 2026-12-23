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

    const IDS: [&str; 8] = ["A", "B", "C", "D", "E", "F", "G", "H"];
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
    fn painted() -> Retained<NSImage> {
        let c =
            NSImageSymbolConfiguration::configurationWithPaletteColors(&NSArray::from_slice(&[
                &*ink(),
            ]));
        plus().imageWithSymbolConfiguration(&c).unwrap()
    }
    fn button(i: &NSImage, mtm: MainThreadMarker) -> Retained<NSButton> {
        let b = NSButton::new(mtm);
        b.setTitle(&s(""));
        b.setImage(Some(i));
        b.setBezelStyle(NSBezelStyle::Toolbar);
        b.setShowsBorderOnlyWhileMouseInside(true);
        b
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
        static FIELDS: RefCell<Vec<Retained<NSTextField>>> = const { RefCell::new(vec![]) };
    }

    fn make(id: &str, mtm: MainThreadMarker) -> Retained<NSToolbarItem> {
        if id == "E" {
            let i: Retained<NSMenuToolbarItem> = unsafe {
                msg_send![NSMenuToolbarItem::alloc(mtm), initWithItemIdentifier: &*s(id)]
            };
            i.setImage(Some(&plus()));
            i.setShowsIndicator(true);
            i.setAutovalidates(false);
            i.setMenu(&NSMenu::new(mtm));
            return Retained::into_super(i);
        }
        let i = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), &s(id));
        i.setAutovalidates(false);
        let bar = BAR.with_borrow(|b| b.clone().unwrap());
        unsafe {
            i.setTarget(Some(&bar));
            i.setAction(Some(objc2::sel!(go:)));
        }
        i.setBordered(true);
        match id {
            "A" => i.setImage(Some(&plus())),
            "B" => i.setImage(Some(&painted())),
            "C" => i.setView(Some(&button(&plus(), mtm))),
            "D" => i.setView(Some(&button(&painted(), mtm))),
            "F" => {
                let (a, down) = (painted(), {
                    let c = NSImageSymbolConfiguration::configurationWithPaletteColors(
                        &NSArray::from_slice(&[&*ink()]),
                    );
                    let d = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                        &s("chevron.down"),
                        None,
                    );
                    d.unwrap().imageWithSymbolConfiguration(&c).unwrap()
                });
                let b = RcBlock::new(move |r: NSRect| {
                    a.drawInRect(NSRect::new(NSPoint::new(0.0, 3.0), a.size()));
                    down.drawInRect(NSRect::new(
                        NSPoint::new(r.size.width - down.size().width, 5.0),
                        down.size(),
                    ));
                    objc2::runtime::Bool::YES
                });
                let img = NSImage::imageWithSize_flipped_drawingHandler(
                    NSSize::new(36.0, 20.0),
                    false,
                    &b,
                );
                i.setImage(Some(&img));
            }
            "G" => {
                let b = button(&plus(), mtm);
                b.setContentTintColor(Some(&ink()));
                i.setView(Some(&b));
            }
            _ => {
                let p = NSPopUpButton::initWithFrame_pullsDown(
                    NSPopUpButton::alloc(mtm),
                    NSRect::ZERO,
                    true,
                );
                p.addItemWithTitle(&s(""));
                if let Some(m) = p.itemAtIndex(0) {
                    m.setImage(Some(&painted()));
                }
                p.setBezelStyle(NSBezelStyle::Toolbar);
                p.setShowsBorderOnlyWhileMouseInside(true);
                i.setView(Some(&p));
            }
        }
        i
    }

    fn attrs(fore: bool) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
        let (bg, fg) = (
            NSColor::selectedTextBackgroundColor(),
            NSColor::labelColor(),
        );
        let (kb, kf) = unsafe {
            (
                NSBackgroundColorAttributeName,
                NSForegroundColorAttributeName,
            )
        };
        if fore {
            let v: [&AnyObject; 2] = [&bg, &fg];
            NSDictionary::from_slices(&[kb, kf], &v)
        } else {
            let v: [&AnyObject; 1] = [&bg];
            NSDictionary::from_slices(&[kb], &v)
        }
    }

    define_class!(
        #[unsafe(super(NSTextFieldCell))]
        #[thread_kind = MainThreadOnly]
        #[name = "ProbeCell"]
        struct FieldCell;
        impl FieldCell {
            #[unsafe(method_id(setUpFieldEditorAttributes:))]
            fn set_up(&self, t: &NSText) -> Retained<NSText> {
                let t: Retained<NSText> =
                    unsafe { msg_send![super(self), setUpFieldEditorAttributes: t] };
                if let Some(v) = t.downcast_ref::<NSTextView>() {
                    unsafe { v.setSelectedTextAttributes(&attrs(true)) };
                }
                t
            }
        }
    );
    define_class!(
        #[unsafe(super(NSTextField))]
        #[thread_kind = MainThreadOnly]
        #[name = "ProbeField"]
        struct Field;
        impl Field {
            #[unsafe(method(becomeFirstResponder))]
            fn focus(&self) -> bool {
                let yes: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
                if let Some(e) = self
                    .currentEditor()
                    .and_then(|e| e.downcast::<NSTextView>().ok())
                {
                    unsafe { e.setSelectedTextAttributes(&attrs(true)) };
                }
                yes
            }
        }
    );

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

    fn focus(i: usize) {
        on_main(move |_| {
            let f = FIELDS.with_borrow(|f| f[i].clone());
            f.window().unwrap().makeFirstResponder(Some(&f));
        });
    }

    fn editor(fore: bool) {
        on_main(move |_| {
            let f = FIELDS.with_borrow(|f| f[0].clone());
            if let Some(e) = f
                .currentEditor()
                .and_then(|e| e.downcast::<NSTextView>().ok())
            {
                println!("was {:?}", e.selectedTextAttributes());
                unsafe { e.setSelectedTextAttributes(&attrs(fore)) };
            } else {
                println!("no editor");
            }
        });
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
        w.setToolbarStyle(NSWindowToolbarStyle::Unified);
        let t = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), &s("Probe"));
        t.setDelegate(Some(ProtocolObject::from_ref(&*bar)));
        t.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        w.setToolbar(Some(&t));
        w.makeKeyAndOrderFront(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        std::thread::spawn(|| {
            shot("active");
            on_main(|mtm| {
                let sheet = window(NSRect::new(NSPoint::ZERO, NSSize::new(400.0, 200.0)), mtm);
                let plain = NSTextField::new(mtm);
                let celled = NSTextField::new(mtm);
                let cell: Retained<FieldCell> =
                    unsafe { msg_send![FieldCell::alloc(mtm), initTextCell: &*s("")] };
                celled.setCell(Some(&cell));
                celled.setBezeled(true);
                celled.setEditable(true);
                celled.setSelectable(true);
                let own: Retained<Field> = unsafe { msg_send![Field::alloc(mtm), init] };
                let own = Retained::into_super(own);
                for (n, f) in [plain, celled, own].into_iter().enumerate() {
                    f.setStringValue(&s("HHH studio"));
                    f.setTextColor(Some(&NSColor::labelColor()));
                    f.setFrame(NSRect::new(
                        NSPoint::new(20.0, 150.0 - 40.0 * n as f64),
                        NSSize::new(300.0, 24.0),
                    ));
                    sheet.contentView().unwrap().addSubview(&f);
                    FIELDS.with_borrow_mut(|v| v.push(f));
                }
                let w = WINDOWS.with_borrow(|w| w[0].clone());
                w.beginSheet_completionHandler(&sheet, None);
            });
            shot("sheet-0");
            focus(0);
            shot("sheet-1");
            editor(true);
            shot("sheet-1-fore");
            editor(false);
            shot("sheet-1-back");
            focus(1);
            shot("sheet-2");
            focus(2);
            shot("sheet-3");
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
