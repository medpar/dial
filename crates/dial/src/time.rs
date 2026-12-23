//! Timestamps that read and write exactly like the ones already on disk:
//! RFC 3339 with up to nine fractional digits and no trailing zeros, plus the
//! duration formats dial prints and accepts.

use chrono::{DateTime, Datelike, FixedOffset, Local, SecondsFormat, TimeZone, Timelike, Utc};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

pub const NANOS_PER_SEC: i64 = 1_000_000_000;
pub const MINUTE: i64 = 60;
pub const HOUR: i64 = 3600;
pub const DAY: i64 = 86400;

/// An instant with the UTC offset it was written in. The default value is
/// year 1, which marks "never" and is what an absent timestamp decodes to.
#[derive(Clone, Copy)]
pub struct Time(DateTime<FixedOffset>);

impl Time {
    pub fn now() -> Time {
        Time(Utc::now().fixed_offset())
    }

    pub fn from_unix(secs: i64) -> Time {
        Time::from_unix_nanos_parts(secs, 0)
    }

    pub fn from_unix_nanos_parts(secs: i64, nanos: u32) -> Time {
        DateTime::<Utc>::from_timestamp(secs, nanos)
            .map(|t| Time(t.fixed_offset()))
            .unwrap_or_default()
    }

    /// An instant written at `offset` seconds east of UTC.
    pub fn with_offset(secs: i64, nanos: u32, offset: i32) -> Time {
        let t = Time::from_unix_nanos_parts(secs, nanos);
        FixedOffset::east_opt(offset).map_or(t, |zone| Time(t.0.with_timezone(&zone)))
    }

    pub fn offset_secs(&self) -> i32 {
        self.0.offset().local_minus_utc()
    }

    pub fn from_unix_milli(ms: i64) -> Time {
        DateTime::<Utc>::from_timestamp_millis(ms)
            .map(|t| Time(t.fixed_offset()))
            .unwrap_or_default()
    }

    pub fn from_system(t: std::time::SystemTime) -> Time {
        Time(DateTime::<Utc>::from(t).fixed_offset())
    }

    pub fn parse(s: &str) -> Option<Time> {
        // RFC 3339 only: a date alone or a space separator is not a timestamp.
        if s.len() < 20 || !matches!(s.as_bytes()[10], b'T' | b't') {
            return None;
        }
        DateTime::parse_from_rfc3339(s).ok().map(Time)
    }

    pub fn is_zero(&self) -> bool {
        self.0.timestamp() == Time::default().0.timestamp() && self.0.timestamp_subsec_nanos() == 0
    }

    pub fn unix(&self) -> i64 {
        self.0.timestamp()
    }

    pub fn unix_milli(&self) -> i64 {
        self.0.timestamp_millis()
    }

    pub fn unix_nano(&self) -> i64 {
        self.0.timestamp_nanos_opt().unwrap_or(0)
    }

    pub fn subsec_nanos(&self) -> u32 {
        self.0.timestamp_subsec_nanos()
    }

    pub fn utc(&self) -> Time {
        Time(self.0.with_timezone(&Utc).fixed_offset())
    }

    pub fn local(&self) -> DateTime<Local> {
        self.0.with_timezone(&Local)
    }

    pub fn inner(&self) -> DateTime<FixedOffset> {
        self.0
    }

    pub fn add_secs(&self, secs: i64) -> Time {
        Time(self.0 + chrono::Duration::seconds(secs))
    }

    pub fn add(&self, d: Duration) -> Time {
        Time(self.0 + chrono::Duration::nanoseconds(d.as_nanos().min(i64::MAX as u128) as i64))
    }

    /// Seconds from `other` to `self`, fractional and signed.
    pub fn since(&self, other: &Time) -> f64 {
        let secs = self.0.timestamp() - other.0.timestamp();
        let nanos = i64::from(self.0.timestamp_subsec_nanos())
            - i64::from(other.0.timestamp_subsec_nanos());
        secs as f64 + nanos as f64 / NANOS_PER_SEC as f64
    }

    /// Seconds from now until this time (negative once it has passed).
    pub fn until(&self) -> f64 {
        self.since(&Time::now())
    }

    /// Seconds elapsed since this time.
    pub fn elapsed(&self) -> f64 {
        Time::now().since(self)
    }

    pub fn before(&self, other: &Time) -> bool {
        self < other
    }

    pub fn after(&self, other: &Time) -> bool {
        self > other
    }

    /// RFC 3339 with the shortest fraction that keeps nanosecond precision.
    pub fn rfc3339_nano(&self) -> String {
        let base = self.0.format("%Y-%m-%dT%H:%M:%S").to_string();
        let mut out = pad_year(&base, self.0.year());
        let n = self.0.nanosecond() % 1_000_000_000;
        if n > 0 {
            let frac = format!("{n:09}");
            out.push('.');
            out.push_str(frac.trim_end_matches('0'));
        }
        let off = self.0.offset().local_minus_utc();
        if off == 0 {
            out.push('Z');
        } else {
            let sign = if off < 0 { '-' } else { '+' };
            let off = off.abs();
            out.push_str(&format!("{sign}{:02}:{:02}", off / 3600, off % 3600 / 60));
        }
        out
    }

    /// RFC 3339 with whole seconds.
    pub fn rfc3339(&self) -> String {
        self.0.to_rfc3339_opts(SecondsFormat::Secs, true)
    }
}

fn pad_year(s: &str, year: i32) -> String {
    match s.split_once('-') {
        Some((y, rest)) if (0..1000).contains(&year) && y.len() < 4 => format!("{year:04}-{rest}"),
        _ => s.to_string(),
    }
}

impl Default for Time {
    fn default() -> Self {
        Time(
            Utc.with_ymd_and_hms(1, 1, 1, 0, 0, 0)
                .unwrap()
                .fixed_offset(),
        )
    }
}

impl fmt::Debug for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.rfc3339_nano())
    }
}

impl PartialEq for Time {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Time {}

impl PartialOrd for Time {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Time {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.0.timestamp(), self.0.timestamp_subsec_nanos())
            .cmp(&(other.0.timestamp(), other.0.timestamp_subsec_nanos()))
    }
}

impl Serialize for Time {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.rfc3339_nano())
    }
}

impl<'de> Deserialize<'de> for Time {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Time::parse(&s)
            .ok_or_else(|| de::Error::custom(format!("cannot parse {s:?} as a timestamp")))
    }
}

/// Formats whole seconds the way durations appear in messages: `45s`, `5m0s`,
/// `1h0m0s`.
pub fn format_seconds(secs: i64) -> String {
    let (sign, s) = if secs < 0 { ("-", -secs) } else { ("", secs) };
    let (h, m, s) = (s / 3600, s % 3600 / 60, s % 60);
    if h > 0 {
        format!("{sign}{h}h{m}m{s}s")
    } else if m > 0 {
        format!("{sign}{m}m{s}s")
    } else {
        format!("{sign}{s}s")
    }
}

/// Formats a duration to its nanosecond: `0s`, `300ms`, `1.2s`, `2m0.5s`.
pub fn format_duration(d: Duration) -> String {
    let fraction = |unit: u32, digits: usize, name: &str| {
        let n = d.subsec_nanos();
        let frac = format!("{:0digits$}", n % unit);
        let frac = frac.trim_end_matches('0');
        let dot = if frac.is_empty() { "" } else { "." };
        format!("{}{dot}{frac}{name}", n / unit)
    };
    if d.is_zero() {
        return "0s".into();
    }
    if d.as_secs() == 0 {
        return match d.subsec_nanos() {
            1_000_000.. => fraction(1_000_000, 6, "ms"),
            1_000.. => fraction(1_000, 3, "µs"),
            n => format!("{n}ns"),
        };
    }
    let whole = format_seconds(d.as_secs() as i64);
    let frac = format!("{:09}", d.subsec_nanos());
    match frac.trim_end_matches('0') {
        "" => whole,
        frac => format!("{}.{frac}s", whole.trim_end_matches('s')),
    }
}

/// Parses `1h`, `90m`, `1h30m`, `1.5h` and the like into seconds.
pub fn parse_duration(s: &str) -> Option<f64> {
    let (neg, mut rest) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    if rest == "0" {
        return Some(0.0);
    }
    if rest.is_empty() {
        return None;
    }
    let mut total = 0.0;
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        let (num, tail) = rest.split_at(end);
        if num.is_empty() || num == "." || num.matches('.').count() > 1 {
            return None;
        }
        let v: f64 = num.parse().ok()?;
        let unit_end = tail
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(tail.len());
        let (unit, next) = tail.split_at(unit_end);
        let mult = match unit {
            "ns" => 1e-9,
            "us" | "µs" | "μs" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        total += v * mult;
        rest = next;
    }
    Some(if neg { -total } else { total })
}

/// A non-negative number of seconds as a `Duration`.
pub fn secs(s: f64) -> Duration {
    if s > 0.0 {
        Duration::from_secs_f64(s)
    } else {
        Duration::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_like_the_files_on_disk() {
        for s in [
            "2026-12-21T10:31:55Z",
            "2026-12-21T10:31:55.1Z",
            "2026-12-21T10:31:55.123456789Z",
            "2026-12-21T10:31:55.00012+02:00",
            "0001-01-01T00:00:00Z",
        ] {
            assert_eq!(Time::parse(s).unwrap().rfc3339_nano(), s);
        }
        assert!(Time::default().is_zero());
        assert!(Time::parse("2026-12-21").is_none());
        assert!(Time::parse("2026-12-21 10:31:55Z").is_none());
    }

    #[test]
    fn durations() {
        assert_eq!(format_seconds(300), "5m0s");
        assert_eq!(format_seconds(45), "45s");
        assert_eq!(format_seconds(3600), "1h0m0s");
        for (ms, want) in [
            (0, "0s"),
            (300, "300ms"),
            (1200, "1.2s"),
            (2000, "2s"),
            (120_500, "2m0.5s"),
        ] {
            assert_eq!(format_duration(Duration::from_millis(ms)), want);
        }
        assert_eq!(format_duration(Duration::from_nanos(1_500)), "1.5µs");
        assert_eq!(format_duration(Duration::from_nanos(1_500_000)), "1.5ms");
        assert_eq!(parse_duration("1h30m"), Some(5400.0));
        assert_eq!(parse_duration("1.5h"), Some(5400.0));
        assert_eq!(parse_duration("90"), None);
        assert_eq!(parse_duration("h"), None);
        assert_eq!(parse_duration(""), None);
    }
}
