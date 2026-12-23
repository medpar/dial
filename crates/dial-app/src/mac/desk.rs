//! Alerts, the pasteboard, files and login items.

use block2::RcBlock;
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_uniform_type_identifiers::{UTType, UTTypeCommaSeparatedText, UTTypePlainText};
use std::path::PathBuf;

fn s(v: &str) -> objc2::rc::Retained<NSString> {
    NSString::from_str(v)
}

fn come_forward() {
    let app = NSApplication::sharedApplication(super::mtm());
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
}

/// Native confirmation for destructive actions.
pub fn ask(title: &str, detail: &str, action: &str) -> bool {
    let alert = NSAlert::new(super::mtm());
    alert.setMessageText(&s(title));
    alert.setInformativeText(&s(detail));
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert
        .addButtonWithTitle(&s(action))
        .setHasDestructiveAction(true);
    alert.addButtonWithTitle(&s("Cancel"));
    come_forward();
    alert.runModal() == NSAlertFirstButtonReturn
}

pub fn copy(text: &str) {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board.setString_forType(&s(text), unsafe { NSPasteboardTypeString });
}

pub fn open_url(url: &str) {
    if let Some(u) = NSURL::URLWithString(&s(url)) {
        NSWorkspace::sharedWorkspace().openURL(&u);
    }
}

pub fn reveal(path: &str) {
    let url = NSURL::fileURLWithPath(&s(path));
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
}

fn allow(p: &NSSavePanel, types: &[&UTType]) {
    let types = NSArray::from_slice(types);
    // Not in the bindings.
    unsafe {
        let _: () = objc2::msg_send![p, setAllowedContentTypes: &*types];
    }
}

fn chosen(p: &NSSavePanel) -> Option<PathBuf> {
    come_forward();
    if p.runModal() != NSModalResponseOK {
        return None;
    }
    Some(PathBuf::from(p.URL()?.path()?.to_string()))
}

pub fn pick_csv() -> Option<PathBuf> {
    let p = NSOpenPanel::openPanel(super::mtm());
    let kinds = unsafe { [UTTypeCommaSeparatedText, UTTypePlainText] };
    allow(&p, &kinds);
    p.setAllowsMultipleSelection(false);
    p.setMessage(Some(&s(
        "Choose a spend report exported from claude.ai (Analytics › Export).",
    )));
    p.setPrompt(Some(&s("Import")));
    chosen(&p)
}

pub fn save_csv() -> Option<PathBuf> {
    let p = NSSavePanel::savePanel(super::mtm());
    allow(&p, &[unsafe { UTTypeCommaSeparatedText }]);
    p.setNameFieldStringValue(&s("dial-tokens.csv"));
    chosen(&p)
}

// Launch at login, through a LaunchAgent of the user's own: that works for
// ad-hoc signed apps outside the App Store.

const AGENT: &str = "io.github.medpar.dial";

fn agent() -> PathBuf {
    PathBuf::from(crate::client::home()).join(format!("Library/LaunchAgents/{AGENT}.plist"))
}

pub fn opens_at_login() -> bool {
    agent().exists()
}

pub fn open_at_login(on: bool) {
    let path = agent();
    if !on {
        let _ = std::fs::remove_file(path);
        return;
    }
    let app = NSBundle::mainBundle().bundlePath().to_string();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, agent_plist(&app));
}

fn agent_plist(app: &str) -> String {
    let app = app
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{AGENT}</string>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>ProgramArguments</key>
	<array>
		<string>/usr/bin/open</string>
		<string>-a</string>
		<string>{app}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
"#
    )
}

pub fn quit() {
    NSApplication::sharedApplication(super::mtm()).terminate(None);
}

/// Brings one specific process to the front, even when several instances of
/// the same Electron app are running side by side.
pub fn activate(pid: i32) -> bool {
    let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else {
        return false;
    };
    NSApplication::sharedApplication(super::mtm()).yieldActivationToApplication(&app);
    app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows)
}

/// Runs `f` whenever the Mac wakes up.
pub fn on_wake(f: impl Fn() + 'static) {
    let block = RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| f());
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let seen = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidWakeNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &block,
        )
    };
    // For as long as the app runs.
    std::mem::forget(seen);
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths_are_escaped() {
        let s = super::agent_plist("/Applications/A & B.app");
        assert!(s.contains("<string>/Applications/A &amp; B.app</string>"));
    }
}
