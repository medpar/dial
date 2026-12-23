//! Terminal output: compact tables, usage bars and relative reset times,
//! coloured only when stdout is a terminal.

use crate::time::Time;
use std::io::{IsTerminal, Write};
use std::sync::OnceLock;

/// Whether stdout is a terminal.
pub fn is_tty() -> bool {
    std::io::stdout().is_terminal()
}

fn color() -> bool {
    static COLOR: OnceLock<bool> = OnceLock::new();
    *COLOR.get_or_init(|| {
        is_tty()
            && crate::paths::env("NO_COLOR").is_none()
            && std::env::var("TERM").map_or(true, |t| t != "dumb")
    })
}

/// Writes to stdout; a closed pipe ends the program quietly.
pub fn write_out(s: &str) {
    let mut out = std::io::stdout().lock();
    if out
        .write_all(s.as_bytes())
        .and_then(|()| out.flush())
        .is_err()
    {
        std::process::exit(141);
    }
}

#[macro_export]
macro_rules! out {
    ($($arg:tt)*) => { $crate::ui::write_out(&format!($($arg)*)) };
}

#[macro_export]
macro_rules! outln {
    () => { $crate::ui::write_out("\n") };
    ($($arg:tt)*) => { $crate::ui::write_out(&(format!($($arg)*) + "\n")) };
}

fn wrap(code: &str, s: &str) -> String {
    if !color() || s.is_empty() {
        s.to_string()
    } else {
        format!("\x1b[{code}m{s}\x1b[0m")
    }
}

pub fn bold(s: &str) -> String {
    wrap("1", s)
}
pub fn dim(s: &str) -> String {
    wrap("2", s)
}
pub fn green(s: &str) -> String {
    wrap("32", s)
}
pub fn yellow(s: &str) -> String {
    wrap("33", s)
}
pub fn red(s: &str) -> String {
    wrap("31", s)
}
pub fn cyan(s: &str) -> String {
    wrap("36", s)
}
pub fn blue(s: &str) -> String {
    wrap("38;5;75", s)
}
pub fn orange(s: &str) -> String {
    wrap("38;5;209", s)
}

/// Colours a percentage: green below 70, yellow below 90, red otherwise.
pub fn level(pct: f64, s: &str) -> String {
    if pct >= 90.0 {
        red(s)
    } else if pct >= 70.0 {
        yellow(s)
    } else {
        green(s)
    }
}

/// A fixed-width meter using eighth blocks for smoothness.
pub fn bar(pct: f64, width: usize) -> String {
    let pct = pct.clamp(0.0, 100.0);
    let cells = pct / 100.0 * width as f64;
    let full = cells as usize;
    let frac = cells - full as f64;
    let mut b = "█".repeat(full);
    if full < width {
        const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
        match PARTS[(frac * 7.0).round() as usize] {
            "" => b.push_str(&dim("·")),
            p => b.push_str(p),
        }
        let rest = width - full - 1;
        if rest > 0 {
            b.push_str(&dim(&"·".repeat(rest)));
        }
    }
    level(pct, &b)
}

/// A reset time as "2h13m" / "3d4h" / "now".
pub fn until(t: &Time) -> String {
    let s = t.until();
    if s <= 0.0 {
        return "now".into();
    }
    let s = s as i64;
    if s < 3600 {
        format!("{}m", s / 60 + 1)
    } else if s < 86400 {
        format!("{}h{:02}m", s / 3600, s / 60 % 60)
    } else {
        format!("{}d{}h", s / 86400, s / 3600 % 24)
    }
}

/// A past time as "just now" / "5m ago" / "3h ago".
pub fn ago(t: &Time) -> String {
    if t.is_zero() {
        return "never".into();
    }
    let s = t.elapsed() as i64;
    if s < 60 {
        "just now".into()
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else if s < 48 * 3600 {
        format!("{}h ago", s / 3600)
    } else {
        format!("{}d ago", s / 86400)
    }
}

/// An absolute local time, compactly ("Thu 09:00").
pub fn when(t: &Time) -> String {
    let fmt = if t.until() < 20.0 * 3600.0 {
        "%H:%M"
    } else {
        "%a %H:%M"
    };
    t.local().format(fmt).to_string()
}

fn visible_len(s: &str) -> usize {
    let (mut n, mut esc) = (0, false);
    for c in s.chars() {
        match c {
            '\x1b' => esc = true,
            'm' if esc => esc = false,
            _ if !esc => n += 1,
            _ => {}
        }
    }
    n
}

/// Right-pads to `width` visible columns, truncating plain text.
pub fn pad(s: &str, width: usize) -> String {
    let l = visible_len(s);
    if l < width {
        return format!("{s}{}", " ".repeat(width - l));
    }
    if l > width && !s.contains('\x1b') {
        return s.chars().take(width - 1).chain(['…']).collect();
    }
    s.to_string()
}

pub fn error_text(e: &anyhow::Error) -> String {
    format!("{e:#}")
}

pub fn fatal(msg: &str) -> ! {
    eprintln!("{}{msg}", red("error: "));
    std::process::exit(1)
}

pub fn warn(msg: &str) {
    eprintln!("{}{msg}", yellow("! "));
}

pub fn ok(msg: &str) {
    outln!("{}{msg}", green("✓ "));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_and_padding() {
        assert_eq!(bar(50.0, 10), "█████·····");
        assert_eq!(bar(100.0, 4), "████");
        assert_eq!(bar(0.0, 3), "···");
        assert_eq!(bar(55.0, 10), "█████▌····");
        assert_eq!(pad("abc", 5), "abc  ");
        assert_eq!(pad("abcdef", 4), "abc…");
        assert_eq!(pad("\x1b[1mab\x1b[0m", 3), "\x1b[1mab\x1b[0m ");
    }
}
