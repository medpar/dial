//! `dial tokens`: every LLM token spent, from the apps' own logs.

use super::{print_json, Opts};
use crate::ctx::Ctx;
use crate::state::Config;
use crate::time::{format_duration, Time, HOUR, MINUTE};
use crate::tokens::{
    self, column, Api, Dashboard, Official, Options, Plan, RemoteCache, Session, Settings, Zone,
};
use crate::vault::Vault;
use crate::{gojson, outln, ui};
use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::json;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::num::{IntErrorKind, ParseIntError};
use std::path::Path;
use std::time::{Duration, Instant};

const USAGE: &str = include_str!("tokens_usage.txt");

pub fn run(mut args: Vec<String>) -> Result<()> {
    let sub = if args.first().is_some_and(|a| !a.starts_with('-')) {
        args.remove(0)
    } else {
        String::new()
    };
    let mut opts = |valued: &[&str]| Opts::parse(std::mem::take(&mut args), valued);
    match sub.as_str() {
        "" => {
            let o = opts(&["days"]);
            if o.json() {
                ui::write_out(&gojson::to_line(&dashboard(&o))?);
            } else {
                summary(&o);
            }
        }
        "sync" | "refresh" => sync(&opts(&[]))?,
        "daily" | "days" => daily(&opts(&["days"]))?,
        "models" | "accounts" | "apps" | "projects" | "machines" | "providers" => {
            breakdown(&sub, &opts(&["days", "limit"]))?
        }
        "sessions" => sessions(&opts(&["days", "limit"]))?,
        "export" | "csv" => export(&opts(&["days", "from", "to"])),
        "prices" | "pricing" => prices(&opts(&[]))?,
        "plan" | "plans" | "subscription" => {
            plan(&opts(&["name", "price", "currency", "since", "until"]))?
        }
        "label" | "alias" => label(&opts(&[]))?,
        "assign" => assign(&opts(&[]))?,
        "settings" => settings(&opts(&["currency", "remotes"]))?,
        "connect" => connect(&opts(&["key"]))?,
        "disconnect" => disconnect(&opts(&[]))?,
        "import-csv" | "import" => import(&opts(&["from", "to"]))?,
        "imports" => imports(&opts(&[]))?,
        "timeline" => print_json(&some_if_any(tokens::timeline()))?,
        "help" => ui::write_out(USAGE),
        _ => {
            eprint!("unknown tokens command {sub:?}\n\n");
            ui::write_out(USAGE);
            std::process::exit(2);
        }
    }
    Ok(())
}

/// Answers a token pull from another machine: a request on stdin, the changed
/// part of this machine's index on stdout.
pub fn serve_remote() -> Result<()> {
    let mut data = Vec::new();
    let _ = std::io::stdin().take(1 << 20).read_to_end(&mut data);
    let req = gojson::from_slice(&data).unwrap_or_default();
    match tokens::serve_remote(&Ctx::background(), &req) {
        Ok(answer) => Ok(std::io::stdout().write_all(&answer)?),
        Err(e) => {
            eprintln!("{}", ui::error_text(&e));
            std::process::exit(1);
        }
    }
}

/// Lists without entries print as `null`.
fn some_if_any<T>(list: Vec<T>) -> Option<Vec<T>> {
    Some(list).filter(|l| !l.is_empty())
}

/// Refreshes the local index (unless --cached) and aggregates it with the
/// remote caches and official data.
fn dashboard(o: &Opts) -> Dashboard {
    let cached = o.has("cached");
    let local = if cached {
        tokens::load_index()
    } else {
        let opts = Options {
            lazy: true,
            ..Options::default()
        };
        tokens::refresh(&Ctx::with_signals(), opts, Duration::from_secs(4)).0
    };
    let settings = Settings::load();
    let remotes = if settings.skip_remotes {
        Vec::new()
    } else {
        RemoteCache::load_all()
    };
    tokens::build(tokens::Input {
        local: &local,
        remotes: &remotes,
        settings: &settings,
        official: Official::load(),
        now: Time::now(),
        zone: Zone::local(),
        network: !cached,
    })
}

fn sync(o: &Opts) -> Result<()> {
    let ctx = Ctx::with_signals();
    let emit = o.emitter();
    let quiet = emit.is_some() || o.json();
    let say = |msg: &str| {
        emit.status(msg);
        if !quiet {
            eprintln!("{}", ui::dim(msg));
        }
    };
    let start = Instant::now();
    // --background is the app's periodic sync: two parser threads, and the
    // providers' APIs at most once an hour.
    let (workers, api_age) = if o.has("background") {
        (2, HOUR as u64)
    } else {
        (0, 0)
    };
    say("Reading local logs");
    let live = !quiet && ui::is_tty();
    let mut shown = None;
    let mut progress = |p: tokens::Progress| {
        if p.phase != "parse" || p.total_bytes == 0 {
            return;
        }
        let pct = 100 * p.bytes / p.total_bytes;
        if shown.replace(pct) == Some(pct) {
            return;
        }
        let msg = format!(
            "Reading local logs · {pct}% ({} of {} files)",
            p.done, p.total
        );
        emit.status_with(&msg, Some(gojson::raw(&p)));
        if live {
            eprint!("\r{}   ", ui::dim(&msg));
        }
    };
    let opts = Options {
        full: o.has("full"),
        workers,
        progress: Some(&mut progress),
        ..Options::default()
    };
    let (idx, res) = tokens::refresh(&ctx, opts, Duration::from_secs(2 * MINUTE as u64));
    if live && shown.is_some() {
        eprintln!();
    }
    // Anything else that went wrong left a usable index.
    if let Err(e) = res.and_then(|()| ctx.check()) {
        if ctx.cancelled() {
            emit.done_err(&ui::error_text(&e));
            return Err(e);
        }
    }

    let mut problems = Vec::new();
    if !Settings::load().skip_remotes && !o.has("no-remotes") {
        for r in &Config::load().remotes {
            say(&format!("Pulling token logs from {}", r.name));
            if let Err(e) = tokens::pull_remote(&ctx, r, Duration::from_secs(4 * MINUTE as u64)) {
                problems.push(format!("{}: {e:#}", r.name));
            }
        }
    }
    if !o.has("no-official") {
        let errors = tokens::sync_official(&ctx, Duration::from_secs(api_age), say);
        problems.extend(errors.iter().map(ui::error_text));
    }
    let (records, files) = (idx.records(), idx.files.len());
    let tenths = (start.elapsed().as_secs_f64() * 10.0).round() as u64;
    let took = format_duration(Duration::from_millis(tenths * 100));
    let msg = format!("Indexed {records} records from {files} files in {took}");
    let result =
        json!({"files": files, "problems": some_if_any(problems.clone()), "records": records});
    if emit.is_some() {
        emit.done_ok(&msg, Some(gojson::raw(&result)));
    } else if o.json() {
        print_json(&result)?;
    } else {
        ui::ok(&msg);
        problems.iter().for_each(|p| ui::warn(p));
    }
    Ok(())
}

// ---- Usage ------------------------------------------------------------------

/// Usage added up over facts.
#[derive(Clone, Default)]
struct Sum {
    tokens: i64,
    cost: i64,
    requests: i64,
    input: i64,
    cache_write: i64,
    cache_read: i64,
    output: i64,
}

impl Sum {
    fn add(&mut self, fact: &[i64]) {
        self.requests += fact[column::REQUESTS];
        self.input += fact[column::INPUT];
        self.cache_write += fact[column::CACHE_WRITE];
        self.cache_read += fact[column::CACHE_READ];
        self.output += fact[column::OUTPUT];
        self.tokens += fact_tokens(fact);
        self.cost += fact[column::COST];
    }

    fn of<'a>(facts: impl IntoIterator<Item = &'a Vec<i64>>) -> Sum {
        facts.into_iter().fold(Sum::default(), |mut sum, f| {
            sum.add(f);
            sum
        })
    }
}

fn fact_tokens(fact: &[i64]) -> i64 {
    fact[column::INPUT]
        + fact[column::CACHE_WRITE]
        + fact[column::CACHE_READ]
        + fact[column::OUTPUT]
}

fn usd(micros: i64) -> f64 {
    micros as f64 / 1e6
}

fn format_tokens(n: i64) -> String {
    let f = n as f64;
    match n {
        1_000_000_000_000.. => format!("{:.2}T", f / 1e12),
        1_000_000_000.. => format!("{:.2}B", f / 1e9),
        1_000_000.. => format!("{:.1}M", f / 1e6),
        1_000.. => format!("{:.1}K", f / 1e3),
        _ => n.to_string(),
    }
}

/// In the display currency.
fn format_money(d: &Dashboard, micros: i64) -> String {
    if d.currency == "EUR" && d.usd_per_eur > 0.0 {
        format!("€{}", thousands(usd(micros) / d.usd_per_eur))
    } else {
        format!("${}", thousands(usd(micros)))
    }
}

/// Digits in groups of three, with cents below 100.
fn thousands(v: f64) -> String {
    let digits = if v.abs() >= 100.0 {
        format!("{:.0}", v.abs())
    } else {
        format!("{:.2}", v.abs())
    };
    let whole = digits.find('.').unwrap_or(digits.len());
    let mut out = String::from(if v < 0.0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && i < whole && (whole - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What isn't a number counts as 0, and one that is too large as the largest.
fn number(s: &str) -> i64 {
    s.parse().unwrap_or_else(|e: ParseIntError| match e.kind() {
        IntErrorKind::PosOverflow => i64::MAX,
        IntErrorKind::NegOverflow => i64::MIN,
        _ => 0,
    })
}

/// The first day to include for --days N; 0 is all time.
fn first_day(d: &Dashboard, o: &Opts) -> i64 {
    match number(o.get("days")) {
        n if n > 0 => d.days - n,
        _ => 0,
    }
}

fn facts_from(d: &Dashboard, from: i64) -> impl Iterator<Item = &Vec<i64>> {
    d.facts.iter().filter(move |f| f[column::DAY] >= from)
}

fn day_label(d: &Dashboard, offset: i64) -> String {
    tokens::day_string(tokens::day_number(&d.first_day).unwrap_or(0) + offset)
}

fn dimension_name(d: &Dashboard, column: usize, i: i64) -> &str {
    let i = i as usize;
    match column {
        column::PLATFORM => &d.platforms[i].name,
        column::APP => &d.apps[i].name,
        column::MACHINE => &d.machines[i].name,
        column::ACCOUNT => &d.accounts[i].label,
        column::MODEL => &d.models[i].name,
        _ => &d.projects[i].name,
    }
}

fn summary(o: &Opts) {
    let d = dashboard(o);
    let from = first_day(&d, o);
    let today = d.days - 1;
    let all = Sum::of(facts_from(&d, from));
    let last_day = Sum::of(facts_from(&d, from).filter(|f| f[column::DAY] == today));
    let span = if from > 0 {
        format!("last {} days", o.get("days"))
    } else {
        "all time".into()
    };
    let row = |name: &str, tokens: &str, rest: &str| outln!("  {name:<10} {tokens}  {rest}");

    let since = format!(
        "· {span} · since {} · {} active days",
        d.first_day, d.totals.active_days
    );
    outln!("{} {}", ui::bold("Tokens"), ui::dim(&since));
    let cost = ui::pad(&(format_money(&d, all.cost) + " at API prices"), 24);
    let counts = format!(
        "{} requests · {} sessions",
        thousands(all.requests as f64),
        d.totals.sessions
    );
    row(
        "Total",
        &ui::bold(&ui::pad(&format_tokens(all.tokens), 8)),
        &format!("{cost}  {}", ui::dim(&counts)),
    );
    let recent = format!(
        "last hour {} · last 5h {}",
        format_tokens(d.recent.last_hour.tokens),
        format_tokens(d.recent.last_5h.tokens)
    );
    let cost = ui::pad(&format_money(&d, last_day.cost), 24);
    row(
        "Today",
        &ui::pad(&format_tokens(last_day.tokens), 8),
        &format!("{cost}  {}", ui::dim(&recent)),
    );
    if from == 0 {
        let month = Sum::of(facts_from(&d, today - 29));
        row(
            "Last 30d",
            &ui::pad(&format_tokens(month.tokens), 8),
            &format_money(&d, month.cost),
        );
    }
    if all.tokens > 0 {
        let hit =
            all.cache_read as f64 / (all.input + all.cache_write + all.cache_read) as f64 * 100.0;
        let mix = format!(
            "input {} · cache write {} · cache read {} ({hit:.0}% of input) · output {}",
            format_tokens(all.input),
            format_tokens(all.cache_write),
            format_tokens(all.cache_read),
            format_tokens(all.output)
        );
        outln!("  {:<10} {}", "Mix", ui::dim(&mix));
    }
    let (plans, monthly) = open_plans(&d);
    if monthly > 0.0 {
        let cost = format_money(&d, (monthly * 1e6) as i64);
        outln!(
            "  {:<10} {}",
            "Plans",
            ui::dim(&format!("{cost}/month across {plans} plans"))
        );
    }
    outln!();
    print_breakdown(&d, "PROVIDER", column::PLATFORM, from, 10);
    print_breakdown(&d, "MODEL", column::MODEL, from, 10);
    print_breakdown(&d, "ACCOUNT", column::ACCOUNT, from, 10);
    print_breakdown(&d, "APP", column::APP, from, 8);
    if d.machines.len() > 1 {
        print_breakdown(&d, "MACHINE", column::MACHINE, from, 6);
    }
    for s in d.sources.iter().filter(|s| !s.error.is_empty()) {
        ui::warn(&format!(
            "{} ({}): {} files unreadable — {}",
            s.name, s.machine, s.errors, s.error
        ));
    }
    for r in d.remotes.iter().filter(|r| !r.ok && !r.disabled) {
        let msg = if r.synced.is_zero() {
            "never pulled — run `dial tokens sync`"
        } else {
            &r.message
        };
        ui::warn(&format!("remote {}: {msg}", r.name));
    }
    d.warnings.iter().for_each(|w| ui::warn(w));
}

/// How many plans are open, and what they cost per month in USD.
fn open_plans(d: &Dashboard) -> (usize, f64) {
    d.subscriptions
        .iter()
        .filter(|s| s.until.is_empty() || s.until >= d.today)
        .fold((0, 0.0), |(n, total), s| {
            let rate = if s.currency == "EUR" && d.usd_per_eur > 0.0 {
                d.usd_per_eur
            } else {
                1.0
            };
            (n + 1, total + s.price * rate)
        })
}

/// Usage by one dimension, the largest first.
fn sums_by(d: &Dashboard, column: usize, from: i64) -> Vec<(i64, Sum)> {
    let mut by: BTreeMap<i64, Sum> = BTreeMap::new();
    for f in facts_from(d, from) {
        by.entry(f[column]).or_default().add(f);
    }
    let mut list: Vec<(i64, Sum)> = by.into_iter().collect();
    list.sort_by_key(|(_, sum)| Reverse(sum.tokens));
    list
}

/// `limit` 0 or less lists everything.
fn print_breakdown(d: &Dashboard, title: &str, column: usize, from: i64, limit: i64) {
    let list = sums_by(d, column, from);
    let total: i64 = list.iter().map(|(_, sum)| sum.tokens).sum();
    let shown = usize::try_from(limit)
        .ok()
        .filter(|n| *n > 0)
        .unwrap_or(list.len());
    outln!("{}", ui::dim(&format!("BY {title}")));
    for (i, sum) in list.iter().take(shown) {
        let pct = if total > 0 {
            sum.tokens as f64 / total as f64 * 100.0
        } else {
            0.0
        };
        outln!(
            "  {} {} {} {}  {}",
            ui::pad(dimension_name(d, column, *i), 34),
            ui::pad(&format_tokens(sum.tokens), 8),
            ui::bar(pct, 12),
            ui::pad(&format!("{pct:5.1}%"), 7),
            format_money(d, sum.cost)
        );
    }
    if list.len() > shown {
        outln!("{}", ui::dim(&format!("  … {} more", list.len() - shown)));
    }
    outln!();
}

fn breakdown(kind: &str, o: &Opts) -> Result<()> {
    let (title, column) = match kind {
        "providers" => ("PROVIDER", column::PLATFORM),
        "apps" => ("APP", column::APP),
        "machines" => ("MACHINE", column::MACHINE),
        "accounts" => ("ACCOUNT", column::ACCOUNT),
        "models" => ("MODEL", column::MODEL),
        _ => ("PROJECT", column::PROJECT),
    };
    let d = dashboard(o);
    let from = first_day(&d, o);
    if !o.json() {
        print_breakdown(&d, title, column, from, number(o.get("limit")));
        return Ok(());
    }
    let row = |(i, s): (i64, Sum)| {
        json!({
            "name": dimension_name(&d, column, i), "tokens": s.tokens, "cost_usd": usd(s.cost), "requests": s.requests,
            "input": s.input, "cache_write": s.cache_write, "cache_read": s.cache_read, "output": s.output,
        })
    };
    print_json(&some_if_any(
        sums_by(&d, column, from).into_iter().map(row).collect(),
    ))
}

fn daily(o: &Opts) -> Result<()> {
    let d = dashboard(o);
    let n = match number(o.get("days")) {
        n if n > 0 => n,
        _ => 30,
    };
    let start = (d.days - n).max(0);
    let mut days = vec![Sum::default(); (d.days - start) as usize];
    for f in facts_from(&d, start) {
        // A clock that ran ahead can have logged days that are still to come.
        if let Some(sum) = days.get_mut((f[column::DAY] - start) as usize) {
            sum.add(f);
        }
    }
    let days = days
        .iter()
        .zip(start..)
        .map(|(sum, i)| (day_label(&d, i), sum));
    if o.json() {
        let row = |(day, s): (String, &Sum)| json!({"day": day, "tokens": s.tokens, "cost_usd": usd(s.cost), "requests": s.requests});
        return print_json(&days.map(row).collect::<Vec<_>>());
    }
    let peak = days.clone().map(|(_, s)| s.tokens).max().unwrap_or(0);
    for (day, s) in days {
        let pct = if peak > 0 {
            s.tokens as f64 / peak as f64 * 100.0
        } else {
            0.0
        };
        let tokens = ui::pad(&format_tokens(s.tokens), 8);
        outln!(
            "  {day} {tokens} {} {}",
            ui::bar(pct, 24),
            format_money(&d, s.cost)
        );
    }
    Ok(())
}

fn sessions(o: &Opts) -> Result<()> {
    let d = dashboard(o);
    let zone = Zone::local();
    let cutoff = match number(o.get("days")) {
        n if n > 0 => zone.days_before(Time::now().unix(), n.min(1_000_000)),
        _ => i64::MIN,
    };
    let limit = match number(o.get("limit")) {
        n if n > 0 => n as usize,
        _ => 20,
    };
    let mut list: Vec<&Session> = d.sessions.iter().filter(|s| s.end >= cutoff).collect();
    list.sort_by_key(|s| Reverse(s.cost_micros));
    list.truncate(limit);
    if o.json() {
        return print_json(&(!d.sessions.is_empty()).then_some(list));
    }
    for s in list {
        let title = if s.title.is_empty() { &s.id } else { &s.title };
        let model = dimension_name(&d, column::MODEL, s.model as i64);
        outln!(
            "  {} {} {}  {}",
            ui::pad(&format_money(&d, s.cost_micros), 10),
            ui::pad(&format_tokens(s.tokens), 8),
            ui::pad(title, 50),
            ui::dim(&format!(
                "{model} · {}",
                tokens::day_string(zone.day(s.end))
            ))
        );
    }
    Ok(())
}

fn export(o: &Opts) {
    const HEADER: [&str; 16] = [
        "day",
        "provider",
        "app",
        "machine",
        "account",
        "model",
        "project",
        "requests",
        "input_tokens",
        "cache_write_tokens",
        "cache_read_tokens",
        "output_tokens",
        "reasoning_tokens",
        "total_tokens",
        "api_equivalent_usd",
        "estimated",
    ];
    let d = dashboard(o);
    let (from, to) = (o.get("from"), o.get("to"));
    let mut out = String::new();
    tokens::write_csv_row(&mut out, &HEADER);
    for f in facts_from(&d, first_day(&d, o)) {
        let day = day_label(&d, f[column::DAY]);
        if (!from.is_empty() && day.as_str() < from) || (!to.is_empty() && day.as_str() > to) {
            continue;
        }
        let name = |column: usize| dimension_name(&d, column, f[column]).to_string();
        let count = |column: usize| f[column].to_string();
        tokens::write_csv_row(
            &mut out,
            &[
                day,
                name(column::PLATFORM),
                name(column::APP),
                name(column::MACHINE),
                name(column::ACCOUNT),
                d.models[f[column::MODEL] as usize].id.clone(),
                name(column::PROJECT),
                count(column::REQUESTS),
                count(column::INPUT),
                count(column::CACHE_WRITE),
                count(column::CACHE_READ),
                count(column::OUTPUT),
                count(column::REASONING),
                fact_tokens(f).to_string(),
                format!("{:.4}", usd(f[column::COST])),
                if f[column::FLAGS] & 1 != 0 { "yes" } else { "" }.into(),
            ],
        );
    }
    ui::write_out(&out);
}

fn prices(o: &Opts) -> Result<()> {
    let list = tokens::prices();
    if o.json() {
        return print_json(&list);
    }
    let mut vendor = "";
    for p in list {
        if p.vendor != vendor {
            vendor = &p.vendor;
            let columns = "(USD per million tokens: input / cache write / cache read / output)";
            outln!(
                "{}",
                ui::dim(&format!("{}  {columns}", vendor.to_uppercase()))
            );
        }
        let note = match p {
            p if p.custom => ui::yellow(" custom"),
            p if p.legacy => ui::dim(" legacy"),
            _ => String::new(),
        };
        outln!(
            "  {:<26} {:7.3} / {:7.3} / {:7.3} / {:7.3}{note}",
            p.id,
            p.input,
            p.cw5,
            p.cr,
            p.output
        );
    }
    let hint = r#"{"gpt-reserve": {"input": 2, "output": 10, "cache_read": 0.2}}"#;
    outln!(
        "{}",
        ui::dim(&format!(
            "\nOverride any price in ~/.dial/tokens/pricing.json, e.g. {hint}"
        ))
    );
    Ok(())
}

// ---- Settings ---------------------------------------------------------------

/// Accepts an account key ("claude:<uuid>/<org>") or any reference to a stored
/// account (label, email, list number).
fn account_key(reference: &str) -> Result<String> {
    let is_key = match reference.split_once(':') {
        Some(("claude" | "codex", rest)) => rest.contains('/'),
        Some(("antigravity" | "unknown" | "org", _)) => true,
        _ => false,
    };
    if is_key {
        return Ok(reference.into());
    }
    Ok(Vault::open().resolve(reference, None)?.key())
}

/// Prints `json` with --json, else confirms with `msg`.
fn done(o: &Opts, json: serde_json::Value, msg: &str) -> Result<()> {
    if o.json() {
        return print_json(&json);
    }
    ui::ok(msg);
    Ok(())
}

fn plan(o: &Opts) -> Result<()> {
    #[derive(Serialize)]
    struct Plans {
        accounts: BTreeMap<String, tokens::AccountSettings>,
        catalog: Vec<Plan>,
    }

    let mut settings = Settings::load();
    let Some(account) = o.pos.first() else {
        let catalog = tokens::plan_catalog();
        if o.json() {
            return print_json(&Plans {
                accounts: settings.accounts,
                catalog,
            });
        }
        for p in catalog {
            outln!("  {:<30} {:8.2} {}/month", p.name, p.price, p.currency);
        }
        return Ok(());
    };
    let key = account_key(account)?;
    let mut a = settings.accounts.remove(&key).unwrap_or_default();
    if o.has("reset") || o.has("none") {
        a.plans.clear();
        a.no_plan = !o.has("reset");
    } else {
        let price = o
            .get("price")
            .replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|p| p.is_finite());
        let (Some(price), name @ [_, ..]) = (price, o.get("name").as_bytes()) else {
            bail!("usage: dial tokens plan <account> --name \"Claude Max 5x\" --price 100 [--currency USD] [--since YYYY-MM-DD] [--until YYYY-MM-DD]");
        };
        let currency = match o.get("currency") {
            "" => "USD".into(),
            c => c.to_uppercase(),
        };
        if !o.has("add") {
            a.plans.clear();
        }
        a.plans.push(Plan {
            name: String::from_utf8_lossy(name).into(),
            price,
            currency,
            since: o.get("since").into(),
            until: o.get("until").into(),
        });
        a.no_plan = false;
    }
    if !a.label.is_empty() || !a.plans.is_empty() || a.no_plan {
        settings.accounts.insert(key.clone(), a);
    }
    settings.save()?;
    done(
        o,
        json!({"ok": true, "account": key}),
        &format!("Saved plan for {key}"),
    )
}

fn label(o: &Opts) -> Result<()> {
    let [account, words @ ..] = &o.pos[..] else {
        bail!("usage: dial tokens label <account> <label>")
    };
    if words.is_empty() {
        bail!("usage: dial tokens label <account> <label>");
    }
    let key = account_key(account)?;
    let label = words.join(" ");
    let mut settings = Settings::load();
    settings
        .accounts
        .entry(key.clone())
        .or_default()
        .label
        .clone_from(&label);
    settings.save()?;
    done(
        o,
        json!({"ok": true, "account": key}),
        &format!("Labelled {key} as {label}"),
    )
}

/// Sets the account that unattributed usage of a platform counts towards.
fn assign(o: &Opts) -> Result<()> {
    let [platform, account, ..] = &o.pos[..] else {
        bail!("usage: dial tokens assign claude|codex|antigravity|gemini <account>|none");
    };
    let id = match platform.to_lowercase().as_str() {
        "agy" => "antigravity".into(),
        p @ ("claude" | "codex" | "antigravity" | "gemini") => p.to_string(),
        _ => bail!("unknown platform {platform:?}"),
    };
    let mut settings = Settings::load();
    let key = format!("unknown:{id}");
    if matches!(account.as_str(), "none" | "-") {
        settings.assign.remove(&key);
    } else {
        settings.assign.insert(key, account_key(account)?);
    }
    settings.save()?;
    done(o, json!({"ok": true}), "Saved")
}

fn settings(o: &Opts) -> Result<()> {
    #[derive(Serialize)]
    struct All {
        accounts: BTreeMap<String, tokens::AccountSettings>,
        assign: Option<BTreeMap<String, String>>,
        catalog: Vec<Plan>,
        connections: BTreeMap<&'static str, bool>,
        currency: String,
        imports: Option<Vec<ImportSummary>>,
        skip_remotes: bool,
    }

    let mut s = Settings::load();
    let (currency, remotes) = (
        o.get("currency").to_uppercase(),
        o.get("remotes").to_lowercase(),
    );
    let changed = !currency.is_empty() || !remotes.is_empty();
    if !currency.is_empty() {
        if !matches!(currency.as_str(), "USD" | "EUR") {
            bail!("currency must be USD or EUR");
        }
        s.currency = currency;
    }
    if !remotes.is_empty() {
        s.skip_remotes = matches!(remotes.as_str(), "off" | "false" | "no");
    }
    if changed {
        s.save()?;
        if !o.json() {
            ui::ok("Saved");
            return Ok(());
        }
    }
    print_json(&All {
        accounts: s.accounts,
        assign: Some(s.assign).filter(|a| !a.is_empty()),
        catalog: tokens::plan_catalog(),
        connections: Api::ALL
            .into_iter()
            .map(|api| (api.id(), tokens::admin_key(api).is_some()))
            .collect(),
        currency: s.currency,
        imports: import_summaries(),
        skip_remotes: s.skip_remotes,
    })
}

// ---- Official data ----------------------------------------------------------

#[derive(Serialize)]
struct ImportSummary {
    file: String,
    from: String,
    id: String,
    imported_at: Time,
    net_usd: f64,
    rows: usize,
    to: String,
}

fn import_summaries() -> Option<Vec<ImportSummary>> {
    let summary = |r: tokens::SpendReport| ImportSummary {
        rows: r.rows.len(),
        net_usd: r.totals.net_usd,
        file: r.file,
        from: r.from,
        id: r.id,
        imported_at: r.imported,
        to: r.to,
    };
    some_if_any(tokens::imports().into_iter().map(summary).collect())
}

fn api_arg(s: &str) -> Result<Api> {
    Ok(match s.to_lowercase().as_str() {
        "anthropic" | "claude" | "console" => Api::Anthropic,
        "openai" | "codex" | "platform" => Api::OpenAi,
        _ => bail!("unknown provider {s:?} (use anthropic or openai)"),
    })
}

fn connect(o: &Opts) -> Result<()> {
    let Some(provider) = o.pos.first() else {
        bail!("usage: dial tokens connect anthropic|openai   (paste the Admin API key on stdin)");
    };
    let api = api_arg(provider)?;
    let mut key = o.get("key").to_string();
    if key.is_empty() {
        if ui::is_tty() && !o.json() {
            eprint!("Admin API key: ");
        }
        let mut data = Vec::new();
        let _ = std::io::stdin().take(4096).read_to_end(&mut data);
        key = String::from_utf8_lossy(&data).trim().into();
    }
    if key.is_empty() {
        bail!("no key given");
    }
    match api {
        Api::Anthropic if !key.starts_with("sk-ant-admin") => ui::warn("Anthropic usage history needs an Admin key (sk-ant-admin…), created in Console → Settings → Admin keys"),
        Api::OpenAi if !key.starts_with("sk-admin") => ui::warn("OpenAI usage history needs an Admin key (sk-admin…), created in platform.openai.com → Organization → Admin keys"),
        _ => {}
    }
    let ctx = Ctx::with_signals();
    if let Err(e) = tokens::verify_key(&ctx, api, &key) {
        if o.json() {
            print_json(&json!({"ok": false, "errors": [ui::error_text(&e)]}))?;
            std::process::exit(1);
        }
        return Err(e);
    }
    tokens::set_admin_key(api, &key)?;
    let errors = tokens::sync_official(&ctx, Duration::ZERO, |msg| {
        if !o.json() {
            eprintln!("{}", ui::dim(msg));
        }
    });
    let errors: Vec<String> = errors.iter().map(ui::error_text).collect();
    let ok = errors.is_empty();
    if o.json() {
        print_json(&json!({"ok": ok, "errors": some_if_any(errors)}))?;
        if !ok {
            std::process::exit(1);
        }
        return Ok(());
    }
    errors.iter().for_each(|e| ui::warn(e));
    if ok {
        ui::ok(&format!("Connected {api} and downloaded its usage history"));
    }
    Ok(())
}

fn disconnect(o: &Opts) -> Result<()> {
    let Some(provider) = o.pos.first() else {
        bail!("usage: dial tokens disconnect anthropic|openai")
    };
    let api = api_arg(provider)?;
    tokens::remove_admin_key(api)?;
    done(o, json!({"ok": true}), &format!("Disconnected {api}"))
}

fn import(o: &Opts) -> Result<()> {
    let Some(file) = o.pos.first() else {
        bail!(
            "usage: dial tokens import-csv <spend-report.csv> [--from YYYY-MM-DD --to YYYY-MM-DD]"
        );
    };
    let report = tokens::import(Path::new(file), o.get("from"), o.get("to"))?;
    if o.json() {
        return print_json(&report);
    }
    let period = if report.from.is_empty() && report.to.is_empty() {
        "period unknown (pass --from/--to)".into()
    } else {
        format!("{} → {}", report.from, report.to)
    };
    ui::ok(&format!(
        "Imported {} rows · {} tokens in, {} out · ${} net · {period}",
        report.rows.len(),
        format_tokens(report.totals.input),
        format_tokens(report.totals.output),
        thousands(report.totals.net_usd)
    ));
    Ok(())
}

fn imports(o: &Opts) -> Result<()> {
    if let [action, id, ..] = &o.pos[..] {
        if matches!(action.as_str(), "rm" | "remove") {
            tokens::remove_import(id)?;
            return done(o, json!({"ok": true}), &format!("Removed import {id}"));
        }
    }
    print_json(&import_summaries())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts() {
        for (v, want) in [
            (0.0, "0.00"),
            (1.005, "1.00"),
            (99.994, "99.99"),
            (100.0, "100"),
            (1234.5, "1,234"),
            (1_234_567.0, "1,234,567"),
            (-1500.0, "-1,500"),
        ] {
            assert_eq!(thousands(v), want, "{v}");
        }
        for (n, want) in [
            (999, "999"),
            (1500, "1.5K"),
            (2_340_000, "2.3M"),
            (7_123_000_000, "7.12B"),
            (2_000_000_000_000, "2.00T"),
        ] {
            assert_eq!(format_tokens(n), want);
        }
    }
}
