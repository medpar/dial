//! Adds records up along every dimension the dashboard shows.

use super::{Labels, Platform, Recent, Session, Totals, Window};
use crate::time::{Time, HOUR, MINUTE};
use crate::tokens::calendar::Zone;
use crate::tokens::models::normalize;
use crate::tokens::pricing::{price_for, Price};
use crate::tokens::record::{Rec, ESTIMATED, FAST, SIDE};
use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

/// Day, platform, app, machine, account, model, project, flags.
pub type FactKey = [i64; 8];
/// Requests, input, cache write, cache read, output, reasoning, cost.
pub type FactSums = [i64; 7];
/// Day, hour, platform, app, machine, account.
pub type HourKey = [i64; 6];
/// Tokens, cost, requests.
pub type HourSums = [i64; 3];

/// Ids in the order they were first seen.
#[derive(Default)]
pub struct Ids {
    index: HashMap<String, usize>,
    pub list: Vec<String>,
}

impl Ids {
    pub fn at(&mut self, id: &str) -> usize {
        if let Some(&i) = self.index.get(id) {
            return i;
        }
        self.index.insert(id.into(), self.list.len());
        self.list.push(id.into());
        self.list.len() - 1
    }
}

struct SessionSums {
    session: Session,
    tokens_by_model: BTreeMap<usize, i64>,
}

pub struct Tally<'a> {
    zone: &'a Zone,
    now: i64,
    pub models: Ids,
    /// By the name in the log: the model's index and price.
    known: HashMap<String, (usize, Option<&'static Price>)>,
    pub facts: HashMap<FactKey, FactSums>,
    pub hours: HashMap<HourKey, HourSums>,
    sessions: HashMap<String, SessionSums>,
    pub recent: Recent,
    pub totals: Totals,
    first: i64,
    last: i64,
}

impl<'a> Tally<'a> {
    pub fn new(zone: &'a Zone, now: i64) -> Tally<'a> {
        Tally {
            zone,
            now,
            models: Ids::default(),
            known: HashMap::new(),
            facts: HashMap::new(),
            hours: HashMap::new(),
            sessions: HashMap::new(),
            recent: Recent {
                per_minute: vec![0; 60],
                ..Recent::default()
            },
            totals: Totals::default(),
            first: 0,
            last: 0,
        }
    }

    fn model(&mut self, name: &str) -> (usize, Option<&'static Price>) {
        if let Some(&known) = self.known.get(name) {
            return known;
        }
        let model = (self.models.at(&normalize(name)), price_for(name));
        self.known.insert(name.into(), model);
        model
    }

    /// Counts a record of `model` and returns its local day.
    pub fn add(&mut self, r: &Rec, model: &str, at: &Labels) -> i64 {
        let (model, price) = self.model(model);
        let (tokens, requests) = (r.total(), r.requests());
        let micros = price.map_or(0, |p| (p.cost(r) * 1e6).round() as i64);
        let day = self.zone.day(r.ts);
        let estimated = r.flags & ESTIMATED != 0;

        let flags = [(ESTIMATED, 1), (SIDE, 2), (FAST, 4)];
        let flags = flags
            .into_iter()
            .filter(|(f, _)| r.flags & f != 0)
            .map(|(_, bit)| bit)
            .sum();
        let [platform, app, machine, account, project] = [
            at.platform_index,
            at.app,
            at.machine,
            at.account,
            at.project,
        ]
        .map(|i| i as i64);
        accumulate(
            &mut self.facts,
            [
                day,
                platform,
                app,
                machine,
                account,
                model as i64,
                project,
                flags,
            ],
            [requests, r.input, r.cw5 + r.cw1, r.cr, r.out, r.rs, micros],
        );
        accumulate(
            &mut self.hours,
            [day, self.zone.hour(r.ts), platform, app, machine, account],
            [tokens, micros, requests],
        );
        self.session(at).add(r, model, micros);

        let t = &mut self.totals;
        t.tokens += tokens;
        t.cost_micros += micros;
        t.requests += requests;
        t.credits += price.map_or(0, |p| p.codex_credits(r).round() as i64);
        if price.is_none() {
            t.unpriced += tokens;
        }
        if estimated {
            t.estimated += tokens;
        }
        if r.ts > 0 {
            self.first = if self.first == 0 {
                r.ts
            } else {
                self.first.min(r.ts)
            };
            self.last = self.last.max(r.ts);
        }
        self.recent
            .add(self.now - r.ts, at.platform, tokens, micros, requests);
        day
    }

    fn session(&mut self, at: &Labels) -> &mut SessionSums {
        if !self.sessions.contains_key(&at.session) {
            let session = Session {
                id: at.session.clone(),
                platform: at.platform_index,
                app: at.app,
                machine: at.machine,
                account: at.account,
                ..Session::default()
            };
            self.sessions.insert(
                at.session.clone(),
                SessionSums {
                    session,
                    tokens_by_model: BTreeMap::new(),
                },
            );
        }
        let s = self.sessions.get_mut(&at.session).expect("just inserted");
        // Subagents and copies of a session may know what its first file didn't.
        if s.session.title.is_empty() {
            s.session.title.clone_from(&at.title);
        }
        if s.session.project == 0 {
            s.session.project = at.project;
        }
        s
    }

    /// Every session, the most recently used first.
    pub fn take_sessions(&mut self) -> Vec<Session> {
        let mut list: Vec<Session> = std::mem::take(&mut self.sessions)
            .into_values()
            .map(|s| {
                // The first of the models with the most tokens.
                let main = s
                    .tokens_by_model
                    .iter()
                    .rev()
                    .max_by_key(|(_, tokens)| **tokens);
                Session {
                    model: main.filter(|(_, t)| **t >= 0).map_or(0, |(m, _)| *m),
                    ..s.session
                }
            })
            .collect();
        list.sort_by(|a, b| b.end.cmp(&a.end).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// The UTC times of the first and last dated records.
    pub fn period(&self) -> Option<(String, String)> {
        (self.first > 0).then(|| {
            (
                Time::from_unix(self.first).rfc3339(),
                Time::from_unix(self.last).rfc3339(),
            )
        })
    }
}

fn accumulate<K: Hash + Eq, const N: usize>(
    sums: &mut HashMap<K, [i64; N]>,
    key: K,
    values: [i64; N],
) {
    let row = sums.entry(key).or_insert([0; N]);
    for (sum, v) in row.iter_mut().zip(values) {
        *sum += v;
    }
}

impl SessionSums {
    fn add(&mut self, r: &Rec, model: usize, micros: i64) {
        let s = &mut self.session;
        if r.ts > 0 && (s.start == 0 || r.ts < s.start) {
            s.start = r.ts;
        }
        s.end = s.end.max(r.ts);
        s.requests += r.requests();
        s.tokens += r.total();
        s.input += r.input;
        s.cache_write += r.cw5 + r.cw1;
        s.cache_read += r.cr;
        s.output += r.out;
        s.cost_micros += micros;
        s.estimated |= r.flags & ESTIMATED != 0;
        *self.tokens_by_model.entry(model).or_default() += r.total();
    }
}

impl Recent {
    fn add(&mut self, age: i64, platform: Platform, tokens: i64, micros: i64, requests: i64) {
        for (hours, window) in [
            (1, &mut self.last_hour),
            (5, &mut self.last_5h),
            (24, &mut self.last_24h),
        ] {
            if age <= hours * HOUR {
                window.add(platform, tokens, micros, requests);
            }
        }
        // Oldest first; a record from the future has no minute.
        let minute = (HOUR - age).div_euclid(MINUTE);
        if let Some(sum) = usize::try_from(minute)
            .ok()
            .and_then(|m| self.per_minute.get_mut(m))
        {
            *sum += tokens;
        }
    }
}

impl Window {
    fn add(&mut self, platform: Platform, tokens: i64, micros: i64, requests: i64) {
        self.tokens += tokens;
        self.cost_micros += micros;
        self.requests += requests;
        *self.by_platform.entry(platform.id()).or_default() += tokens;
    }
}
