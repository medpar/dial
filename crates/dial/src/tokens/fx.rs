//! The euro reference rate published by the European Central Bank.

use super::dir;
use crate::ctx::Ctx;
use crate::time::{Time, HOUR};
use crate::{fsutil, httpx};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const FEED: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Fx {
    pub date: String,
    pub usd_per_eur: f64,
    #[serde(rename = "fetched_at")]
    pub fetched: Time,
    #[serde(rename = "tried_at")]
    pub tried: Time,
}

/// The cached rate, refreshed at most every 12 hours when `network` allows it.
pub fn load(network: bool) -> Option<Fx> {
    let path = dir().join("fx.json");
    let mut fx: Fx = fsutil::read_json(&path).unwrap_or_default();
    let older = |t: &Time, hours: i64| t.elapsed() > (hours * HOUR) as f64;
    // Offline, a failed download waits an hour before the next try instead of
    // holding up every dashboard load.
    if network && older(&fx.fetched, 12) && older(&fx.tried, 1) {
        match fetch() {
            Ok(fresh) => fx = fresh,
            Err(_) => fx.tried = Time::now(),
        }
        let _ = fsutil::write_json(&path, &fx, 0o600);
    }
    Some(fx).filter(|fx| fx.usd_per_eur > 0.0)
}

fn fetch() -> Result<Fx> {
    let xml = httpx::download(&Ctx::background(), FEED, Duration::from_secs(6))?;
    let (date, usd_per_eur) =
        parse(&String::from_utf8_lossy(&xml)).ok_or_else(|| anyhow!("no USD rate in ECB feed"))?;
    Ok(Fx {
        date,
        usd_per_eur,
        fetched: Time::now(),
        ..Fx::default()
    })
}

/// Reads the feed's `<Cube time='…'>` and `<Cube currency='USD' rate='…'/>`.
fn parse(xml: &str) -> Option<(String, f64)> {
    let cubes = || {
        xml.split("<Cube")
            .skip(1)
            .filter_map(|t| t.split('>').next())
    };
    let date = cubes().find_map(|tag| attribute(tag, "time"))?;
    let usd = cubes().find(|tag| attribute(tag, "currency") == Some("USD"))?;
    let rate = attribute(usd, "rate")?.parse().ok().filter(|r| *r > 0.0)?;
    Some((date.into(), rate))
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let value = tag
        .split_whitespace()
        .find_map(|a| a.strip_prefix(name)?.strip_prefix('='))?;
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    value[1..].split(quote).next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecb_feed() {
        let feed = |usd: &str| {
            format!(
                "<?xml version=\"1.0\"?>\n<gesmes:Envelope><Cube>\n\t<Cube time='2026-12-22'>\n\t\t<Cube currency='JPY' rate='171.2'/>\n{usd}\t</Cube></Cube></gesmes:Envelope>"
            )
        };
        assert_eq!(
            parse(&feed("<Cube currency='USD' rate='1.1712'/>")),
            Some(("2026-12-22".into(), 1.1712))
        );
        assert_eq!(
            parse(&feed("<Cube rate=\"1.2\" currency=\"USD\" />")),
            Some(("2026-12-22".into(), 1.2))
        );
        assert_eq!(parse(&feed("")), None);
        assert_eq!(parse("<html>offline</html>"), None);
    }
}
