//! `dial status` and the other read-only views of accounts and their limits.

use super::{account_arg, print_json, Opts};
use crate::core::{find_binary, Core, DesktopStatus, UsageOptions};
use crate::ctx::Ctx;
use crate::gojson::{is_false, is_zero_i32, is_zero_i64};
use crate::state::{Config, Event, State, SyncResult};
use crate::time::{self, Time, DAY};
use crate::usage::{auth, Cache, Report};
use crate::vault::{Profile, Provider, PROVIDERS};
use crate::{out, outln, paths, procs, ui};
use anyhow::Result;
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

/// The JSON model the macOS app and scripts consume.
#[derive(Serialize)]
pub struct Status {
    version: &'static str,
    host: String,
    generated_at: Time,
    prune_expired_days: i64,
    config: Config,
    providers: Vec<ProviderStatus>,
    desktop: DesktopInfo,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    remotes: Vec<RemoteStatus>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    events: Vec<Event>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

#[derive(Serialize)]
struct ProviderStatus {
    provider: Provider,
    display_name: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    active: String,
    /// active | unsaved | signed_out | unidentified | env | error
    live_state: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    live_email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    live_env_var: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    live_error: String,
    cli_installed: bool,
    running_clis: usize,
    #[serde(skip_serializing_if = "is_false")]
    pending_reload: bool,
    profiles: Vec<ProfileStatus>,
}

#[derive(Default, Serialize)]
struct ProfileStatus {
    id: String,
    key: String,
    label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    org: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    plan: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    note: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    color: String,
    #[serde(skip_serializing_if = "is_false")]
    pinned: bool,
    #[serde(skip_serializing_if = "is_zero_i64")]
    order: i64,
    active: bool,
    logged_in: bool,
    auth_state: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    auth_error: String,
    /// main | window | saved
    #[serde(skip_serializing_if = "str::is_empty")]
    desktop: &'static str,
    #[serde(skip_serializing_if = "is_false")]
    desktop_running: bool,
    #[serde(skip_serializing_if = "is_zero_i32")]
    desktop_pid: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    expired_since: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prune_at: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cooldown_until: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_used_at: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_auth_at: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_refreshed_at: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<Report>,
}

#[derive(Serialize)]
pub struct DesktopInfo {
    pub claude: DesktopStatus,
    pub codex: DesktopStatus,
    pub antigravity: DesktopStatus,
}

impl DesktopInfo {
    pub fn load(c: &Core) -> DesktopInfo {
        DesktopInfo {
            claude: c.claude_desktop_status(),
            codex: c.codex_desktop_status(),
            antigravity: c.antigravity_desktop_status(),
        }
    }
}

#[derive(Serialize)]
struct RemoteStatus {
    name: String,
    ssh: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    dial: String,
    auto: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    providers: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    sync: BTreeMap<&'static str, SyncResult>,
}

pub fn usage_options(c: &Core, force: bool) -> UsageOptions {
    UsageOptions {
        max_age: c.config.usage_ttl_seconds as f64,
        force,
    }
}

/// How the desktop app holds `p`: (kind, running, pid).
fn desktop_place(d: &DesktopInfo, p: &Profile, active: bool) -> (&'static str, bool, i32) {
    let main = |s: &DesktopStatus| {
        if active && s.installed {
            ("main", s.running, 0)
        } else {
            ("", false, 0)
        }
    };
    match p.provider {
        Provider::Claude => match d
            .claude
            .accounts
            .iter()
            .find(|a| a.account_uuid == p.account_id)
        {
            Some(a) if a.live => ("main", a.running, a.pid),
            Some(a) if a.window => ("window", true, a.pid),
            Some(a) if a.saved => ("saved", false, 0),
            _ => ("", false, 0),
        },
        Provider::Codex if d.codex.windows.contains(&p.id) => ("window", true, 0),
        Provider::Codex => main(&d.codex),
        Provider::Antigravity => main(&d.antigravity),
        Provider::Unknown => ("", false, 0),
    }
}

fn profile_status(
    c: &Core,
    p: Profile,
    active: bool,
    desktop: &DesktopInfo,
    report: Option<Report>,
) -> ProfileStatus {
    let logged_in = c.profile_has_login(&p);
    let fp = c.profile_token_fp(&p);
    let (kind, desktop_running, desktop_pid) = desktop_place(desktop, &p, active);
    let mut st = ProfileStatus {
        key: p.key(),
        label: p.display().to_string(),
        active,
        logged_in,
        auth_state: if logged_in {
            auth::UNKNOWN
        } else {
            auth::LOGGED_OUT
        },
        desktop: kind,
        desktop_running,
        desktop_pid,
        id: p.id,
        email: p.email,
        name: p.name,
        org: p.org_name,
        plan: p.plan,
        note: p.note,
        color: p.color,
        pinned: p.pinned,
        order: p.order,
        expired_since: p.expired_since,
        cooldown_until: p.cooldown_until,
        last_used_at: p.last_used_at,
        last_auth_at: p.last_auth_at,
        last_refreshed_at: p.last_refreshed_at,
        ..ProfileStatus::default()
    };
    // A report about another token says nothing about this login.
    let report = report.filter(|r| {
        !r.fetched_at.is_zero() && (r.token_fp.is_empty() || fp.is_empty() || r.token_fp == fp)
    });
    if let Some(r) = report {
        if st.plan.is_empty() {
            st.plan = r.plan.clone();
        }
        if logged_in {
            let verdict = if r.is_expired_for(&fp) {
                Some(auth::EXPIRED)
            } else if r.auth_state == auth::OK || (r.error.is_empty() && !r.windows.is_empty()) {
                Some(auth::OK)
            } else if r.auth_state == auth::ERROR {
                Some(auth::ERROR)
            } else {
                None
            };
            if let Some(v) = verdict {
                st.auth_state = v;
                st.auth_error = r.error.clone();
            }
        }
        st.usage = Some(r);
    }
    let days = c.config.prune_expired_days;
    if matches!(st.auth_state, auth::EXPIRED | auth::LOGGED_OUT) && days > 0 {
        st.prune_at = st.expired_since.map(|t| t.add_secs(days * DAY));
    }
    st
}

fn build(c: &Core, refresh: bool, force: bool, only: Option<Provider>) -> Status {
    let ctx = Ctx::background();
    let refresh = refresh || force;
    let providers: Vec<Provider> = PROVIDERS
        .into_iter()
        .filter(|p| only.is_none_or(|o| o == *p))
        .collect();
    let generated_at = Time::now();
    c.sync_codex_windows();
    if refresh {
        c.follow_external_changes(&ctx);
    }
    let desktop = DesktopInfo::load(c);

    let all: Vec<Profile> = providers
        .iter()
        .flat_map(|p| c.vault.list_or_empty(*p))
        .collect();
    let mut reports: HashMap<String, Report> = if refresh {
        c.usage(&ctx, &all, usage_options(c, force))
            .into_iter()
            .map(|r| (format!("{}:{}", r.provider, r.profile_id), r))
            .collect()
    } else {
        let cache = Cache::load();
        all.iter()
            .filter_map(|p| Some((p.reference(), cache.get(&p.reference())?)))
            .collect()
    };

    let ps = procs::list();
    let providers = providers
        .into_iter()
        .map(|prov| {
            let probe = c.probe_live(&ctx, prov, false);
            let (bin, running_clis) = match prov {
                Provider::Claude => ("claude", procs::claude_clis(&ps).len()),
                Provider::Codex => ("codex", procs::codex_clis(&ps).len()),
                _ => ("agy", procs::agy_procs(&ps).len()),
            };
            // Listed again so plan and expiry updates made by `usage` show.
            let profiles = c.vault.list_or_empty(prov).into_iter().map(|p| {
                let active = probe.state == "active" && p.id == probe.profile_id;
                let report = reports.remove(&p.reference());
                profile_status(c, p, active, &desktop, report)
            });
            ProviderStatus {
                provider: prov,
                display_name: prov.display_name(),
                profiles: profiles.collect(),
                active: probe.profile_id,
                live_state: probe.state,
                live_email: probe.email,
                live_env_var: probe.env_var,
                live_error: probe.error,
                cli_installed: find_binary(bin).is_ok(),
                running_clis,
                pending_reload: prov == Provider::Antigravity && desktop.antigravity.pending_reload,
            }
        })
        .collect();

    let mut state = State::load();
    let remotes = c.config.remotes.iter().map(|r| RemoteStatus {
        name: r.name.clone(),
        ssh: r.ssh.clone(),
        dial: r.dial.clone(),
        auto: r.auto,
        providers: r.providers.clone(),
        sync: PROVIDERS
            .into_iter()
            .filter_map(|p| {
                Some((
                    p.as_str(),
                    state.sync.get(&format!("{}:{p}", r.name))?.clone(),
                ))
            })
            .collect(),
    });
    let remotes = remotes.collect();
    state.events.truncate(30);
    Status {
        version: crate::VERSION,
        host: paths::hostname(),
        generated_at,
        prune_expired_days: c.config.prune_expired_days,
        config: c.config.clone(),
        providers,
        desktop,
        remotes,
        events: state.events,
        warnings: c.warnings(),
    }
}

pub fn status(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &["provider"]);
    let c = Core::new();
    let st = build(
        &c,
        o.has_any(&["refresh", "r"]),
        o.has_any(&["force", "f"]),
        Provider::parse(o.get("provider")),
    );
    if o.json() {
        return print_json(&st);
    }
    render(&st);
    Ok(())
}

pub fn provider_title(p: Provider) -> String {
    match p {
        Provider::Claude => ui::orange("◖ CLAUDE"),
        Provider::Codex => ui::cyan("◗ CODEX"),
        Provider::Antigravity => ui::blue("◈ ANTIGRAVITY"),
        Provider::Unknown => String::new(),
    }
}

fn render(st: &Status) {
    let shown: Vec<&ProviderStatus> = st
        .providers
        .iter()
        .filter(|p| !p.profiles.is_empty() || p.live_state == "unsaved")
        .collect();
    if shown.is_empty() {
        outln!("No accounts yet. Start with:");
        outln!("  dial import               # import active Claude, Codex & Antigravity logins");
        outln!("  dial add claude           # sign in a Claude account");
        outln!("  dial add codex            # sign in a Codex account");
        outln!("  dial add antigravity      # sign in a Google Antigravity account");
        return;
    }
    for ps in shown {
        render_provider(ps);
    }
    for r in &st.remotes {
        render_remote(r);
    }
    for w in &st.warnings {
        ui::warn(w);
    }
}

fn render_provider(ps: &ProviderStatus) {
    outln!("{}", ui::bold(&provider_title(ps.provider)));
    match ps.live_state {
        "unsaved" => outln!(
            "   {} Active login ({}) is not saved in dial yet — run `dial import`",
            ui::yellow("!"),
            ps.live_email
        ),
        "signed_out" => outln!(
            "   {} {} CLI is currently signed out",
            ui::dim("·"),
            ps.display_name
        ),
        "env" => outln!(
            "   {} Using {} (overrides saved accounts)",
            ui::yellow("!"),
            ps.live_env_var
        ),
        _ => {}
    }
    if ps.pending_reload {
        outln!(
            "   {} Antigravity.app is running on the previous account — run `dial reload antigravity`",
            ui::yellow("↻")
        );
    }
    let width = ps
        .profiles
        .iter()
        .map(|p| p.label.chars().count())
        .max()
        .unwrap_or(0)
        .clamp(12, 32);
    for (i, p) in ps.profiles.iter().enumerate() {
        let mark = if p.active {
            ui::green("● ")
        } else {
            "  ".into()
        };
        let mut label = ui::pad(&p.label, width);
        if p.active {
            label = ui::bold(&label);
        }
        let user = p.email.split('@').next().unwrap_or_default().to_lowercase();
        let meta = if !p.org.is_empty() && !p.org.to_lowercase().contains(&user) {
            format!("{} · {}", p.org, p.plan)
        } else {
            p.plan.clone()
        };
        let number = ui::dim(&format!("{} ", i + 1));
        outln!(" {mark}{number}{label}  {}{}", ui::dim(&meta), tags(p));
        render_usage(p.usage.as_ref());
    }
    outln!();
}

fn tags(p: &ProfileStatus) -> String {
    let mut tags = String::new();
    if p.pinned {
        tags += " ★";
    }
    tags += &match p.desktop {
        "main" if p.desktop_running => ui::green(" ⌂app"),
        "main" => ui::dim(" ⌂main"),
        "window" => ui::cyan(" ⧉window"),
        "saved" => ui::dim(" ⌂saved"),
        _ => String::new(),
    };
    if matches!(p.auth_state, auth::EXPIRED | auth::LOGGED_OUT) {
        tags += &ui::red(&match &p.prune_at {
            Some(t) => format!(" expired (removes in {})", ui::until(t)),
            None => " expired".into(),
        });
    }
    if let Some(t) = p.cooldown_until.filter(|t| t.until() > 0.0) {
        tags += &ui::yellow(&format!(" paused {}", ui::until(&t)));
    }
    tags
}

fn render_remote(r: &RemoteStatus) {
    let parts: Vec<String> = PROVIDERS
        .into_iter()
        .filter_map(|prov| Some((prov, r.sync.get(prov.as_str())?)))
        .map(|(prov, res)| {
            if res.ok {
                let ago = ui::dim(&format!(" {}", ui::ago(&res.at)));
                format!("{}{prov}→{}{ago}", ui::green("✓ "), res.message)
            } else {
                format!("{}{prov}: {}", ui::yellow("! "), res.message)
            }
        })
        .collect();
    let line = if parts.is_empty() {
        ui::dim("not synced yet")
    } else {
        parts.join("  ")
    };
    let auto = if r.auto {
        String::new()
    } else {
        ui::dim(" (manual)")
    };
    outln!("{} {}{auto}  {line}", ui::dim("⇄"), ui::bold(&r.name));
}

fn render_usage(r: Option<&Report>) {
    const INDENT: &str = "     ";
    let Some(r) = r else {
        outln!(
            "{INDENT}{}",
            ui::dim("usage not fetched yet — dial status --refresh")
        );
        return;
    };
    if r.windows.is_empty() && !r.error.is_empty() {
        outln!("{INDENT}{}", ui::dim(&r.error));
        return;
    }
    for w in &r.windows {
        let reset = w.resets_at.map_or_else(String::new, |t| {
            ui::dim(&format!("resets in {} ({})", ui::until(&t), ui::when(&t)))
        });
        let pct = ui::level(w.used_percent, &format!("{:3.0}%", w.used_percent));
        outln!(
            "{INDENT}{} {} {pct}  {reset}",
            ui::pad(&w.label, 18),
            ui::bar(w.used_percent, 20)
        );
    }
    if !r.extra.is_empty() {
        let extras: Vec<String> = r
            .extra
            .iter()
            .map(|e| format!("{}: {}", e.label, e.value))
            .collect();
        outln!("{INDENT}{}", ui::dim(&extras.join(" · ")));
    }
    if r.stale && !r.error.is_empty() {
        outln!(
            "{INDENT}{}",
            ui::yellow(&format!("cached ({}): {}", ui::ago(&r.fetched_at), r.error))
        );
    }
}

pub fn usage(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let c = Core::new();
    let profiles = if o.pos.is_empty() {
        c.vault.all().unwrap_or_default()
    } else {
        (0..o.pos.len())
            .map(|i| account_arg(&c, &o, i))
            .collect::<Result<_>>()?
    };
    let force = o.has_any(&["refresh", "r", "force"]);
    let reports = c.usage(&Ctx::background(), &profiles, usage_options(&c, force));
    if o.json() {
        return print_json(&reports);
    }
    for (p, r) in profiles.iter().zip(&reports) {
        outln!(
            "{} {} {}",
            provider_title(p.provider),
            ui::bold(p.display()),
            ui::dim(&r.plan)
        );
        render_usage(Some(r));
    }
    Ok(())
}

pub fn watch(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &["interval"]);
    let interval = time::parse_duration(&format!("{}s", o.get("interval")))
        .filter(|d| *d >= 15.0)
        .unwrap_or(60.0);
    loop {
        let st = build(&Core::new(), true, false, None);
        out!("\x1b[H\x1b[2J");
        let clock = Time::now().local().format("%H:%M:%S");
        let every = time::format_seconds(interval as i64);
        outln!(
            "{}",
            ui::dim(&format!(
                "dial {} · {clock} · every {every} · ctrl-c to quit",
                crate::VERSION
            ))
        );
        outln!();
        render(&st);
        std::thread::sleep(Duration::from_secs_f64(interval));
    }
}

/// JSON for waybar and polybar modules.
pub fn waybar() -> Result<()> {
    let st = build(&Core::new(), true, false, None);
    let (mut text, mut tip, mut peak) = (Vec::new(), Vec::new(), 0f64);
    for ps in &st.providers {
        let short = match ps.provider {
            Provider::Claude => "CL",
            Provider::Codex => "CX",
            _ => "AG",
        };
        for p in &ps.profiles {
            let Some(r) = &p.usage else { continue };
            let windows: String = r
                .windows
                .iter()
                .map(|w| format!(" {} {:.0}%", w.label, w.used_percent))
                .collect();
            tip.push(format!("{} {}:{windows}", ps.provider, p.label));
            if p.active {
                peak = peak.max(r.max());
                text.push(format!("{short} {:.0}%", r.max()));
            }
        }
    }
    let class = match peak {
        p if p >= 90.0 => "critical",
        p if p >= 75.0 => "high",
        p if p >= 50.0 => "mid",
        _ => "low",
    };
    print_json(&json!({
        "text": text.join(" · "),
        "tooltip": tip.join("\n"),
        "class": class,
        "percentage": peak as i64,
    }))
}
