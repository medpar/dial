//! Removes the per-account Dock launchers of v0.3.x during an install, and
//! puts the original Claude and Codex icons back where they were.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::*;
use objc2_foundation::*;

type Tile = NSDictionary<NSString, AnyObject>;

fn s(v: &str) -> Retained<NSString> {
    NSString::from_str(v)
}

fn child(d: &Tile, key: &str) -> Option<Retained<AnyObject>> {
    d.objectForKey(&s(key))
}

fn dict(v: Retained<AnyObject>) -> Option<Retained<Tile>> {
    let d = v.downcast::<NSDictionary>().ok()?;
    // Property lists only have strings as keys.
    Some(unsafe { Retained::cast_unchecked(d) })
}

fn url(tile: &Tile) -> String {
    child(tile, "tile-data")
        .and_then(dict)
        .and_then(|d| child(&d, "file-data"))
        .and_then(dict)
        .and_then(|d| child(&d, "_CFURLString"))
        .and_then(|v| v.downcast::<NSString>().ok())
        .map_or(String::new(), |v| v.to_string())
}

fn tile(app: &NSURL, address: &str, bundle: &str) -> Retained<Tile> {
    let any = |v: Retained<NSString>| -> Retained<AnyObject> { v.into() };
    let kind: Retained<AnyObject> = NSNumber::new_i64(15).into();
    let file = NSDictionary::from_retained_objects(
        &[&*s("_CFURLString"), &*s("_CFURLStringType")],
        &[any(s(address)), kind],
    );
    let label = app
        .URLByDeletingPathExtension()
        .and_then(|u| u.lastPathComponent())
        .unwrap_or_else(|| s(""));
    let data = NSDictionary::from_retained_objects(
        &[
            &*s("file-data"),
            &*s("file-label"),
            &*s("bundle-identifier"),
        ],
        &[file.into(), any(label), any(s(bundle))],
    );
    NSDictionary::from_retained_objects(
        &[&*s("tile-data"), &*s("tile-type")],
        &[data.into(), any(s("file-tile"))],
    )
}

pub fn remove_old_launchers() {
    let folder = format!("{}/Applications/Dial", crate::client::home());
    let ours = NSURL::fileURLWithPath_isDirectory(&s(&folder), true)
        .absoluteString()
        .map_or(String::new(), |v| v.to_string());
    let (key, dock) = (s("persistent-apps"), s("com.apple.dock"));
    let (key, dock): (&CFString, &CFString) = (key.as_ref(), dock.as_ref());

    let saved = CFPreferencesCopyAppValue(key, dock);
    // Property lists are Foundation objects all the way down.
    let saved: Option<Retained<AnyObject>> =
        saved.and_then(|v| unsafe { Retained::from_raw(CFRetained::into_raw(v).as_ptr().cast()) });
    let mut tiles: Vec<Retained<AnyObject>> = saved
        .and_then(|v| v.downcast::<NSArray>().ok())
        .map_or(vec![], |a| a.to_vec());
    let at = |t: &Retained<AnyObject>| dict(t.clone()).map_or(String::new(), |t| url(&t));
    let first = tiles.iter().position(|t| at(t).starts_with(&ours));
    if let Some(first) = first {
        tiles.retain(|t| !at(t).starts_with(&ours));
        let mut insert = first.min(tiles.len());
        for bundle in ["com.anthropic.claudefordesktop", "com.openai.codex"] {
            let app =
                NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&s(bundle));
            let Some(app) = app else { continue };
            let mut address = app
                .absoluteString()
                .map_or(String::new(), |v| v.to_string());
            if !address.ends_with('/') {
                address.push('/');
            }
            if !tiles.iter().any(|t| at(t) == address) {
                tiles.insert(insert, tile(&app, &address, bundle).into());
                insert += 1;
            }
        }
        let list = NSArray::from_retained_slice(&tiles);
        unsafe {
            let list: *const CFPropertyList = Retained::as_ptr(&list).cast();
            CFPreferencesSetAppValue(key, list.as_ref(), dock);
            CFPreferencesAppSynchronize(dock);
        }
        let _ = std::process::Command::new("/usr/bin/killall")
            .arg("Dock")
            .status();
    }
    let _ = std::fs::remove_dir_all(folder);
}
