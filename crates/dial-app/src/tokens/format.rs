//! Token counts and money.

use super::{Bucket, Dashboard, Metric, Unit};
use crate::sys::{self, Template};

pub fn tokens(n: i64) -> String {
    let v = n as f64;
    let short = |scale: f64, suffix: &str, zero: f64, one: f64| {
        let decimals = if v >= zero {
            0
        } else if v >= one {
            1
        } else {
            2
        };
        format!("{:.decimals$}{suffix}", v / scale)
    };
    match v.abs() {
        a if a >= 1e12 => format!("{:.2}T", v / 1e12),
        a if a >= 1e9 => short(1e9, "B", 1e11, 1e10),
        a if a >= 1e6 => short(1e6, "M", 1e8, 1e7),
        a if a >= 1e3 => short(1e3, "K", 1e5, f64::NEG_INFINITY),
        _ => n.to_string(),
    }
}

/// Axis ticks: as short as the value allows ("1B", "2.5M").
pub fn axis_tokens(v: f64) -> String {
    for (scale, suffix) in [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")] {
        if v.abs() >= scale {
            let x = v / scale;
            let decimals = usize::from(x.round() != x);
            return format!("{x:.decimals$}{suffix}");
        }
    }
    format!("{v:.0}")
}

pub fn count(n: i64) -> String {
    sys::number(n as f64, 0)
}

/// Money in the dashboard's currency (input in USD).
pub fn money(d: &Dashboard, usd: f64) -> String {
    let (v, sym) = (d.money(usd), d.symbol());
    match v.abs() {
        0.0 => format!("{sym}0"),
        a if a >= 1e6 => format!("{sym}{:.2}M", v / 1e6),
        a if a >= 1e4 => format!("{sym}{:.1}K", v / 1e3),
        a if a >= 100.0 => format!("{sym}{}", sys::number(v.round(), 0)),
        a if a >= 0.01 => format!("{sym}{v:.2}"),
        _ => format!("<{sym}0.01"),
    }
}

/// Full precision money for tables and tooltips.
pub fn money_full(d: &Dashboard, usd: f64) -> String {
    let v = d.money(usd);
    format!(
        "{}{}",
        d.symbol(),
        sys::number(v, if v >= 100.0 { 0 } else { 2 })
    )
}

/// A list price: 3, 19.99, 0.125.
pub fn price(v: f64) -> String {
    if v >= 1.0 {
        let decimals = if v % 1.0 == 0.0 { 0 } else { 2 };
        return format!("{v:.decimals$}");
    }
    if v == 0.0 {
        return "0".into();
    }
    // Three significant digits, without trailing zeros.
    let decimals = (2 - v.abs().log10().floor() as i32).max(0) as usize;
    let s = format!("{v:.decimals$}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A share between 0 and 1.
pub fn percent(v: f64) -> String {
    if v > 0.0 && v < 0.01 {
        return "<1%".into();
    }
    format!("{}%", crate::fmt::whole(v * 100.0))
}

/// "+12%", "−3%"; nothing to compare with gives nothing.
pub fn delta(cur: f64, prev: f64) -> Option<String> {
    if prev <= 0.0 {
        return None;
    }
    let d = (cur - prev) / prev;
    if d.abs() < 0.005 {
        return Some("±0%".into());
    }
    let pct = crate::fmt::whole(d.abs() * 100.0);
    let pct = if pct >= 1000 {
        "999+".into()
    } else {
        pct.to_string()
    };
    Some(format!("{}{pct}%", if d > 0.0 { "+" } else { "−" }))
}

pub fn day_long(day: i64) -> String {
    sys::format_day(day, 0, Template::DayLong)
}

pub fn day_short(day: i64) -> String {
    sys::format_day(day, 0, Template::DayShort)
}

pub fn bucket_label(b: &Bucket, unit: Unit) -> String {
    let hour = |h| sys::format_day(b.start, h, Template::Hour);
    match unit {
        Unit::Hour => format!("{}–{}", hour(b.hour), hour(b.hour + 1)),
        Unit::Day => day_long(b.start),
        Unit::Week => format!("{} – {}", day_short(b.start), day_short(b.end - 1)),
        Unit::Month => sys::format_day(b.start, 0, Template::MonthYear),
    }
}

pub fn axis_label(b: &Bucket, unit: Unit) -> String {
    match unit {
        Unit::Hour => sys::format_day(b.start, b.hour, Template::Hour),
        Unit::Day | Unit::Week => day_short(b.start),
        Unit::Month => sys::format_day(b.start, 0, Template::Month),
    }
}

pub fn value(v: f64, m: Metric, d: &Dashboard) -> String {
    match m {
        Metric::Tokens => tokens(v.round() as i64),
        Metric::Cost => money(d, v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_counts() {
        for (n, s) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1.0K"),
            (99_949, "99.9K"),
            (150_000, "150K"),
            (1_234_567, "1.23M"),
            (12_345_678, "12.3M"),
            (123_456_789, "123M"),
            (1_234_567_890, "1.23B"),
            (45_600_000_000, "45.6B"),
            (456_000_000_000, "456B"),
            (1_500_000_000_000, "1.50T"),
        ] {
            assert_eq!(tokens(n), s);
        }
        assert_eq!(axis_tokens(2_500_000.0), "2.5M");
        assert_eq!(axis_tokens(1e9), "1B");
        assert_eq!(axis_tokens(500.0), "500");
    }

    #[test]
    fn prices_and_shares() {
        for (v, s) in [
            (3.0, "3"),
            (19.99, "19.99"),
            (0.125, "0.125"),
            (0.3, "0.3"),
            (0.0, "0"),
            (0.0125, "0.0125"),
        ] {
            assert_eq!(price(v), s);
        }
        assert_eq!(percent(0.004), "<1%");
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.456), "46%");
        assert_eq!(delta(112.0, 100.0).as_deref(), Some("+12%"));
        assert_eq!(delta(97.0, 100.0).as_deref(), Some("−3%"));
        assert_eq!(delta(100.1, 100.0).as_deref(), Some("±0%"));
        assert_eq!(delta(5000.0, 100.0).as_deref(), Some("+999+%"));
        assert_eq!(delta(1.0, 0.0), None);
    }
}
