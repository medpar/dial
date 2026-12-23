//! The app's own preferences (UserDefaults), under the names it has always used.

#[cfg(target_os = "macos")]
mod store {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDate, NSNumber, NSString, NSUserDefaults};

    fn object(key: &str) -> Option<Retained<AnyObject>> {
        NSUserDefaults::standardUserDefaults().objectForKey(&NSString::from_str(key))
    }

    fn set(key: &str, v: &AnyObject) {
        unsafe {
            NSUserDefaults::standardUserDefaults()
                .setObject_forKey(Some(v), &NSString::from_str(key));
        }
    }

    pub fn string(key: &str) -> Option<String> {
        Some(object(key)?.downcast::<NSString>().ok()?.to_string())
    }

    pub fn set_string(key: &str, v: &str) {
        set(key, &NSString::from_str(v));
    }

    pub fn number(key: &str) -> Option<i64> {
        Some(object(key)?.downcast::<NSNumber>().ok()?.as_i64())
    }

    pub fn set_number(key: &str, v: i64) {
        set(key, &NSNumber::new_i64(v));
    }

    pub fn set_flag(key: &str, v: bool) {
        set(key, &NSNumber::new_bool(v));
    }

    pub fn stamp(key: &str) -> Option<f64> {
        Some(
            object(key)?
                .downcast::<NSDate>()
                .ok()?
                .timeIntervalSince1970(),
        )
    }

    pub fn set_stamp(key: &str, v: f64) {
        set(key, &NSDate::dateWithTimeIntervalSince1970(v));
    }
}

#[cfg(not(target_os = "macos"))]
mod store {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static VALUES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    }

    pub fn string(key: &str) -> Option<String> {
        VALUES.with(|v| v.borrow().get(key).cloned())
    }

    pub fn set_string(key: &str, v: &str) {
        VALUES.with(|m| m.borrow_mut().insert(key.into(), v.into()));
    }

    pub fn number(key: &str) -> Option<i64> {
        string(key)?.parse().ok()
    }

    pub fn set_number(key: &str, v: i64) {
        set_string(key, &v.to_string());
    }

    pub fn set_flag(key: &str, v: bool) {
        set_number(key, i64::from(v));
    }

    pub fn stamp(key: &str) -> Option<f64> {
        string(key)?.parse().ok()
    }

    pub fn set_stamp(key: &str, v: f64) {
        set_string(key, &v.to_string());
    }
}

pub use store::*;

pub fn flag(key: &str) -> Option<bool> {
    number(key).map(|n| n != 0)
}
