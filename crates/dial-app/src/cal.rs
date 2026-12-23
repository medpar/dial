//! Calendar days as plain numbers (days since 1970-01-01), so ranges and
//! buckets never trip over time zones or daylight saving.

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// (year, month, day)
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

/// Monday = 0 … Sunday = 6.
pub fn weekday(days: i64) -> usize {
    (days + 3).rem_euclid(7) as usize
}

pub fn month_start(days: i64) -> i64 {
    let (y, m, _) = civil(days);
    days_from_civil(y, m, 1)
}

pub fn next_month(days: i64) -> i64 {
    let (y, m, _) = civil(days);
    if m == 12 {
        days_from_civil(y + 1, 1, 1)
    } else {
        days_from_civil(y, m + 1, 1)
    }
}

/// `2026-01-31` → days since 1970.
pub fn parse_day(s: &str) -> Option<i64> {
    let mut it = s.get(..10)?.splitn(3, '-');
    let y = it.next()?.parse().ok()?;
    let m = it.next()?.parse().ok().filter(|m| (1..=12).contains(m))?;
    let d = it.next()?.parse().ok().filter(|d| (1..=31).contains(d))?;
    (s.len() == 10).then(|| days_from_civil(y, m, d))
}

pub fn day_string(days: i64) -> String {
    let (y, m, d) = civil(days);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_round_trip() {
        for d in [-719_162, -1, 0, 59, 11_016, 20_000, 20_454, 60_000] {
            let (y, m, dd) = civil(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
        assert_eq!(parse_day("1970-01-01"), Some(0));
        assert_eq!(day_string(parse_day("2024-02-29").unwrap()), "2024-02-29");
        assert_eq!(parse_day("2024-13-01"), None);
        assert_eq!(parse_day(""), None);
    }

    #[test]
    fn weeks_and_months() {
        assert_eq!(weekday(0), 3); // a Thursday
        assert_eq!(weekday(parse_day("2026-12-21").unwrap()), 0);
        let d = parse_day("2026-12-23").unwrap();
        assert_eq!(day_string(month_start(d)), "2026-12-01");
        assert_eq!(day_string(next_month(d)), "2027-01-01");
    }
}
