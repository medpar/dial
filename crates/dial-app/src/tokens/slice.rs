//! The dashboard's questions: one range, filter and grouping of the facts.

use super::format as tf;
use super::model::*;
use crate::cal;
use crate::fmt::plural;
use crate::sys;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Choices offered in a menu, with the name they are saved under.
macro_rules! choices {
    ($name:ident { $($variant:ident = $id:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn id(self) -> &'static str {
                match self { $($name::$variant => $id),+ }
            }

            pub fn parse(s: &str) -> Option<$name> {
                Self::ALL.iter().copied().find(|v| v.id() == s)
            }
        }
    };
}

choices!(Range { Today = "today", Week = "week", Month = "month", Quarter = "quarter", Year = "year", All = "all" });
choices!(Group { Provider = "provider", Model = "model", Account = "account", App = "app", Machine = "machine", Project = "project" });
choices!(Metric { Tokens = "tokens", Cost = "cost" });

impl Range {
    pub fn title(self) -> &'static str {
        match self {
            Range::Today => "Today",
            Range::Week => "7 days",
            Range::Month => "30 days",
            Range::Quarter => "90 days",
            Range::Year => "12 months",
            Range::All => "All time",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Range::Today => "Today",
            Range::Week => "7D",
            Range::Month => "30D",
            Range::Quarter => "90D",
            Range::Year => "12M",
            Range::All => "All",
        }
    }

    pub fn length(self) -> Option<i64> {
        match self {
            Range::Today => Some(1),
            Range::Week => Some(7),
            Range::Month => Some(30),
            Range::Quarter => Some(90),
            Range::Year => Some(365),
            Range::All => None,
        }
    }

    pub fn comparison(self) -> &'static str {
        match self {
            Range::Today => "vs yesterday",
            Range::Week => "vs previous 7 days",
            Range::Month => "vs previous 30 days",
            Range::Quarter => "vs previous 90 days",
            Range::Year => "vs previous 12 months",
            Range::All => "",
        }
    }
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::Provider => "Provider",
            Group::Model => "Model",
            Group::Account => "Account",
            Group::App => "App",
            Group::Machine => "Machine",
            Group::Project => "Project",
        }
    }

    pub fn of(self, f: &Fact) -> usize {
        match self {
            Group::Provider => f.platform,
            Group::Model => f.model,
            Group::Account => f.account,
            Group::App => f.app,
            Group::Machine => f.machine,
            Group::Project => f.project,
        }
    }

    /// Hours carry no model or project.
    pub fn of_hour(self, h: &Hour) -> Option<usize> {
        match self {
            Group::Provider => Some(h.platform),
            Group::App => Some(h.app),
            Group::Machine => Some(h.machine),
            Group::Account => Some(h.account),
            Group::Model | Group::Project => None,
        }
    }

    pub fn has_hours(self) -> bool {
        !matches!(self, Group::Model | Group::Project)
    }
}

impl Metric {
    pub fn title(self) -> &'static str {
        match self {
            Metric::Tokens => "Tokens",
            Metric::Cost => "Cost",
        }
    }

    pub fn of(self, tokens: i64, cost: i64) -> f64 {
        match self {
            Metric::Tokens => tokens as f64,
            Metric::Cost => cost as f64 / 1e6,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Filter {
    pub platform: Option<usize>,
    pub account: Option<usize>,
    pub machine: Option<usize>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        *self == Filter::default()
    }

    fn allows(&self, platform: usize, account: usize, machine: usize) -> bool {
        self.platform.is_none_or(|p| p == platform)
            && self.account.is_none_or(|a| a == account)
            && self.machine.is_none_or(|m| m == machine)
    }

    fn fact(&self, f: &Fact) -> bool {
        self.allows(f.platform, f.account, f.machine)
    }

    fn hour(&self, h: &Hour) -> bool {
        self.allows(h.platform, h.account, h.machine)
    }

    fn session(&self, s: &Session) -> bool {
        self.allows(s.platform, s.account, s.machine)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Agg {
    pub tokens: i64,
    /// USD millionths
    pub cost: i64,
    pub requests: i64,
    pub input: i64,
    pub cache_write: i64,
    pub cache_read: i64,
    pub output: i64,
    pub reasoning: i64,
}

impl Agg {
    pub fn add(&mut self, f: &Fact) {
        self.tokens += f.tokens();
        self.cost += f.cost;
        self.requests += f.requests;
        self.input += f.input;
        self.cache_write += f.cache_write;
        self.cache_read += f.cache_read;
        self.output += f.output;
        self.reasoning += f.reasoning;
    }

    pub fn value(&self, m: Metric) -> f64 {
        m.of(self.tokens, self.cost)
    }

    pub fn usd(&self) -> f64 {
        self.cost as f64 / 1e6
    }

    /// Share of prompt tokens served from cache.
    pub fn cache_hit_rate(&self) -> Option<f64> {
        let prompt = self.input + self.cache_write + self.cache_read;
        (prompt > 0).then(|| self.cache_read as f64 / prompt as f64)
    }
}

/// Who a band of color stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SeriesId {
    Entity(usize),
    /// Everything beyond the colored few.
    Other,
    /// Hourly totals that can't be split by the chosen grouping.
    All,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub id: SeriesId,
    pub name: String,
    /// Color slot 0…7; nothing for Other.
    pub slot: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Hour,
    Day,
    Week,
    Month,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    /// First day, and the day after the last.
    pub start: i64,
    pub end: i64,
    pub hour: i64,
    pub values: BTreeMap<SeriesId, f64>,
    pub total: f64,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub id: usize,
    pub name: String,
    pub detail: Option<String>,
    pub agg: Agg,
    pub slot: Option<usize>,
}

pub struct Insight {
    pub symbol: &'static str,
    pub title: &'static str,
    pub value: String,
    pub detail: Option<String>,
}

/// Everything the dashboard shows for one range, filter and grouping.
pub struct Slice {
    pub range: Range,
    pub metric: Metric,
    /// First and last day, counted from the dashboard's first.
    pub start: i64,
    pub end: i64,
    pub totals: Agg,
    pub previous: Option<Agg>,
    pub active_days: usize,
    pub series: Vec<Series>,
    pub buckets: Vec<Bucket>,
    pub unit: Unit,
    pub rows: Vec<Row>,
    /// Monday first × hour of the day.
    pub hour_grid: [[f64; 24]; 7],
    pub sessions: Vec<Session>,
    pub session_count: usize,
    pub cache_savings_usd: f64,
    pub unpriced_tokens: i64,
}

/// A provider keeps its color in every view: Codex blue, Claude orange,
/// Antigravity aqua, Gemini yellow.
fn provider_slot(id: &str) -> Option<usize> {
    ["codex", "claude", "antigravity", "gemini"]
        .iter()
        .position(|p| *p == id)
}

fn descending(a: f64, b: f64) -> std::cmp::Ordering {
    b.total_cmp(&a)
}

impl Dashboard {
    pub fn first(&self) -> i64 {
        cal::parse_day(&self.first_day).unwrap_or(0)
    }

    /// The calendar day at an offset from the first.
    pub fn day(&self, offset: i64) -> i64 {
        self.first() + offset
    }

    pub fn today_offset(&self) -> i64 {
        (self.days - 1).max(0)
    }

    pub fn name(&self, g: Group, i: usize) -> String {
        let n = match g {
            Group::Provider => self.platforms.get(i).map(|p| p.name.as_str()),
            Group::App => self.apps.get(i).map(|a| a.name.as_str()),
            Group::Machine => self.machines.get(i).map(|m| {
                if !m.remote && m.id == "local" {
                    "This Mac"
                } else {
                    &m.name
                }
            }),
            Group::Account => self.accounts.get(i).map(|a| a.label.as_str()),
            Group::Model => self.models.get(i).map(|m| m.name.as_str()),
            Group::Project => Some(
                self.projects
                    .get(i)
                    .map(|p| p.name.as_str())
                    .filter(|n| !n.is_empty())
                    .unwrap_or("No project"),
            ),
        };
        n.unwrap_or("?").to_string()
    }

    pub fn platform_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.platforms
            .iter()
            .find(|p| p.id == id)
            .map_or(id, |p| &p.name)
    }

    fn detail(&self, g: Group, i: usize) -> Option<String> {
        let known = |id: &str| {
            self.platforms
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
        };
        match g {
            Group::Account => {
                let a = self.accounts.get(i)?;
                let alias = a.alias.clone().filter(|s| !s.is_empty() && *s != a.label);
                let parts = [
                    known(&a.platform),
                    alias,
                    crate::fmt::plan(a.plan.as_deref()),
                ];
                Some(parts.into_iter().flatten().collect::<Vec<_>>().join(" · "))
            }
            Group::App => known(&self.apps.get(i)?.platform),
            Group::Model => {
                let m = self.models.get(i)?;
                if !m.priced {
                    return Some("No public price".into());
                }
                let (input, output) = (m.input_price?, m.output_price?);
                Some(format!(
                    "${} in · ${} out per MTok",
                    tf::price(input),
                    tf::price(output)
                ))
            }
            Group::Project => self.projects.get(i)?.paths.first().map(|p| tilde(p)),
            Group::Machine => {
                let m = self.machines.get(i)?;
                Some(if m.remote {
                    "Server".into()
                } else if m.id == "cloud" {
                    "Provider API".into()
                } else {
                    m.name.clone()
                })
            }
            Group::Provider => None,
        }
    }

    fn bounds(&self, r: Range) -> (i64, i64) {
        let end = self.today_offset();
        (r.length().map_or(0, |len| (end - len + 1).max(0)), end)
    }

    pub fn slice(&self, range: Range, group: Group, metric: Metric, filter: Filter) -> Slice {
        let (start, end) = self.bounds(range);
        let mut totals = Agg::default();
        let mut unpriced_tokens = 0;
        let mut cache_savings_usd = 0.0;

        // Color follows the entity: ranked over all time, so changing the
        // range never repaints a series.
        let mut all_time: BTreeMap<usize, i64> = BTreeMap::new();
        let mut by_entity: BTreeMap<usize, Agg> = BTreeMap::new();
        let mut active = BTreeSet::new();
        let mut before = Agg::default();
        let before_start = range.length().map(|len| start - len);
        for f in self.facts.iter().filter(|f| filter.fact(f)) {
            let id = group.of(f);
            *all_time.entry(id).or_default() += f.tokens();
            if (start..=end).contains(&f.day) {
                totals.add(f);
                by_entity.entry(id).or_default().add(f);
                active.insert(f.day);
                if let Some(m) = self.models.get(f.model) {
                    if let (Some(input), Some(cached)) = (m.input_price, m.cache_read_price) {
                        cache_savings_usd += f.cache_read as f64 * (input - cached).max(0.0) / 1e6;
                    }
                    if !m.priced {
                        unpriced_tokens += f.tokens();
                    }
                }
            } else if before_start.is_some_and(|b| (b..start).contains(&f.day)) {
                before.add(f);
            }
        }
        let previous = before_start.filter(|b| *b >= 0).map(|_| before);

        let slots: HashMap<usize, usize> = if group == Group::Provider {
            let slot = |(i, p): (usize, &Platform)| Some((i, provider_slot(&p.id)?));
            self.platforms.iter().enumerate().filter_map(slot).collect()
        } else {
            let mut ranked: Vec<_> = all_time.into_iter().filter(|e| e.1 > 0).collect();
            ranked.sort_by_key(|(id, n)| (std::cmp::Reverse(*n), *id));
            ranked
                .iter()
                .take(7)
                .enumerate()
                .map(|(slot, e)| (e.0, slot))
                .collect()
        };
        let series_of = |id: usize| match slots.contains_key(&id) {
            true => SeriesId::Entity(id),
            false => SeriesId::Other,
        };
        let describe = |id: SeriesId| match id {
            SeriesId::Entity(i) => Series {
                id,
                name: self.name(group, i),
                slot: slots.get(&i).copied(),
            },
            SeriesId::Other => Series {
                id,
                name: "Other".into(),
                slot: None,
            },
            SeriesId::All => Series {
                id,
                name: "All".into(),
                slot: Some(0),
            },
        };

        let mut rows: Vec<Row> = by_entity
            .into_iter()
            .filter(|(_, a)| a.tokens > 0 || a.cost > 0)
            .map(|(id, agg)| Row {
                id,
                name: self.name(group, id),
                detail: self.detail(group, id),
                agg,
                slot: slots.get(&id).copied(),
            })
            .collect();
        rows.sort_by(|a, b| {
            descending(a.agg.value(metric), b.agg.value(metric))
                .then(b.agg.tokens.cmp(&a.agg.tokens))
        });

        // Colored entities in range, bottom slot first, then Other.
        let present: BTreeSet<SeriesId> = rows.iter().map(|r| series_of(r.id)).collect();
        let mut series: Vec<Series> = present.into_iter().map(describe).collect();
        series.sort_by_key(|s| s.slot.unwrap_or(99));

        let in_range = |h: &&Hour| (start..=end).contains(&h.day) && filter.hour(h) && h.hour < 24;
        let (unit, buckets) = if range == Range::Today {
            let day = self.day(end);
            let mut buckets: Vec<Bucket> = (0..24)
                .map(|hour| Bucket {
                    start: day,
                    end: day + 1,
                    hour,
                    values: BTreeMap::new(),
                    total: 0.0,
                })
                .collect();
            for h in self.hours.iter().filter(in_range) {
                let key = group.of_hour(h).map_or(SeriesId::All, series_of);
                put(&mut buckets[h.hour], key, metric.of(h.tokens, h.cost));
            }
            if !group.has_hours() {
                series = vec![describe(SeriesId::All)];
            }
            (Unit::Hour, buckets)
        } else {
            let unit = match end - start + 1 {
                ..=120 => Unit::Day,
                121..=400 => Unit::Week,
                _ => Unit::Month,
            };
            // Every bucket in range exists, empty or not, so gaps show as gaps.
            let mut buckets: Vec<Bucket> = Vec::new();
            let mut bucket_of = Vec::new();
            for d in start..=end {
                let from = unit.start(self.day(d));
                if buckets.last().is_none_or(|b| b.start != from) {
                    let end = unit.end(from);
                    buckets.push(Bucket {
                        start: from,
                        end,
                        hour: 0,
                        values: BTreeMap::new(),
                        total: 0.0,
                    });
                }
                bucket_of.push(buckets.len() - 1);
            }
            for f in self
                .facts
                .iter()
                .filter(|f| (start..=end).contains(&f.day) && filter.fact(f))
            {
                let b = &mut buckets[bucket_of[(f.day - start) as usize]];
                put(b, series_of(group.of(f)), metric.of(f.tokens(), f.cost));
            }
            (unit, buckets)
        };

        let mut hour_grid = [[0.0; 24]; 7];
        for h in self.hours.iter().filter(in_range) {
            hour_grid[cal::weekday(self.day(h.day))][h.hour] += metric.of(h.tokens, h.cost);
        }

        let since = (self.day(start) * 86_400 - sys_offset()) as f64;
        let mut sessions: Vec<Session> = self
            .sessions
            .iter()
            .filter(|s| filter.session(s) && s.end as f64 >= since)
            .cloned()
            .collect();
        sessions.sort_by_key(|s| {
            std::cmp::Reverse(if metric == Metric::Cost {
                s.cost_micros
            } else {
                s.tokens
            })
        });
        let session_count = sessions.len();
        sessions.truncate(8);

        Slice {
            range,
            metric,
            start,
            end,
            totals,
            previous,
            active_days: active.len(),
            series,
            buckets,
            unit,
            rows,
            hour_grid,
            sessions,
            session_count,
            cache_savings_usd,
            unpriced_tokens,
        }
    }

    /// Daily totals over every day, for the calendar.
    pub fn daily(&self, metric: Metric, filter: Filter) -> Vec<f64> {
        let mut out = vec![0.0; self.days.max(1) as usize];
        for f in self.facts.iter().filter(|f| filter.fact(f)) {
            if let Some(v) = usize::try_from(f.day).ok().and_then(|d| out.get_mut(d)) {
                *v += metric.of(f.tokens(), f.cost);
            }
        }
        out
    }

    pub fn today_total(&self) -> Agg {
        let mut a = Agg::default();
        for f in self.facts.iter().filter(|f| f.day == self.today_offset()) {
            a.add(f);
        }
        a
    }

    // Money

    fn eur_rate(&self) -> Option<f64> {
        self.usd_per_eur.filter(|r| *r > 0.0)
    }

    /// USD in the display currency.
    pub fn money(&self, usd: f64) -> f64 {
        match self.eur_rate() {
            Some(r) if self.currency == "EUR" => usd / r,
            _ => usd,
        }
    }

    pub fn usd(&self, amount: f64, currency: &str) -> f64 {
        match self.eur_rate() {
            Some(r) if currency.eq_ignore_ascii_case("EUR") => amount * r,
            _ => amount,
        }
    }

    pub fn symbol(&self) -> &'static str {
        if self.currency == "EUR" {
            "€"
        } else {
            "$"
        }
    }

    /// What subscriptions cost over a range of days, prorated by day.
    pub fn subscription_usd(&self, start: i64, end: i64, account: Option<usize>) -> f64 {
        let (lo, hi) = (self.day(start), self.day(end + 1));
        self.subscriptions
            .iter()
            .filter(|s| account.is_none_or(|a| s.account == a))
            .filter_map(|s| {
                let since = cal::parse_day(&s.since)?;
                let until = s
                    .until
                    .as_deref()
                    .and_then(cal::parse_day)
                    .map_or(hi, |d| d + 1);
                let days = hi.min(until) - lo.max(since);
                (days > 0).then(|| self.usd(s.price, &s.currency) * days as f64 / 30.4375)
            })
            .sum()
    }

    /// Plans being paid for now, per month.
    pub fn monthly_usd(&self) -> f64 {
        self.subscriptions
            .iter()
            .filter(|s| s.until.as_deref().unwrap_or("9999") >= self.today.as_str())
            .map(|s| self.usd(s.price, &s.currency))
            .sum()
    }

    /// Insights over the whole history.
    pub fn insights(&self, filter: Filter) -> Vec<Insight> {
        let mut out = Vec::new();
        let daily = self.daily(Metric::Tokens, filter);
        let cost = self.daily(Metric::Cost, filter);
        // The first of equal days wins.
        let peak = daily
            .iter()
            .enumerate()
            .rev()
            .max_by(|a, b| a.1.total_cmp(b.1));
        if let Some((i, v)) = peak.filter(|p| *p.1 > 0.0) {
            out.push(Insight {
                symbol: "flame",
                title: "Busiest day",
                value: tf::tokens(*v as i64),
                detail: Some(format!(
                    "{} · {}",
                    tf::day_long(self.day(i as i64)),
                    tf::money(self, cost[i])
                )),
            });
        }
        let (current, longest) = streaks(&daily);
        if longest > 0 {
            let days = |n: usize| format!("{n} day{}", plural(n));
            out.push(Insight {
                symbol: "calendar",
                title: "Current streak",
                value: days(current),
                detail: Some(format!("Longest {}", days(longest))),
            });
        }
        // Month to date and a straight-line projection.
        let today = self.day(self.today_offset());
        let month = cal::month_start(today);
        let from = (month - self.first()).max(0);
        let spent: f64 = cost.iter().skip(from as usize).sum();
        if spent > 0.0 {
            let elapsed = (self.today_offset() - from + 1).max(1) as f64;
            let length = (cal::next_month(today) - month) as f64;
            out.push(Insight {
                symbol: "chart.line.uptrend.xyaxis",
                title: "This month at API prices",
                value: tf::money(self, spent),
                detail: Some(format!(
                    "On track for {}",
                    tf::money(self, spent / elapsed * length)
                )),
            });
        }
        out
    }

    /// Insights about the chosen range.
    pub fn slice_insights(&self, s: &Slice, filter: Filter) -> Vec<Insight> {
        let mut out = Vec::new();
        let range = s.range.title();
        if s.cache_savings_usd > 0.0 {
            out.push(Insight {
                symbol: "bolt",
                title: "Saved by prompt caching",
                value: tf::money(self, s.cache_savings_usd),
                detail: Some(format!(
                    "Cache reads vs. full input price, {}",
                    range.to_lowercase()
                )),
            });
        }
        let models = self.slice(s.range, Group::Model, Metric::Tokens, filter);
        if let Some(top) = models.rows.first().filter(|_| s.totals.tokens > 0) {
            let share = top.agg.tokens as f64 / s.totals.tokens as f64;
            out.push(Insight {
                symbol: "cpu",
                title: "Most used model",
                value: top.name.clone(),
                detail: Some(format!(
                    "{} of tokens, {}",
                    tf::percent(share),
                    range.to_lowercase()
                )),
            });
        }
        if let Some((day, hour)) = busiest_hour(&s.hour_grid) {
            out.push(Insight {
                symbol: "clock",
                title: "Busiest hour",
                value: format!("{} {hour:02}:00", sys::weekday_name(day, false)),
                detail: Some(range.into()),
            });
        }
        if s.unpriced_tokens > 0 {
            out.push(Insight {
                symbol: "questionmark.circle",
                title: "Without a public price",
                value: tf::tokens(s.unpriced_tokens),
                detail: Some("Counted in tokens, not in cost".into()),
            });
        }
        out
    }
}

fn put(b: &mut Bucket, key: SeriesId, v: f64) {
    *b.values.entry(key).or_default() += v;
    b.total += v;
}

impl Unit {
    fn start(self, day: i64) -> i64 {
        match self {
            Unit::Hour | Unit::Day => day,
            Unit::Week => day - (cal::weekday(day) as i64 - sys::first_weekday()).rem_euclid(7),
            Unit::Month => cal::month_start(day),
        }
    }

    fn end(self, start: i64) -> i64 {
        match self {
            Unit::Hour | Unit::Day => start + 1,
            Unit::Week => start + 7,
            Unit::Month => cal::next_month(start),
        }
    }
}

/// (current, longest) runs of days with usage. Today may not have started.
fn streaks(daily: &[f64]) -> (usize, usize) {
    let mut longest = 0;
    let mut run = 0;
    for v in daily {
        run = if *v > 0.0 { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let skip = usize::from(daily.last() == Some(&0.0));
    let current = daily
        .iter()
        .rev()
        .skip(skip)
        .take_while(|v| **v > 0.0)
        .count();
    (current, longest)
}

/// (weekday, hour) with the most, or nothing when there is no usage.
pub fn busiest_hour(grid: &[[f64; 24]; 7]) -> Option<(usize, usize)> {
    let mut best = (0, 0, 0.0);
    for (d, row) in grid.iter().enumerate() {
        for (h, v) in row.iter().enumerate() {
            if *v > best.2 {
                best = (d, h, *v);
            }
        }
    }
    (best.2 > 0.0).then_some((best.0, best.1))
}

/// `/Users/me/code` → `~/code`
fn tilde(path: &str) -> String {
    let home = crate::client::home();
    match path.strip_prefix(&home) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Seconds the Mac's clock is ahead of UTC.
fn sys_offset() -> i64 {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm.tm_gmtoff
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Two providers, three models and four days ending Wed 2026-12-23.
    fn dash() -> Dashboard {
        let fact = |day: i64, platform: i64, account: i64, model: i64, tokens: i64, cost: i64| {
            json!([
                day,
                platform,
                0,
                0,
                account,
                model,
                0,
                0,
                1,
                tokens / 2,
                0,
                tokens / 2,
                0,
                0,
                cost
            ])
        };
        serde_json::from_value(json!({
            "currency": "USD", "usd_per_eur": 2.0, "today": "2026-12-23", "first_day": "2026-12-20", "days": 4,
            "platforms": [{"id": "claude", "name": "Claude"}, {"id": "codex", "name": "Codex"}],
            "apps": [{"name": "CLI", "platform": "claude"}],
            "machines": [{"id": "local", "name": "studio", "remote": false}],
            "accounts": [
                {"id": "a", "platform": "claude", "label": "Work", "alias": "w@x.io", "plan": "max 5x", "known": true},
                {"id": "b", "platform": "codex", "label": "Home", "known": true}
            ],
            "models": [
                {"name": "Big", "priced": true, "input_price": 5.0, "output_price": 25.0, "cache_read_price": 0.5},
                {"name": "Free", "priced": false},
                {"name": "Code", "priced": true, "input_price": 1.25, "output_price": 10.0}
            ],
            "projects": [{"name": ""}],
            "facts": [
                fact(0, 0, 0, 0, 2_000_000, 5_000_000), fact(1, 1, 1, 2, 400, 10),
                fact(2, 0, 0, 0, 1_000_000, 2_000_000), fact(3, 0, 0, 1, 600, 0), fact(3, 1, 1, 2, 1000, 3_000_000)
            ],
            "hours": [[3, 9, 0, 0, 0, 0, 600, 0, 1], [3, 14, 1, 0, 0, 1, 1000, 3_000_000, 1]],
            "sessions": [],
            "recent": {
                "last_hour": {"tokens": 0, "cost_micros": 0, "requests": 0},
                "last_5h": {"tokens": 0, "cost_micros": 0, "requests": 0}, "per_minute": null
            },
            "totals": {"tokens": 3_002_000, "active_days": 4},
            "subscriptions": [
                {"account": 0, "name": "Max", "price": 100.0, "currency": "EUR", "since": "2026-12-22"},
                {"account": 1, "name": "Plus", "price": 20.0, "currency": "USD", "since": "2026-01-01", "until": "2026-12-20"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn today_splits_by_hour() {
        let s = dash().slice(
            Range::Today,
            Group::Provider,
            Metric::Tokens,
            Filter::default(),
        );
        assert_eq!(
            (s.start, s.end, s.buckets.len(), s.unit),
            (3, 3, 24, Unit::Hour)
        );
        assert_eq!(s.totals.tokens, 1600);
        assert_eq!(s.previous.unwrap().tokens, 1_000_000);
        assert_eq!(s.buckets[9].values[&SeriesId::Entity(0)], 600.0);
        assert_eq!(s.buckets[14].total, 1000.0);
        // Codex is blue (slot 0) and Claude orange (slot 1), whoever leads.
        assert_eq!(
            s.series
                .iter()
                .map(|s| (s.name.as_str(), s.slot))
                .collect::<Vec<_>>(),
            [("Codex", Some(0)), ("Claude", Some(1))]
        );
        assert_eq!(s.unpriced_tokens, 600);
        assert_eq!(s.hour_grid[2][14], 1000.0); // Wednesday
    }

    #[test]
    fn today_by_model_has_one_band() {
        let s = dash().slice(
            Range::Today,
            Group::Model,
            Metric::Tokens,
            Filter::default(),
        );
        assert_eq!(s.series.len(), 1);
        assert_eq!(s.series[0].id, SeriesId::All);
        assert_eq!(s.buckets[9].values[&SeriesId::All], 600.0);
        assert_eq!(s.rows.len(), 2);
    }

    #[test]
    fn rows_rank_by_the_chosen_measure() {
        let d = dash();
        let names = |m| {
            let s = d.slice(Range::Today, Group::Account, m, Filter::default());
            s.rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(Metric::Tokens), ["Home", "Work"]);
        assert_eq!(names(Metric::Cost), ["Home", "Work"]);
        let s = d.slice(
            Range::All,
            Group::Account,
            Metric::Tokens,
            Filter::default(),
        );
        assert_eq!(
            s.rows[0].detail.as_deref(),
            Some("Claude · w@x.io · Max 5x")
        );
        assert_eq!((s.rows[0].slot, s.rows[1].slot), (Some(0), Some(1)));
        assert!(s.previous.is_none());
        assert_eq!((s.buckets.len(), s.unit, s.active_days), (4, Unit::Day, 4));
        // 1.5M cached tokens at $4.50 less each million.
        assert!((s.cache_savings_usd - 6.75).abs() < 1e-9);
    }

    #[test]
    fn a_range_longer_than_history_has_nothing_before_it() {
        let s = dash().slice(
            Range::Week,
            Group::Provider,
            Metric::Tokens,
            Filter::default(),
        );
        assert_eq!((s.start, s.previous), (0, None));
    }

    #[test]
    fn filters_apply_everywhere() {
        let f = Filter {
            platform: Some(1),
            ..Default::default()
        };
        let d = dash();
        let s = d.slice(Range::All, Group::Provider, Metric::Tokens, f);
        assert_eq!((s.totals.tokens, s.rows.len()), (1400, 1));
        assert_eq!(d.daily(Metric::Tokens, f), [0.0, 400.0, 0.0, 1000.0]);
    }

    #[test]
    fn subscriptions_are_prorated() {
        let d = dash();
        // Two days of €100 at $2 a euro, one day of $20.
        let expected = (200.0 * 2.0 + 20.0) / 30.4375;
        assert!((d.subscription_usd(0, 3, None) - expected).abs() < 1e-9);
        assert_eq!(d.monthly_usd(), 200.0);
        assert_eq!(d.subscription_usd(0, 1, Some(0)), 0.0);
    }

    #[test]
    fn insights_read_the_history() {
        let d = dash();
        let all = d.insights(Filter::default());
        assert_eq!(all[0].value, "2.00M");
        assert_eq!(
            (all[1].value.as_str(), all[1].detail.as_deref()),
            ("4 days", Some("Longest 4 days"))
        );
        assert_eq!(all[2].value, "$10.00");
        assert_eq!(all[2].detail.as_deref(), Some("On track for $77.50"));
        assert_eq!(streaks(&[1.0, 1.0, 0.0, 1.0, 0.0]), (1, 2));
        assert_eq!(streaks(&[]), (0, 0));
    }

    #[test]
    fn weeks_start_where_the_mac_says() {
        let wed = cal::parse_day("2026-12-23").unwrap();
        assert_eq!(cal::day_string(Unit::Week.start(wed)), "2026-12-21");
        assert_eq!(
            cal::day_string(Unit::Month.end(Unit::Month.start(wed))),
            "2027-01-01"
        );
    }
}
