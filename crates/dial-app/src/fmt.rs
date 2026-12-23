//! Words and numbers shown in the interface.

use crate::model::Stamp;
use crate::sys::{self, Template};

/// Rounds halves away from zero and drops the fraction, for whole percentages.
pub fn whole(v: f64) -> i64 {
    v.round() as i64
}

pub fn percent(v: f64) -> String {
    format!("{}%", whole(v))
}

pub fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// Compact time until a date: 35m, 2h 10m, 4d.
pub fn countdown(at: Stamp) -> String {
    countdown_secs(at.from_now() as i64)
}

fn countdown_secs(s: i64) -> String {
    match s {
        ..=60 => "1m".into(),
        61..=3599 => format!("{}m", s / 60),
        3600..=35_999 => match s % 3600 / 60 {
            0 => format!("{}h", s / 3600),
            m => format!("{}h {m}m", s / 3600),
        },
        36_000..=86_399 => format!("{}h", s / 3600),
        _ => format!("{}d", whole(s as f64 / 86_400.0)),
    }
}

/// The same in the least space: 35m, 2h, 4d.
pub fn until_short(at: Stamp) -> String {
    match at.from_now() as i64 {
        ..=0 => "now".into(),
        s @ 1..=3599 => format!("{}m", s / 60 + 1),
        s @ 3600..=86_399 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

pub fn ago(at: Stamp) -> String {
    match -at.from_now() as i64 {
        ..=59 => "just now".into(),
        s @ 60..=3599 => format!("{}m ago", s / 60),
        s @ 3600..=86_399 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

/// "Thu 14:05", in the Mac's own style.
pub fn clock(at: Stamp) -> String {
    sys::format_time(at, Template::WeekdayTime)
}

/// Short window names for the narrow meter labels.
pub fn short_window(label: &str) -> &str {
    match label {
        "5h session" => "5h",
        "Weekly" => "Week",
        "Monthly" => "Month",
        "Gemini · 5h" => "Gem 5h",
        "Gemini · Weekly" => "Gem wk",
        "Claude/GPT · 5h" => "3P 5h",
        "Claude/GPT · Weekly" => "3P wk",
        _ => match label.strip_prefix("Weekly · ") {
            Some(rest) => rest,
            None if label.starts_with("Code review") => "Review",
            None => label,
        },
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Human name for a usage window label coming from the engine:
/// "5h session" → "5-hour", "Weekly · Opus" → "Opus weekly",
/// "Gemini · 5h" → "Gemini 5-hour".
pub fn window_name(label: &str) -> String {
    fn hours(t: &str) -> bool {
        t.chars().count() <= 3 && t.ends_with('h')
    }
    fn base(s: &str) -> String {
        let t = s.trim();
        if t.ends_with("h session") {
            return t.replace("h session", "-hour");
        }
        match t.strip_suffix('h') {
            Some(n) if hours(t) && n.parse::<i64>().is_ok() => format!("{n}-hour"),
            _ => t.to_string(),
        }
    }
    fn is_window(s: &str) -> bool {
        let t = s.trim().to_lowercase();
        t.ends_with("h session")
            || t == "weekly"
            || t == "monthly"
            || t.ends_with("days")
            || hours(&t)
    }
    let parts: Vec<&str> = label.split(" · ").collect();
    let [a, b] = parts[..] else {
        return base(label);
    };
    let (group, window) = if is_window(a) { (b, a) } else { (a, b) };
    capitalized(&format!("{group} {}", base(window).to_lowercase()))
}

/// "team · max 5x" → "Team Max 5x"; hides plans that carry no meaning.
pub fn plan(raw: Option<&str>) -> Option<String> {
    let raw = raw.filter(|r| !r.is_empty())?;
    let out = raw
        .replace(" · ", " ")
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(capitalized)
        .collect::<Vec<_>>()
        .join(" ");
    (out.to_lowercase() != "consumer").then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_names() {
        for (raw, name) in [
            ("5h session", "5-hour"),
            ("Weekly", "Weekly"),
            ("Weekly · Opus", "Opus weekly"),
            ("Gemini · 5h", "Gemini 5-hour"),
            ("Claude/GPT · Weekly", "Claude/GPT weekly"),
            ("Code review · 7 days", "Code review 7 days"),
            ("a · b · c", "a · b · c"),
        ] {
            assert_eq!(window_name(raw), name);
        }
        assert_eq!(short_window("Weekly · Opus"), "Opus");
        assert_eq!(short_window("Code review · 7 days"), "Review");
    }

    #[test]
    fn plans() {
        assert_eq!(plan(Some("team · max 5x")).as_deref(), Some("Team Max 5x"));
        assert_eq!(plan(Some("consumer")), None);
        assert_eq!(plan(Some("")), None);
        assert_eq!(plan(None), None);
    }

    #[test]
    fn countdowns() {
        for (s, text) in [
            (-5, "1m"),
            (60, "1m"),
            (3599, "59m"),
            (3600, "1h"),
            (7980, "2h 13m"),
            (36_000, "10h"),
            (86_400, "1d"),
            (4 * 86_400 - 3600, "4d"),
        ] {
            assert_eq!(countdown_secs(s), text, "{s}");
        }
    }
}
