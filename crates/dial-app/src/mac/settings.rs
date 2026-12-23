//! The settings window: one toolbar tab per pane.

use super::host::{reduce_motion, Host, Sizing};
use crate::store::Store;
use crate::ui::settings::{Pane, Settings};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::rc::Rc;

pub struct SettingsWindow {
    pub window: Retained<NSWindow>,
    hosts: Vec<Rc<Host>>,
}

define_class!(
    /// Resizes the window to the selected pane, keeping its top edge in place.
    #[unsafe(super(NSTabViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialSettingsTabs"]
    struct Tabs;

    impl Tabs {
        #[unsafe(method(tabView:didSelectTabViewItem:))]
        fn selected(&self, tabs: &NSTabView, item: Option<&NSTabViewItem>) {
            unsafe {
                let _: () = msg_send![super(self), tabView: tabs, didSelectTabViewItem: item];
            }
            let Some((item, window)) = item.zip(self.view().window()) else {
                return;
            };
            window.setTitle(&item.label());
            let Some(c) = item.viewController(self.mtm()) else {
                return;
            };
            let size = c.preferredContentSize();
            let content = window.frameRectForContentRect(NSRect::new(NSPoint::ZERO, size));
            let mut frame = window.frame();
            frame.origin.y += frame.size.height - content.size.height;
            frame.size = content.size;
            window.setFrame_display_animate(frame, true, window.isVisible() && !reduce_motion());
        }
    }
);

impl Tabs {
    fn new(mtm: MainThreadMarker) -> Retained<Tabs> {
        unsafe { msg_send![Tabs::alloc(mtm), init] }
    }
}

impl SettingsWindow {
    pub fn new(
        store: &Rc<Store>,
        delegate: &ProtocolObject<dyn NSWindowDelegate>,
    ) -> SettingsWindow {
        let mtm = super::mtm();
        let tabs = Tabs::new(mtm);
        tabs.setTabStyle(NSTabViewControllerTabStyle::Toolbar);
        tabs.setTransitionOptions(NSViewControllerTransitionOptions::Crossfade);
        let mut hosts = Vec::new();
        for pane in Pane::ALL {
            let host = Host::new(Settings::new(store, pane), Sizing::Fill, false);
            let size = NSSize::new(pane.size().w, pane.size().h);
            host.view.setFrameSize(size);
            let c = NSViewController::new(mtm);
            c.setView(&host.view);
            c.setPreferredContentSize(size);
            let title = NSString::from_str(pane.title());
            c.setTitle(Some(&title));
            let item = NSTabViewItem::tabViewItemWithViewController(&c);
            item.setLabel(&title);
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(pane.symbol()),
                Some(&title),
            );
            item.setImage(image.as_deref());
            tabs.addTabViewItem(&item);
            hosts.push(host);
        }
        let window = NSWindow::windowWithContentViewController(&tabs);
        window.setStyleMask(NSWindowStyleMask::Titled | NSWindowStyleMask::Closable);
        window.setToolbarStyle(NSWindowToolbarStyle::Preference);
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(Pane::ALL[0].title()));
        window.setDelegate(Some(delegate));
        // Centered as a larger window, then cut to the first pane from there.
        window.setContentSize(NSSize::new(500.0, 500.0));
        window.center();
        let (first, now) = (Pane::ALL[0].size(), window.frame());
        let content = NSRect::new(NSPoint::ZERO, NSSize::new(first.w, first.h));
        let mut to = window.frameRectForContentRect(content);
        to.origin.x = now.origin.x;
        to.origin.y = now.origin.y + now.size.height - to.size.height;
        window.setFrame_display(to, false);
        let me = SettingsWindow { window, hosts };
        me.redraw();
        me
    }

    pub fn redraw(&self) {
        for h in &self.hosts {
            h.mark();
        }
    }

    pub fn show(&self) {
        super::come_forward();
        self.window.makeKeyAndOrderFront(None);
    }
}
