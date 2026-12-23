//! Opens `dial run <account>` in the person's own terminal app. Sign-ins and
//! setup never come through here; they run in a sheet inside Dial.

use crate::client;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

pub struct App {
    pub id: &'static str,
    pub name: &'static str,
    app: &'static str,
    bundle: &'static str,
}

const fn app(id: &'static str, name: &'static str, app: &'static str, bundle: &'static str) -> App {
    App {
        id,
        name,
        app,
        bundle,
    }
}

pub const APPS: [App; 6] = [
    app("Terminal", "Terminal", "Terminal", "com.apple.Terminal"),
    app("iTerm", "iTerm2", "iTerm", "com.googlecode.iterm2"),
    app("Ghostty", "Ghostty", "Ghostty", "com.mitchellh.ghostty"),
    app("Warp", "Warp", "Warp", "dev.warp.Warp-Stable"),
    app("Kitty", "kitty", "kitty", "net.kovidgoyal.kitty"),
    app("WezTerm", "WezTerm", "WezTerm", "com.github.wez.wezterm"),
];

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn script(command: &str, title: &str) -> String {
    format!(
        r#"#!/bin/zsh -l
printf '\e]0;dial · {title}\a'
clear
{command}
code=$?
if [ $code -ne 0 ]; then
  print -P "\n%F{{yellow}}Exited with code $code.%f Press any key to close."
  read -k1 -s
fi
exit $code
"#
    )
}

fn open_args(app: &str, file: &str) -> Vec<String> {
    let args: &[&str] = match app {
        "Ghostty" => &["-na", "Ghostty", "--args", "-e", file],
        "kitty" => &["-na", "kitty", "--args", file],
        "WezTerm" => &["-na", "WezTerm", "--args", "start", "--", file],
        _ => &["-a", app, file],
    };
    args.iter().map(|s| (*s).to_string()).collect()
}

pub fn open_session(args: &[String], title: &str, preferred: &str) {
    let dir = Path::new(&client::home()).join(".dial/tmp");
    let _ = std::fs::create_dir_all(&dir);
    let title: String = title.replace('/', "-");
    let file = dir.join(format!("{title}.command"));
    let command = std::iter::once(client::binary().to_string_lossy().into_owned())
        .chain(args.iter().cloned())
        .map(|a| quote(&a))
        .collect::<Vec<_>>()
        .join(" ");
    let _ = std::fs::remove_file(&file);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&file)
        .and_then(|mut f| std::io::Write::write_all(&mut f, script(&command, &title).as_bytes()));
    if written.is_err() {
        return;
    }
    let wanted = APPS
        .iter()
        .find(|a| a.id.eq_ignore_ascii_case(preferred))
        .unwrap_or(&APPS[0]);
    let target = if installed(wanted) {
        wanted.app
    } else {
        "Terminal"
    };
    if let Ok(mut child) = Command::new("/usr/bin/open")
        .args(open_args(target, &file.to_string_lossy()))
        .spawn()
    {
        std::thread::spawn(move || child.wait());
    }
}

fn installed(a: &App) -> bool {
    a.app == "Terminal"
        || Path::new("/Applications")
            .join(format!("{}.app", a.app))
            .exists()
        || registered(a.bundle)
}

#[cfg(target_os = "macos")]
fn registered(bundle: &str) -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace()
        .URLForApplicationWithBundleIdentifier(&objc2_foundation::NSString::from_str(bundle))
        .is_some()
}

#[cfg(not(target_os = "macos"))]
fn registered(_: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_for_the_shell() {
        assert_eq!(quote("it's"), r"'it'\''s'");
        let s = script("'dial' 'run'", "claude-a");
        assert!(s.starts_with(
            "#!/bin/zsh -l\nprintf '\\e]0;dial · claude-a\\a'\nclear\n'dial' 'run'\n"
        ));
        assert!(s.contains("%F{yellow}Exited"));
    }

    #[test]
    fn each_terminal_has_its_own_way_in() {
        assert_eq!(open_args("iTerm", "f"), ["-a", "iTerm", "f"]);
        assert_eq!(
            open_args("WezTerm", "f"),
            ["-na", "WezTerm", "--args", "start", "--", "f"]
        );
    }
}
