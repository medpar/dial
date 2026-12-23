//! Calendar days as day numbers since 1970-01-01, and the local time zone that
//! usage is bucketed in.

use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};
use std::cell::Cell;
use std::path::Path;

const DAY: i64 = 86_400;
/// Zones only ever shift at multiples of this many seconds.
const STEP: i64 = 900;

/// The number of a YYYY-MM-DD day.
pub fn day_number(s: &str) -> Option<i64> {
    let digits = |r| {
        s.get(r)
            .filter(|p: &&str| p.bytes().all(|b| b.is_ascii_digit()))
    };
    let shape = s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-';
    let (y, m, d) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let date = NaiveDate::from_ymd_opt(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?)?;
    shape.then(|| date.and_time(Default::default()).and_utc().timestamp() / DAY)
}

pub fn day_string(n: i64) -> String {
    wall_clock(n * DAY).date().to_string()
}

fn wall_clock(secs: i64) -> NaiveDateTime {
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or_default()
        .naive_utc()
}

/// The local time zone.
pub struct Zone {
    pub name: String,
    /// Always at UTC, whatever the system says.
    utc: bool,
    /// The last step looked up and its offset: neighbouring records are
    /// usually minutes apart.
    last: Cell<(i64, i64)>,
}

impl Zone {
    /// $TZ when set (an unknown zone means UTC), else the system's zone.
    pub fn local() -> Zone {
        let name = match std::env::var("TZ") {
            Ok(tz) => tz_name(tz.strip_prefix(':').unwrap_or(&tz)).into(),
            Err(_) => std::fs::read_link("/etc/localtime")
                .ok()
                .and_then(|link| Some(link.to_str()?.split_once("zoneinfo/")?.1.to_string()))
                .unwrap_or_else(|| {
                    if Path::new("/etc/localtime").exists() {
                        "Local"
                    } else {
                        "UTC"
                    }
                    .into()
                }),
        };
        Zone {
            utc: name == "UTC",
            name,
            last: Cell::new((i64::MIN, 0)),
        }
    }

    /// Seconds east of UTC at `ts`.
    fn offset(&self, ts: i64) -> i64 {
        if self.utc {
            return 0;
        }
        let step = ts.div_euclid(STEP);
        let (last, offset) = self.last.get();
        if step == last {
            return offset;
        }
        let offset = i64::from(
            Local
                .offset_from_utc_datetime(&wall_clock(ts))
                .local_minus_utc(),
        );
        self.last.set((step, offset));
        offset
    }

    /// The local day number of `ts`.
    pub fn day(&self, ts: i64) -> i64 {
        (ts + self.offset(ts)).div_euclid(DAY)
    }

    /// The local hour of `ts`.
    pub fn hour(&self, ts: i64) -> i64 {
        (ts + self.offset(ts)).rem_euclid(DAY) / 3600
    }

    /// The Unix time at which local clocks show `wall` seconds since
    /// 1970-01-01. Around a clock change, one of the two candidates.
    fn instant_at(&self, wall: i64) -> i64 {
        let guess = self.offset(wall);
        wall - self.offset(wall - guess)
    }

    /// When a local day starts.
    pub fn midnight(&self, day: i64) -> i64 {
        self.instant_at(day * DAY)
    }

    /// `ts` moved back by whole calendar days, at the same local time.
    pub fn days_before(&self, ts: i64, days: i64) -> i64 {
        self.instant_at(ts + self.offset(ts) - days * DAY)
    }
}

/// The zone a TZ value stands for.
fn tz_name(tz: &str) -> &str {
    let file = if tz.starts_with('/') {
        tz.into()
    } else {
        Path::new("/usr/share/zoneinfo").join(tz)
    };
    if !tz.is_empty() && file.is_file() {
        tz
    } else {
        "UTC"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_numbers() {
        assert_eq!(day_number("1970-01-02"), Some(1));
        assert_eq!(day_number("2026-12-23"), Some(20_810));
        assert_eq!(day_string(20_810), "2026-12-23");
        assert_eq!(day_string(-1), "1969-12-31");
        for bad in [
            "2026-02-30",
            "2026-1-02",
            "2026/01/02",
            "2026-01-02T",
            "+026-01-02",
            "",
        ] {
            assert_eq!(day_number(bad), None, "{bad}");
        }
    }

    #[test]
    fn zone_names() {
        assert_eq!(tz_name(""), "UTC");
        assert_eq!(tz_name("Nowhere/City"), "UTC");
    }
}
