//! ⌥⌘D from anywhere, through Carbon's RegisterEventHotKey, which needs no
//! accessibility permission.

use std::cell::OnceCell;
use std::ffi::c_void;

type OsStatus = i32;

#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

#[repr(C)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

type Handler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> OsStatus;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: usize,
        types: *const EventTypeSpec,
        data: *mut c_void,
        out: *mut *mut c_void,
    ) -> OsStatus;
    fn RegisterEventHotKey(
        key: u32,
        modifiers: u32,
        id: HotKeyId,
        target: *mut c_void,
        options: u32,
        out: *mut *mut c_void,
    ) -> OsStatus;
}

const KEY_D: u32 = 2;
const COMMAND: u32 = 1 << 8;
const OPTION: u32 = 1 << 11;

thread_local! {
    static ACTION: OnceCell<Box<dyn Fn()>> = const { OnceCell::new() };
}

extern "C" fn pressed(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> OsStatus {
    // After the event: opening a popover in the middle of one upsets AppKit.
    crate::rt::later(|| {
        ACTION.with(|a| {
            if let Some(f) = a.get() {
                f();
            }
        });
    });
    0
}

/// Runs `f` on ⌥⌘D for as long as the app runs.
pub fn install(f: impl Fn() + 'static) {
    if ACTION.with(|a| a.set(Box::new(f))).is_err() {
        return;
    }
    let pressed_keys = EventTypeSpec {
        class: u32::from_be_bytes(*b"keyb"),
        kind: 5,
    };
    let id = HotKeyId {
        signature: u32::from_be_bytes(*b"dial"),
        id: 1,
    };
    let (mut handler, mut key) = (std::ptr::null_mut(), std::ptr::null_mut());
    unsafe {
        let target = GetApplicationEventTarget();
        let none = std::ptr::null_mut();
        if InstallEventHandler(target, pressed, 1, &pressed_keys, none, &mut handler) == 0 {
            RegisterEventHotKey(KEY_D, COMMAND | OPTION, id, target, 0, &mut key);
        }
    }
}
