//! What the Mac itself decides: how dates and numbers are written, when a
//! week starts, whether motion is reduced.

use crate::model::Stamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Template {
    /// Thu 14:05
    WeekdayTime,
    /// Today at 14:05
    Relative,
    /// Thu 23 Dec 2026
    DayLong,
    /// 23 Dec
    DayShort,
    /// Dec 2026
    MonthYear,
    /// Dec
    Month,
    /// 14
    Hour,
}

pub use imp::*;

/// Seconds the local clock is ahead of UTC at a moment.
fn offset_at(secs: i64) -> i64 {
    unsafe {
        let at = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&at, &mut tm);
        tm.tm_gmtoff
    }
}

pub fn utc_offset() -> i64 {
    offset_at(Stamp::now().0 as i64)
}

/// The calendar day here, in days since 1970, at `secs` since 1970.
pub fn local_day(secs: i64) -> i64 {
    (secs + offset_at(secs)).div_euclid(86400)
}

/// Sunday = 0 … Saturday = 6, for a Monday-first index.
pub fn weekday_name(monday_first: usize, short: bool) -> String {
    let names = weekday_symbols(short);
    names
        .get((monday_first + 1) % 7)
        .cloned()
        .unwrap_or_default()
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{Stamp, Template};
    use objc2::rc::Retained;
    use objc2_foundation::{
        NSCalendar, NSDate, NSDateFormatter, NSDateFormatterStyle, NSNumber, NSNumberFormatter,
        NSNumberFormatterStyle, NSProcessInfo, NSRelativeDateTimeFormatter,
        NSRelativeDateTimeFormatterStyle, NSString, NSTimeZone,
    };
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// macOS 26 moved a few things by a point.
    pub fn since_26() -> bool {
        NSProcessInfo::processInfo()
            .operatingSystemVersion()
            .majorVersion
            >= 26
    }

    thread_local! {
        static FORMATTERS: RefCell<HashMap<(Template, bool), Retained<NSDateFormatter>>> =
            RefCell::new(HashMap::new());
    }

    fn formatter(t: Template, utc: bool) -> Retained<NSDateFormatter> {
        FORMATTERS.with(|m| {
            m.borrow_mut()
                .entry((t, utc))
                .or_insert_with(|| {
                    let f = NSDateFormatter::new();
                    let template = match t {
                        Template::Relative => {
                            f.setDateStyle(NSDateFormatterStyle::MediumStyle);
                            f.setTimeStyle(NSDateFormatterStyle::ShortStyle);
                            f.setDoesRelativeDateFormatting(true);
                            return f;
                        }
                        Template::WeekdayTime => "EEE jj:mm",
                        Template::DayLong => "EEE d MMM yyyy",
                        Template::DayShort => "d MMM",
                        Template::MonthYear => "MMM yyyy",
                        Template::Month => "MMM",
                        Template::Hour => "j",
                    };
                    f.setLocalizedDateFormatFromTemplate(&NSString::from_str(template));
                    if utc {
                        f.setTimeZone(Some(&NSTimeZone::timeZoneForSecondsFromGMT(0)));
                    }
                    f
                })
                .clone()
        })
    }

    /// A moment, in the Mac's time zone.
    pub fn format_time(at: Stamp, t: Template) -> String {
        formatter(t, false)
            .stringFromDate(&NSDate::dateWithTimeIntervalSince1970(at.0))
            .to_string()
    }

    /// A calendar day (and hour), whatever the time zone.
    pub fn format_day(day: i64, hour: i64, t: Template) -> String {
        formatter(t, true)
            .stringFromDate(&NSDate::dateWithTimeIntervalSince1970(
                (day * 86_400 + hour * 3600) as f64,
            ))
            .to_string()
    }

    /// "10 minutes ago"
    pub fn relative(at: Stamp) -> String {
        let f = NSRelativeDateTimeFormatter::new();
        f.setDateTimeStyle(NSRelativeDateTimeFormatterStyle::Named);
        f.localizedStringForDate_relativeToDate(
            &NSDate::dateWithTimeIntervalSince1970(at.0),
            &NSDate::now(),
        )
        .to_string()
    }

    /// Grouped digits, with a fixed number of decimals.
    pub fn number(v: f64, decimals: usize) -> String {
        let f = NSNumberFormatter::new();
        f.setNumberStyle(NSNumberFormatterStyle::DecimalStyle);
        f.setMinimumFractionDigits(decimals);
        f.setMaximumFractionDigits(decimals);
        f.stringFromNumber(&NSNumber::new_f64(v))
            .map_or_else(|| format!("{v:.decimals$}"), |s| s.to_string())
    }

    pub fn weekday_symbols(short: bool) -> Vec<String> {
        let c = NSCalendar::currentCalendar();
        let names = if short {
            c.shortWeekdaySymbols()
        } else {
            c.weekdaySymbols()
        };
        names.iter().map(|s| s.to_string()).collect()
    }

    /// First day of the week, Monday = 0.
    pub fn first_weekday() -> i64 {
        (NSCalendar::currentCalendar().firstWeekday() as i64 + 5).rem_euclid(7)
    }

    pub fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
        use objc2_foundation::NSComparisonResult;
        match NSString::from_str(a).localizedCaseInsensitiveCompare(&NSString::from_str(b)) {
            NSComparisonResult::Ascending => std::cmp::Ordering::Less,
            NSComparisonResult::Same => std::cmp::Ordering::Equal,
            _ => std::cmp::Ordering::Greater,
        }
    }

    pub fn reduce_motion() -> bool {
        objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }
}

/// Plain English stand-ins for tests and previews.
#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{Stamp, Template};
    use crate::cal;

    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];

    pub fn since_26() -> bool {
        true
    }

    pub fn format_time(at: Stamp, t: Template) -> String {
        let s = at.0 as i64;
        let (day, secs) = (s.div_euclid(86_400), s.rem_euclid(86_400));
        let time = format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60);
        match t {
            Template::WeekdayTime => {
                format!("{} {time}", super::weekday_name(cal::weekday(day), true))
            }
            Template::Relative => format!("{} at {time}", format_day(day, 0, Template::DayLong)),
            _ => format_day(day, secs / 3600, t),
        }
    }

    pub fn format_day(day: i64, hour: i64, t: Template) -> String {
        let (y, m, d) = cal::civil(day);
        let month = MONTHS[m as usize - 1];
        match t {
            Template::DayShort => format!("{d} {month}"),
            Template::MonthYear => format!("{month} {y}"),
            Template::Month => month.to_string(),
            Template::Hour => format!("{:02}", hour % 24),
            _ => format!(
                "{} {d} {month} {y}",
                super::weekday_name(cal::weekday(day), true)
            ),
        }
    }

    pub fn relative(at: Stamp) -> String {
        crate::fmt::ago(at)
    }

    pub fn number(v: f64, decimals: usize) -> String {
        let s = format!("{:.decimals$}", v.abs());
        let (int, frac) = s
            .split_once('.')
            .map_or((s.as_str(), None), |(i, f)| (i, Some(f)));
        let mut out = String::new();
        for (i, c) in int.chars().enumerate() {
            if i > 0 && (int.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        if let Some(f) = frac {
            out.push('.');
            out.push_str(f);
        }
        if v < 0.0 {
            out.insert(0, '-');
        }
        out
    }

    pub fn weekday_symbols(short: bool) -> Vec<String> {
        DAYS.iter()
            .map(|d| if short { d[..3].into() } else { (*d).into() })
            .collect()
    }

    pub fn first_weekday() -> i64 {
        0
    }

    pub fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
        a.to_lowercase().cmp(&b.to_lowercase())
    }

    pub fn reduce_motion() -> bool {
        false
    }
}
