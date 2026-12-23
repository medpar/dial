//! Aggregates the local index, the remotes' indexes and official data into
//! everything needed to draw the token dashboard. Usage is added up per day and
//! dimension, so the app can filter and regroup without calling dial again.

mod attribution;
mod project;
mod tally;

pub use attribution::{Account, Subscription};

use super::antigravity::model_name;
use super::calendar::{day_string, Zone};
use super::fx;
use super::models;
use super::official::{Api, Official};
use super::pricing::price_for;
use super::record::{ById, FileEntry, Index, Rec, SessMeta, Source, ESTIMATED};
use super::remote::RemoteCache;
use super::roots::Roots;
use super::settings::Settings;
use super::sqlite;
use crate::gojson::{is_false, is_zero_f64};
use crate::paths;
use crate::state::Config;
use crate::time::{Time, HOUR};
use attribution::{Resolver, Switches};
use project::Projects;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use tally::{Ids, Tally};

#[derive(Clone, Debug, Serialize)]
pub struct Dashboard {
    generated_at: Time,
    timezone: String,
    pub currency: String,
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub usd_per_eur: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    fx_date: String,
    pub today: String,
    pub first_day: String,
    pub days: i64,
    pub platforms: Vec<Named>,
    pub apps: Vec<App>,
    pub machines: Vec<Machine>,
    pub accounts: Vec<Account>,
    pub models: Vec<Model>,
    pub projects: Vec<Project>,
    /// What each column of a `facts` row holds.
    fact_columns: [&'static str; 15],
    pub facts: Vec<Vec<i64>>,
    /// What each column of an `hours` row holds.
    hour_columns: [&'static str; 9],
    hours: Vec<Vec<i64>>,
    pub sessions: Vec<Session>,
    pub recent: Recent,
    pub totals: Totals,
    pub subscriptions: Vec<Subscription>,
    #[serde(skip_serializing_if = "Option::is_none")]
    official: Option<Official>,
    pub sources: Vec<SourceStat>,
    pub remotes: Vec<RemoteStat>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

const FACT_COLUMNS: [&str; 15] = [
    "day",
    "platform",
    "app",
    "machine",
    "account",
    "model",
    "project",
    "flags",
    "requests",
    "input",
    "cache_write",
    "cache_read",
    "output",
    "reasoning",
    "cost_micros",
];
const HOUR_COLUMNS: [&str; 9] = [
    "day",
    "hour",
    "platform",
    "app",
    "machine",
    "account",
    "tokens",
    "cost_micros",
    "requests",
];

/// The columns of a `facts` row. Days count from `first_day`; the other
/// dimensions are positions in the list of the same name.
pub mod column {
    pub const DAY: usize = 0;
    pub const PLATFORM: usize = 1;
    pub const APP: usize = 2;
    pub const MACHINE: usize = 3;
    pub const ACCOUNT: usize = 4;
    pub const MODEL: usize = 5;
    pub const PROJECT: usize = 6;
    /// 1 estimated, 2 subagent, 4 fast mode.
    pub const FLAGS: usize = 7;
    pub const REQUESTS: usize = 8;
    pub const INPUT: usize = 9;
    pub const CACHE_WRITE: usize = 10;
    pub const CACHE_READ: usize = 11;
    pub const OUTPUT: usize = 12;
    pub const REASONING: usize = 13;
    pub const COST: usize = 14;
}

#[derive(Clone, Debug, Serialize)]
pub struct Named {
    id: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct App {
    id: String,
    pub name: String,
    platform: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Machine {
    id: String,
    pub name: String,
    remote: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    vendor: String,
    priced: bool,
    #[serde(skip_serializing_if = "is_false")]
    legacy: bool,
    #[serde(skip_serializing_if = "is_zero_f64")]
    input_price: f64,
    #[serde(skip_serializing_if = "is_zero_f64")]
    output_price: f64,
    #[serde(skip_serializing_if = "is_zero_f64")]
    cache_read_price: f64,
    #[serde(skip_serializing_if = "is_zero_f64")]
    cache_write_price: f64,
    #[serde(skip_serializing_if = "is_false")]
    codex_credits: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Project {
    id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    paths: Vec<String>,
}

/// One conversation or agent thread.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Session {
    pub id: String,
    platform: usize,
    app: usize,
    machine: usize,
    account: usize,
    project: usize,
    pub model: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    start: i64,
    pub end: i64,
    requests: i64,
    pub tokens: i64,
    input: i64,
    cache_write: i64,
    cache_read: i64,
    output: i64,
    pub cost_micros: i64,
    #[serde(skip_serializing_if = "is_false")]
    estimated: bool,
}

/// Usage over a recent period.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Window {
    pub tokens: i64,
    cost_micros: i64,
    requests: i64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    by_platform: BTreeMap<&'static str, i64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Recent {
    pub last_hour: Window,
    pub last_5h: Window,
    last_24h: Window,
    /// Tokens per minute over the last hour, oldest first.
    per_minute: Vec<i64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Totals {
    pub tokens: i64,
    pub cost_micros: i64,
    pub requests: i64,
    pub sessions: usize,
    pub active_days: usize,
    #[serde(rename = "unpriced_tokens")]
    unpriced: i64,
    #[serde(rename = "estimated_tokens")]
    estimated: i64,
    #[serde(rename = "codex_credits")]
    credits: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    first_record: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    last_record: String,
}

/// How much one kind of log on one machine contributed.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SourceStat {
    id: &'static str,
    pub name: &'static str,
    pub machine: String,
    files: usize,
    #[serde(rename = "kept_deleted")]
    gone: usize,
    pub errors: usize,
    records: usize,
    tokens: i64,
    bytes: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    first: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    last: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    roots: Vec<String>,
    /// The first error met.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RemoteStat {
    pub name: String,
    ssh: String,
    #[serde(rename = "synced_at")]
    pub synced: Time,
    pub ok: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    files: usize,
    records: usize,
    #[serde(skip_serializing_if = "is_false")]
    pub disabled: bool,
}

/// Everything a dashboard is made from.
pub struct Input<'a> {
    pub local: &'a Index,
    pub remotes: &'a [RemoteCache],
    pub settings: &'a Settings,
    pub official: Option<Official>,
    pub now: Time,
    pub zone: Zone,
    /// Whether the exchange rate may be refreshed.
    pub network: bool,
}

/// Whose models were used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Claude,
    Codex,
    Antigravity,
    Gemini,
}

impl Platform {
    const ALL: [Platform; 4] = [
        Platform::Claude,
        Platform::Codex,
        Platform::Antigravity,
        Platform::Gemini,
    ];

    fn of(source: Source) -> Platform {
        match source {
            Source::ClaudeCode => Platform::Claude,
            Source::Codex => Platform::Codex,
            Source::Antigravity => Platform::Antigravity,
            Source::Gemini => Platform::Gemini,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Platform::Claude => "claude",
            Platform::Codex => "codex",
            Platform::Antigravity => "antigravity",
            Platform::Gemini => "gemini",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Platform::Claude => "Claude",
            Platform::Codex => "Codex",
            Platform::Antigravity => "Antigravity",
            Platform::Gemini => "Gemini CLI",
        }
    }

    /// The name for an id, which stands for itself when unknown.
    fn name_of(id: &str) -> &str {
        match Platform::ALL.into_iter().find(|p| p.id() == id) {
            Some(p) => p.name(),
            None => id,
        }
    }

    /// The app that wrote a log which doesn't say.
    fn default_app(self) -> &'static str {
        match self {
            Platform::Claude => "claude-code",
            Platform::Codex => "codex-cli",
            Platform::Antigravity => "antigravity-app",
            Platform::Gemini => "gemini-cli",
        }
    }
}

fn app_name(id: &str) -> &str {
    match id {
        "claude-desktop" => "Claude Desktop",
        "claude-cli" => "Claude Code CLI",
        "claude-ide" => "Claude Code IDE",
        "claude-sdk" => "Claude Agent SDK",
        "claude-web" => "Claude Code (web)",
        "claude-code" => "Claude Code",
        "codex-desktop" => "Codex Desktop",
        "codex-cli" => "Codex CLI",
        "codex-ide" => "Codex IDE",
        "codex-exec" => "Codex exec",
        "codex-sdk" => "Codex SDK",
        "codex-chrome" => "Codex for Chrome",
        "codex-other" => "Codex (other)",
        "antigravity-app" => "Antigravity",
        "antigravity-cli" => "Antigravity CLI",
        "gemini-cli" => "Gemini CLI",
        "anthropic-api" => "Anthropic API",
        "openai-api" => "OpenAI API",
        _ => id,
    }
}

/// Where a record is counted, by position in each dimension's list.
struct Labels {
    platform: Platform,
    platform_index: usize,
    app: usize,
    machine: usize,
    account: usize,
    project: usize,
    session: String,
    title: String,
}

/// An index and the machine it describes.
struct Origin<'a> {
    index: &'a Index,
    machine: &'a str,
    /// The account switches a remote sent along.
    switches: Switches<'a>,
}

struct LabelledFile<'a> {
    file: &'a FileEntry,
    origin: &'a Origin<'a>,
    labels: Labels,
    /// What the app's session list says the session ran on.
    model: String,
    /// The account comes from the log or the app's own index.
    strong: bool,
}

impl LabelledFile<'_> {
    /// When the same record appears twice (resumed sessions, SSH sessions
    /// mirrored here and on the host), the copy that sorts first counts:
    /// strongly attributed ones, then the host's own transcript over a partial
    /// mirror of it, then files that still exist.
    fn rank(&self) -> (bool, bool, bool, &str) {
        (
            !self.strong,
            !self.file.ssh_host.is_empty(),
            self.file.gone,
            &self.file.path,
        )
    }
}

/// The dimensions a file is labelled with.
struct Dimensions<'a> {
    resolver: Resolver<'a>,
    platforms: Ids,
    apps: Ids,
    machines: Ids,
    accounts: Ids,
    projects: Projects,
}

impl<'a> Dimensions<'a> {
    fn new(settings: &'a Settings, origins: &[Origin]) -> Dimensions<'a> {
        let mut machines = Ids::default();
        for o in origins {
            machines.at(o.machine);
        }
        Dimensions {
            resolver: Resolver::new(settings),
            platforms: Ids::default(),
            apps: Ids::default(),
            machines,
            accounts: Ids::default(),
            projects: Projects::new(),
        }
    }

    fn labels(&mut self, platform: Platform, app: &str, machine: &str, account: &str) -> Labels {
        Labels {
            platform,
            platform_index: self.platforms.at(platform.id()),
            app: self.apps.at(app),
            machine: self.machines.at(machine),
            account: self.accounts.at(account),
            project: 0,
            session: String::new(),
            title: String::new(),
        }
    }

    fn label<'f>(
        &mut self,
        file: &'f FileEntry,
        origin: &'f Origin<'f>,
        local: &Index,
        recorded_account: &str,
    ) -> LabelledFile<'f> {
        let platform = Platform::of(file.source);
        let meta = session_meta(file, origin, local);
        let ssh_host = if meta.ssh_host.is_empty() {
            &file.ssh_host
        } else {
            &meta.ssh_host
        };
        let machine = if ssh_host.is_empty() {
            origin.machine.to_string()
        } else {
            self.resolver.machine_for_host(ssh_host, origin.machine)
        };
        let first_use = file
            .recs
            .iter()
            .map(|r| r.ts)
            .filter(|ts| *ts > 0)
            .min()
            .unwrap_or(0);
        let (account, strong) = self.resolver.account(
            file,
            recorded_account,
            platform,
            &meta,
            origin.switches,
            first_use,
        );
        let or = |a: &str, b: &str| if a.is_empty() { b } else { a }.to_string();
        let labels = Labels {
            project: self.projects.at(&or(&file.cwd, &meta.cwd)),
            session: format!("{}:{}", platform.id(), file.session),
            title: or(&file.title, &meta.title),
            ..self.labels(
                platform,
                &or(&file.app, platform.default_app()),
                &machine,
                &account,
            )
        };
        LabelledFile {
            file,
            origin,
            labels,
            model: meta.model,
            strong,
        }
    }

    /// Counts the Codex threads that no rollout accounts for (older Codex
    /// versions, or rollouts deleted since): Codex's thread table still knows
    /// the total, which is split like the rest of Codex's usage.
    fn add_threads(
        &mut self,
        tally: &mut Tally,
        origin: &Origin,
        split: CodexSplit,
        seen: &mut HashSet<String>,
    ) {
        // A remote's switches aren't consulted for its threads.
        let switches: Switches = origin.switches.map(|_| &[][..]);
        for (key, m) in origin.index.meta.range("codex:".to_string()..) {
            let Some(thread) = key.strip_prefix("codex:") else {
                break;
            };
            let session = format!("codex:{thread}");
            if m.tokens <= 0 || !seen.insert(session.clone()) {
                continue;
            }
            let ts = if m.created != 0 { m.created } else { m.updated };
            let r = Rec {
                ts,
                flags: ESTIMATED,
                ..split.of(m.tokens)
            };
            let account = if m.account.is_empty() {
                self.resolver
                    .active_at("codex", ts, switches)
                    .unwrap_or_else(|| self.resolver.unattributed(Platform::Codex))
            } else {
                self.resolver.normalize(&m.account)
            };
            let app = match &m.source {
                s if s.contains("vscode") => "codex-ide",
                s if s.contains("exec") => "codex-exec",
                _ => "codex-cli",
            };
            let labels = Labels {
                project: self.projects.at(&m.cwd),
                session,
                title: m.title.clone(),
                ..self.labels(Platform::Codex, app, origin.machine, &account)
            };
            tally.add(
                &r,
                if m.model.is_empty() {
                    "codex-unknown"
                } else {
                    &m.model
                },
                &labels,
            );
        }
    }

    /// Counts the providers' own usage reports as apps of their own.
    fn add_official(&mut self, tally: &mut Tally, official: &Official, zone: &Zone) {
        for (api, history) in official.histories() {
            let (platform, app) = match api {
                Api::Anthropic => (Platform::Claude, "anthropic-api"),
                Api::OpenAi => (Platform::Codex, "openai-api"),
            };
            let org = if history.org.is_empty() {
                format!("{} API", api.name())
            } else {
                history.org.clone()
            };
            for u in &history.usage {
                let Some(day) = super::day_number(&u.day) else {
                    continue;
                };
                let r = Rec {
                    ts: zone.midnight(day) + 12 * HOUR,
                    input: u.input,
                    cw5: u.cw5,
                    cw1: u.cw1,
                    cr: u.cache_read,
                    out: u.output,
                    web: u.web as i32,
                    n: u.requests.max(1) as i32,
                    ..Rec::default()
                };
                if r.total() == 0 {
                    continue;
                }
                let session = format!("{app}:{}", day_string(zone.day(r.ts)));
                let labels = Labels {
                    session,
                    ..self.labels(platform, app, "cloud", &format!("org:{org}"))
                };
                tally.add(&r, &u.model, &labels);
            }
        }
    }
}

/// What the apps' session lists know about a file's session.
fn session_meta(file: &FileEntry, origin: &Origin, local: &Index) -> SessMeta {
    let list = match file.source {
        Source::ClaudeCode => "claude",
        Source::Codex => "codex",
        Source::Antigravity => "ag",
        Source::Gemini => return SessMeta::default(),
    };
    let key = format!("{list}:{}", file.session);
    let meta = origin.index.meta.get(&key).cloned().unwrap_or_default();
    if !meta.account.is_empty() || origin.switches.is_none() {
        return meta;
    }
    // This machine's desktop app lists the sessions it runs over SSH.
    let mut merged = local.meta.get(&key).cloned().unwrap_or_default();
    merged.merge(&meta);
    merged
}

/// How Codex usage divides into uncached input, cache reads and output.
#[derive(Clone, Copy, Default)]
struct CodexSplit {
    input: i64,
    cached: i64,
    output: i64,
}

impl CodexSplit {
    fn add(&mut self, r: &Rec) {
        self.input += r.input + r.cw5;
        self.cached += r.cr;
        self.output += r.out;
    }

    fn of(self, tokens: i64) -> Rec {
        let all = self.input + self.cached + self.output;
        if all <= 0 {
            return Rec {
                input: tokens,
                ..Rec::default()
            };
        }
        let share = |part: i64| (tokens as f64 * part as f64 / all as f64) as i64;
        let (input, cr) = (share(self.input), share(self.cached));
        Rec {
            input,
            cr,
            out: tokens - input - cr,
            ..Rec::default()
        }
    }
}

pub fn build(input: Input) -> Dashboard {
    let zone = &input.zone;
    let mut origins = vec![Origin {
        index: input.local,
        machine: "local",
        switches: None,
    }];
    origins.extend(input.remotes.iter().map(|r| Origin {
        index: r.index(),
        machine: &r.name,
        switches: Some(&r.timeline),
    }));
    let mut dims = Dimensions::new(input.settings, &origins);
    let mut files: Vec<LabelledFile> = Vec::new();
    for origin in &origins {
        // Subagent transcripts carry no account line of their own: they inherit
        // the one their parent session's transcript recorded.
        let mut accounts: HashMap<(Source, &str), &str> = HashMap::new();
        for f in origin
            .index
            .files
            .values()
            .filter(|f| !f.account.is_empty() && !f.session.is_empty())
        {
            accounts.entry((f.source, &f.session)).or_insert(&f.account);
        }
        for f in origin.index.files.values() {
            let inherited = || {
                accounts
                    .get(&(f.source, f.session.as_str()))
                    .copied()
                    .unwrap_or_default()
            };
            let account = if f.account.is_empty() {
                inherited()
            } else {
                &f.account
            };
            files.push(dims.label(f, origin, input.local, account));
        }
    }
    files.sort_by(|a, b| a.rank().cmp(&b.rank()));

    let mut tally = Tally::new(zone, input.now.unix());
    let mut sources = Sources::default();
    let mut seen: HashSet<u64, ById> =
        HashSet::with_capacity_and_hasher(input.local.records(), ById::default());
    let mut codex = CodexSplit::default();
    let mut logged = HashSet::new();
    for f in &files {
        let source = sources.at(f.file, f.origin.machine);
        for r in &f.file.recs {
            if r.id != 0 && !seen.insert(r.id) {
                continue;
            }
            let model = match f.file.source {
                Source::Antigravity => model_name(
                    &r.model,
                    &[&f.origin.index.ag_models, &input.local.ag_models],
                ),
                Source::Codex if r.model.as_ref() == "codex-unknown" && !f.model.is_empty() => {
                    (&f.model).into()
                }
                _ => r.model.as_ref().into(),
            };
            let day = tally.add(r, &model, &f.labels);
            source.add(r, day);
            if f.file.source == Source::Codex {
                codex.add(r);
            }
        }
        if !f.file.recs.is_empty() {
            logged.insert(f.labels.session.clone());
        }
    }
    drop(files);
    for origin in &origins {
        dims.add_threads(&mut tally, origin, codex, &mut logged);
    }
    if let Some(official) = &input.official {
        dims.add_official(&mut tally, official, zone);
    }

    let sessions = tally.take_sessions();
    let today = zone.day(input.now.unix());
    let mut days: Vec<i64> = tally.facts.keys().map(|k| k[column::DAY]).collect();
    days.sort_unstable();
    days.dedup();
    let first_day = days.first().map_or(today, |d| today.min(*d));
    let mut first_use: HashMap<i64, i64> = HashMap::new();
    for k in tally.facts.keys() {
        let day = first_use.entry(k[column::ACCOUNT]).or_insert(i64::MAX);
        *day = k[column::DAY].min(*day);
    }
    let period = tally.period().unwrap_or_default();
    let totals = Totals {
        sessions: sessions.len(),
        active_days: days.len(),
        first_record: period.0,
        last_record: period.1,
        ..tally.totals
    };

    let Dimensions {
        resolver,
        platforms,
        apps,
        machines,
        accounts,
        projects,
    } = dims;
    let subscriptions = accounts.list.iter().enumerate().flat_map(|(i, id)| {
        let since = first_use
            .get(&(i as i64))
            .map_or(String::new(), |d| day_string(*d));
        resolver.plans(i, id, &since, zone)
    });
    let rate = fx::load(input.network).unwrap_or_default();
    let mut warnings = Vec::new();
    if sqlite::binary().is_none() {
        warnings
            .push("sqlite3 is not installed: Antigravity conversations and Codex thread titles are skipped.".into());
    }
    Dashboard {
        generated_at: input.now.utc(),
        timezone: zone.name.clone(),
        currency: input.settings.currency.clone(),
        usd_per_eur: rate.usd_per_eur,
        fx_date: rate.date,
        today: day_string(today),
        first_day: day_string(first_day),
        days: today - first_day + 1,
        subscriptions: subscriptions.collect(),
        accounts: accounts
            .list
            .iter()
            .map(|id| resolver.describe(id))
            .collect(),
        platforms: platforms
            .list
            .into_iter()
            .map(|id| Named {
                name: Platform::name_of(&id).into(),
                id,
            })
            .collect(),
        apps: apps.list.into_iter().map(App::new).collect(),
        machines: machines.list.into_iter().map(Machine::new).collect(),
        models: tally.models.list.into_iter().map(Model::new).collect(),
        projects: projects
            .into_list()
            .into_iter()
            .map(|p| Project {
                paths: p.paths(),
                id: p.id,
                name: p.name,
            })
            .collect(),
        fact_columns: FACT_COLUMNS,
        facts: rows(tally.facts, first_day),
        hour_columns: HOUR_COLUMNS,
        hours: rows(tally.hours, first_day),
        sessions,
        recent: tally.recent,
        totals,
        official: input.official,
        sources: sources.into_list(),
        remotes: remote_stats(input.remotes, input.settings),
        warnings,
    }
}

/// Key and sums side by side, in key order, with days counted from `first_day`.
fn rows<const K: usize, const V: usize>(
    sums: HashMap<[i64; K], [i64; V]>,
    first_day: i64,
) -> Vec<Vec<i64>> {
    let mut rows: Vec<Vec<i64>> = sums
        .iter()
        .map(|(k, v)| [&k[..], &v[..]].concat())
        .collect();
    rows.sort_unstable();
    for row in &mut rows {
        row[column::DAY] -= first_day;
    }
    rows
}

impl App {
    fn new(id: String) -> App {
        let platform = match id.split('-').next().unwrap_or_default() {
            "anthropic" => Platform::Claude.id(),
            "openai" => Platform::Codex.id(),
            prefix => prefix,
        };
        App {
            name: app_name(&id).into(),
            platform: platform.into(),
            id,
        }
    }
}

impl Machine {
    fn new(id: String) -> Machine {
        let name = match id.as_str() {
            "local" => {
                let host = paths::hostname();
                let host = host.strip_suffix(".local").unwrap_or(&host);
                let host = host.strip_suffix(".lan").unwrap_or(host);
                if host.is_empty() { "This Mac" } else { host }.to_string()
            }
            "cloud" => "Provider API".into(),
            _ => id.clone(),
        };
        Machine {
            remote: id != "local",
            name,
            id,
        }
    }
}

impl Model {
    fn new(id: String) -> Model {
        let price = price_for(&id);
        let rate = |of: fn(&super::Price) -> f64| price.map_or(0.0, of);
        Model {
            name: models::name(&id),
            vendor: models::vendor(&id),
            priced: price.is_some(),
            legacy: price.is_some_and(|p| p.legacy),
            input_price: rate(|p| p.input),
            output_price: rate(|p| p.output),
            cache_read_price: rate(|p| p.cr),
            cache_write_price: rate(|p| p.cw5),
            codex_credits: price.is_some_and(|p| p.credits.len() == 3),
            id,
        }
    }
}

/// Usage by kind of log and machine.
#[derive(Default)]
struct Sources<'a>(HashMap<(Source, &'a str), SourceSums>);

#[derive(Default)]
struct SourceSums {
    stat: SourceStat,
    /// The first and last day with usage.
    days: Option<(i64, i64)>,
}

impl<'a> Sources<'a> {
    /// The entry `file` counts towards, with the file itself added.
    fn at(&mut self, file: &FileEntry, machine: &'a str) -> &mut SourceSums {
        let sums = self.0.entry((file.source, machine)).or_default();
        let s = &mut sums.stat;
        s.files += 1;
        s.bytes += file.size;
        s.gone += usize::from(file.gone);
        if !file.err.is_empty() {
            s.errors += 1;
            if s.error.is_empty() {
                s.error.clone_from(&file.err);
            }
        }
        sums
    }

    /// This machine's first, then by tokens.
    fn into_list(self) -> Vec<SourceStat> {
        let roots = Roots::discover();
        let mut list: Vec<SourceStat> = self
            .0
            .into_iter()
            .map(|((source, machine), sums)| {
                let days = sums
                    .days
                    .map(|(first, last)| (day_string(first), day_string(last)))
                    .unwrap_or_default();
                SourceStat {
                    id: source.id(),
                    name: source.name(),
                    roots: if machine == "local" {
                        root_paths(&roots, source)
                    } else {
                        Vec::new()
                    },
                    machine: machine.into(),
                    first: days.0,
                    last: days.1,
                    ..sums.stat
                }
            })
            .collect();
        list.sort_by_cached_key(|s| {
            (
                s.machine != "local",
                s.machine.clone(),
                Reverse(s.tokens),
                s.id,
            )
        });
        list
    }
}

impl SourceSums {
    fn add(&mut self, r: &Rec, day: i64) {
        self.stat.records += 1;
        self.stat.tokens += r.total();
        if r.ts > 0 {
            let (first, last) = self.days.unwrap_or((day, day));
            self.days = Some((first.min(day), last.max(day)));
        }
    }
}

/// Where a source is read from, with the home directory shortened to "~".
fn root_paths(roots: &Roots, source: Source) -> Vec<String> {
    let home = paths::home().to_string_lossy().into_owned();
    let tilde = |p: &PathBuf| {
        let p = p.to_string_lossy();
        p.strip_prefix(&home)
            .map_or_else(|| p.to_string(), |rest| format!("~{rest}"))
    };
    match source {
        Source::ClaudeCode => roots.claude.iter().map(tilde).collect(),
        Source::Codex => roots.codex.iter().map(|h| tilde(&h.dir)).collect(),
        Source::Antigravity => roots.antigravity.iter().map(tilde).collect(),
        Source::Gemini => roots.gemini.iter().map(tilde).collect(),
    }
}

fn remote_stats(caches: &[RemoteCache], settings: &Settings) -> Vec<RemoteStat> {
    let stat = |r: crate::state::Remote| {
        let blank = RemoteStat {
            disabled: settings.skip_remotes,
            ..RemoteStat::default()
        };
        let known = match caches.iter().rfind(|c| c.name == r.name) {
            Some(c) => RemoteStat {
                synced: c.synced,
                ok: c.ok,
                message: c.message.clone(),
                files: c.index().files.len(),
                records: c.index().records(),
                ..blank
            },
            None => blank,
        };
        RemoteStat {
            name: r.name,
            ssh: r.ssh,
            ..known
        }
    };
    Config::load().remotes.into_iter().map(stat).collect()
}
